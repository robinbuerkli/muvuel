use super::{Breadcrumb, PAGE_ROWS, Page, PagedJson, Row, SourcePage, preview};
use crate::{Diagnostic, MAX_BYTES, Node};
use quick_xml::{
    events::Event,
    name::{QName, ResolveResult},
    reader::NsReader,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    sync::OnceLock,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PayloadFormat {
    #[default]
    Json,
    Xml,
}

impl PayloadFormat {
    pub fn detect(title: &str, prefix: &str) -> Self {
        let prefix =
            prefix.trim_start_matches(|ch: char| ch == '\u{feff}' || ch.is_ascii_whitespace());
        if title.to_ascii_lowercase().ends_with(".xml")
            || prefix.strip_prefix('<').is_some_and(|tail| {
                tail.starts_with(|ch: char| matches!(ch, '?' | '!') || name_start(ch))
            })
        {
            Self::Xml
        } else {
            Self::Json
        }
    }
}

const DOCUMENT: &str = "document";
const ELEMENT: &str = "element";
const ATTRIBUTE: &str = "attribute";
const TEXT: &str = "text";
const CDATA: &str = "cdata";
const MAX_MARKUP: usize = 1024 * 1024;

pub struct PagedXml {
    pub(super) raw: PagedJson,
    pub(super) index: Result<Vec<XmlNode>, Diagnostic>,
    layout: OnceLock<Vec<(usize, usize)>>,
}

pub(super) struct XmlNode {
    pub(super) kind: &'static str,
    pub(super) span: Range<usize>,
    pub(super) name: Range<usize>,
    pub(super) value: Range<usize>,
    pub(super) identity: String,
    pub(super) parent: u32,
    pub(super) children: Vec<u32>,
    pub(super) sibling: usize,
    pub(super) position: usize,
    pub(super) next: usize,
    pub(super) records: Option<u32>,
    depth: usize,
    close: Option<usize>,
    preserve: bool,
}

fn name_start(ch: char) -> bool {
    matches!(ch, '_' | 'A'..='Z' | 'a'..='z' | '\u{c0}'..='\u{d6}' | '\u{d8}'..='\u{f6}' |
        '\u{f8}'..='\u{2ff}' | '\u{370}'..='\u{37d}' | '\u{37f}'..='\u{1fff}' |
        '\u{200c}'..='\u{200d}' | '\u{2070}'..='\u{218f}' | '\u{2c00}'..='\u{2fef}' |
        '\u{3001}'..='\u{d7ff}' | '\u{f900}'..='\u{fdcf}' | '\u{fdf0}'..='\u{fffd}' |
        '\u{10000}'..='\u{effff}')
}

fn valid_qname(name: &str) -> bool {
    let valid = |part: &str| {
        let mut chars = part.chars();
        chars.next().is_some_and(name_start) && chars.all(|ch| name_start(ch) ||
            matches!(ch, '-' | '.' | '0'..='9' | '\u{b7}' | '\u{300}'..='\u{36f}' | '\u{203f}'..='\u{2040}'))
    };
    name.split_once(':').map_or_else(
        || valid(name),
        |(prefix, local)| valid(prefix) && valid(local),
    )
}

fn legal(ch: char) -> bool {
    matches!(ch, '\t' | '\n' | '\r' | ' '..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..='\u{10ffff}')
}

pub(super) fn unescape_xml(text: &str) -> Result<std::borrow::Cow<'_, str>, &'static str> {
    quick_xml::escape::unescape(text)
        .ok()
        .filter(|value| value.chars().all(legal))
        .ok_or("Invalid character or unsupported XML entity reference.")
}

fn diagnostic(offset: usize, message: impl Into<String>) -> Diagnostic {
    Diagnostic {
        message: message.into(),
        offset,
    }
}

fn attribute_or_element(
    name: QName<'_>,
    resolution: ResolveResult<'_>,
    local: &str,
    attribute: bool,
) -> Result<String, &'static str> {
    if !valid_qname(name.as_ref()) {
        return Err("Invalid XML qualified name.");
    }
    let prefix = if attribute { "@" } else { "" };
    match resolution {
        ResolveResult::Unknown(_) => Err("The XML namespace prefix is undeclared."),
        ResolveResult::Bound(uri) => {
            let uri = uri.as_ref();
            let uri = unescape_xml(uri)?;
            Ok(format!("{prefix}Q{{{uri}}}{local}"))
        }
        ResolveResult::Unbound => Ok(format!("{prefix}{local}")),
    }
}

struct Builder {
    nodes: Vec<XmlNode>,
    stack: Vec<u32>,
    remaining: usize,
}

impl Builder {
    fn push(
        &mut self,
        kind: &'static str,
        span: Range<usize>,
        name: Range<usize>,
        value: Range<usize>,
        identity: String,
    ) -> Result<u32, Diagnostic> {
        let id = self.nodes.len();
        let charge = 3 * std::mem::size_of::<XmlNode>() + 32 + identity.capacity();
        self.remaining = self
            .remaining
            .checked_sub(charge)
            .ok_or_else(|| diagnostic(span.start, "XML structure exceeds the index budget."))?;
        let parent = self.stack.last().copied().unwrap_or(0);
        let (position, preserve) = if id == 0 {
            (0, false)
        } else {
            let parent = &mut self.nodes[parent as usize];
            let position = parent.children.len();
            parent.children.push(id as u32);
            (position, parent.preserve)
        };
        self.nodes.push(XmlNode {
            kind,
            span,
            name,
            value,
            identity,
            parent,
            children: Vec::new(),
            sibling: 1,
            position,
            next: id + 1,
            records: None,
            depth: self.stack.len(),
            close: None,
            preserve,
        });
        Ok(id as u32)
    }
}

fn parse(
    source: &str,
    budget: usize,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<XmlNode>, Diagnostic> {
    if let Some((offset, _)) = source.char_indices().find(|&(_, ch)| !legal(ch)) {
        return Err(diagnostic(
            offset,
            "This character is not allowed in XML 1.0.",
        ));
    }
    let input = source.strip_prefix('\u{feff}').unwrap_or(source);
    let bom = source.len() - input.len();
    let mut reader = NsReader::from_str(input);
    reader.config_mut().check_comments = true;
    let mut out = Builder {
        nodes: Vec::new(),
        stack: Vec::new(),
        remaining: budget,
    };
    out.push(DOCUMENT, 0..source.len(), 0..0, 0..0, String::new())?;
    out.stack.push(0);
    let mut root = false;
    let mut events = 0usize;
    loop {
        let start = bom + reader.buffer_position() as usize;
        if events.is_multiple_of(256) && cancelled() {
            return Err(diagnostic(start, "XML indexing cancelled."));
        }
        events += 1;
        let event = reader.read_event().map_err(|error| {
            diagnostic(bom + reader.error_position() as usize, error.to_string())
        })?;
        let end = bom + reader.buffer_position() as usize;
        let fail = |message: &str| diagnostic(start, message);
        let in_root = out.stack.len() > 1;
        match event {
            Event::Eof => break,
            Event::DocType(_) => {
                return Err(fail(
                    "DOCTYPE is unsupported. XML external resources are never loaded.",
                ));
            }
            Event::Decl(decl) => {
                if start != bom || decl.version().ok().as_deref() != Some("1.0") {
                    return Err(fail(
                        "Expected an XML 1.0 declaration at the beginning of the document.",
                    ));
                }
                if decl.encoding().is_some_and(|encoding| {
                    !encoding.is_ok_and(|label| label.eq_ignore_ascii_case("utf-8"))
                }) {
                    return Err(fail("Unsupported XML encoding. Convert the file to UTF-8."));
                }
                out.push(
                    "instruction",
                    start..end,
                    start + 2..start + 5,
                    start + 5..end - 2,
                    "xml".into(),
                )?;
            }
            Event::Start(ref tag) | Event::Empty(ref tag) => {
                if end - start > MAX_MARKUP || out.stack.len() > 512 {
                    return Err(fail(
                        "XML markup size or nesting exceeds the inspection limit.",
                    ));
                }
                if !in_root {
                    if root {
                        return Err(fail("XML requires exactly one root element."));
                    }
                    root = true;
                }
                let name = tag.name();
                let (uri, local) = reader.resolver().resolve_element(name);
                let identity =
                    attribute_or_element(name, uri, local.as_ref(), false).map_err(fail)?;
                let id = out.push(
                    ELEMENT,
                    start..end,
                    start + 1..start + 1 + name.as_ref().len(),
                    end..end,
                    identity,
                )?;
                out.stack.push(id);
                let mut attributes = HashSet::new();
                for attribute in tag.attributes() {
                    let attribute =
                        attribute.map_err(|error| diagnostic(start, error.to_string()))?;
                    let key = attribute.key;
                    let raw = key.as_ref();
                    let identity = if raw == "xmlns" || raw.starts_with("xmlns:") {
                        if !valid_qname(raw) {
                            return Err(fail("Invalid namespace declaration."));
                        }
                        format!("@{raw}")
                    } else {
                        let (uri, local) = reader.resolver().resolve_attribute(key);
                        attribute_or_element(key, uri, local.as_ref(), true).map_err(fail)?
                    };
                    let value = attribute.value.as_ref();
                    if value.contains('<') {
                        return Err(fail("An XML attribute cannot contain a literal <."));
                    }
                    let decoded = unescape_xml(value).map_err(fail)?;
                    if !attributes.insert(identity.clone()) {
                        return Err(fail(
                            "Duplicate attribute with the same namespace and local name.",
                        ));
                    }
                    if raw == "xml:space" {
                        out.nodes[id as usize].preserve = decoded != "default";
                    }
                    let key_start = raw.as_ptr() as usize - source.as_ptr() as usize;
                    let value_start = value.as_ptr() as usize - source.as_ptr() as usize;
                    out.push(
                        ATTRIBUTE,
                        key_start..value_start + value.len() + 1,
                        key_start..key_start + raw.len(),
                        value_start..value_start + value.len(),
                        identity,
                    )?;
                }
                if matches!(event, Event::Empty(_)) {
                    out.stack.pop();
                    out.nodes[id as usize].next = out.nodes.len();
                }
            }
            Event::End(_) => {
                if !in_root {
                    return Err(fail("Unexpected closing tag."));
                }
                let id = out.stack.pop().expect("open element") as usize;
                out.nodes[id].span.end = end;
                out.nodes[id].close = Some(start);
                out.nodes[id].next = out.nodes.len();
            }
            Event::Text(_) | Event::GeneralRef(_) => {
                let raw = &source[start..end];
                if !in_root {
                    if !raw
                        .bytes()
                        .all(|byte| matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
                    {
                        return Err(fail("Unexpected text outside the root element."));
                    }
                    continue;
                }
                if raw.contains("]]>") {
                    return Err(fail("The sequence ]]> is only allowed to close CDATA."));
                }
                if matches!(event, Event::GeneralRef(_)) {
                    unescape_xml(raw).map_err(fail)?;
                }
                let parent = *out.stack.last().expect("open element");
                if let Some(node) = out.nodes.last_mut()
                    && node.kind == TEXT
                    && node.parent == parent
                    && node.span.end == start
                {
                    node.span.end = end;
                    node.value.end = end;
                } else {
                    out.push(TEXT, start..end, start..start, start..end, "text()".into())?;
                }
            }
            Event::CData(_) => {
                if !in_root {
                    return Err(fail("CDATA must be inside the root element."));
                }
                out.push(
                    CDATA,
                    start..end,
                    start..start,
                    start + 9..end - 3,
                    "cdata()".into(),
                )?;
            }
            Event::Comment(_) => {
                out.push(
                    "comment",
                    start..end,
                    start..start,
                    start + 4..end - 3,
                    "comment()".into(),
                )?;
            }
            Event::PI(pi) => {
                let target = pi.target();
                if !valid_qname(target) || target.eq_ignore_ascii_case("xml") {
                    return Err(fail("Invalid instruction target."));
                }
                out.push(
                    "instruction",
                    start..end,
                    start + 2..start + 2 + target.len(),
                    start + 2 + target.len()..end - 2,
                    "processing-instruction()".into(),
                )?;
            }
        }
    }
    if !root || out.stack.len() != 1 {
        return Err(diagnostic(
            source.len(),
            "XML requires one complete root element.",
        ));
    }
    out.nodes[0].next = out.nodes.len();
    let mut groups: HashMap<(u32, &str), (usize, usize)> = HashMap::new();
    let (ordinals, records): (Vec<_>, Vec<_>) = out
        .nodes
        .iter()
        .enumerate()
        .skip(1)
        .map(|(id, node)| {
            let group = groups
                .entry((node.parent, &node.identity))
                .or_insert((id, 0));
            group.1 += 1;
            (group.1, group.0)
        })
        .unzip();
    let repeated: Vec<_> = out
        .nodes
        .iter()
        .skip(1)
        .zip(records)
        .map(|(node, first)| {
            (node.kind == ELEMENT && groups[&(node.parent, node.identity.as_str())].1 > 1)
                .then_some(first as u32)
        })
        .collect();
    drop(groups);
    for ((node, sibling), records) in out.nodes.iter_mut().skip(1).zip(ordinals).zip(repeated) {
        node.sibling = sibling;
        node.records = records;
    }
    Ok(out.nodes)
}

fn label(source: &str, node: &XmlNode) -> String {
    match node.kind {
        DOCUMENT => "document".into(),
        ATTRIBUTE => format!("@{}", &source[node.name.clone()]),
        ELEMENT => source[node.name.clone()].into(),
        _ => node.identity.clone(),
    }
}

fn segment(node: &XmlNode) -> String {
    if node.kind == ATTRIBUTE {
        node.identity.clone()
    } else {
        format!("{}[{}]", node.identity, node.sibling)
    }
}

fn path(nodes: &[XmlNode], id: usize) -> String {
    bounded_path(nodes, id, usize::MAX).expect("unlimited XML path")
}

pub(super) fn bounded_path(nodes: &[XmlNode], mut id: usize, limit: usize) -> Option<String> {
    let mut segments = Vec::new();
    let mut bytes = 0;
    while id > 0 {
        let node = &nodes[id];
        if node.identity.len() > limit {
            return None;
        }
        let part = segment(node);
        bytes += part.len() + 1;
        if bytes > limit {
            return None;
        }
        segments.push(part);
        id = node.parent as usize;
    }
    segments.reverse();
    Some(format!("/{}", segments.join("/")))
}

fn node_preview(source: &str, node: &XmlNode) -> String {
    if node.kind == ELEMENT {
        return format!("<{}>", preview(&source[node.name.clone()]));
    }
    let raw = &source[node.value.clone()];
    if matches!(node.kind, TEXT | ATTRIBUTE)
        && raw.len() <= MAX_MARKUP
        && let Ok(decoded) = unescape_xml(raw)
    {
        return preview(&decoded);
    }
    preview(raw)
}

pub fn inspect_xml(source: &str) -> Result<Vec<Node>, Diagnostic> {
    if source.len() > MAX_BYTES {
        return Err(diagnostic(0, "The draft exceeds the editable size limit."));
    }
    let nodes = parse(source, 4 * 1024 * 1024, || false).map_err(|mut error| {
        error.offset = crate::offset_to_utf16(source, error.offset);
        error
    })?;
    let offsets: Vec<_> = source
        .char_indices()
        .scan(0, |units, (byte, ch)| {
            let result = (byte, *units);
            *units += ch.len_utf16();
            Some(result)
        })
        .collect();
    let units = source.encode_utf16().count();
    let to_utf16 = |byte| {
        offsets
            .get(offsets.partition_point(|&(at, _)| at < byte))
            .map_or(units, |&(_, units)| units)
    };
    Ok(nodes
        .iter()
        .enumerate()
        .map(|(id, node)| Node {
            parent: (id > 0).then_some(node.parent as usize),
            next: node.next,
            depth: node.depth,
            label: label(source, node),
            kind: node.kind,
            preview: node_preview(source, node),
            children: node.children.len(),
            entry_start: to_utf16(node.span.start),
            start: to_utf16(node.span.start),
            end: to_utf16(node.span.end),
            duplicate: false,
            path: (id > 0).then(|| segment(node)),
            records: node.records,
        })
        .collect())
}

impl PagedXml {
    pub fn new(source: String, budget: usize) -> Self {
        Self::with_cancel(source, budget, || false)
    }

    pub fn with_cancel(source: String, budget: usize, cancelled: impl Fn() -> bool) -> Self {
        let index = parse(
            &source,
            budget.saturating_sub(source.capacity().saturating_mul(2)),
            cancelled,
        );
        let raw = PagedJson::with_index(source, Err(diagnostic(0, "XML source")));
        Self {
            raw,
            index,
            layout: OnceLock::new(),
        }
    }

    pub fn retained_bytes(&self) -> usize {
        self.raw.retained_bytes()
            + self.index.as_ref().map_or(0, |nodes| {
                nodes.capacity() * std::mem::size_of::<XmlNode>()
                    + nodes
                        .iter()
                        .map(|node| {
                            node.identity.capacity()
                                + node.children.capacity() * 4
                                + 2 * std::mem::size_of::<(usize, usize)>()
                        })
                        .sum::<usize>()
            })
    }

    pub fn exceeded_budget(&self) -> bool {
        self.index
            .as_ref()
            .is_err_and(|error| error.message == "XML structure exceeds the index budget.")
    }

    pub fn breadcrumbs(&self, mut id: u32) -> Vec<Breadcrumb> {
        let Ok(nodes) = &self.index else {
            return Vec::new();
        };
        let mut items = Vec::new();
        while let Some(node) = nodes.get(id as usize) {
            items.push(Breadcrumb {
                id,
                label: if id == 0 {
                    String::new()
                } else {
                    preview(&segment(node))
                },
                position: node.position,
                duplicate: false,
            });
            if id == 0 {
                break;
            }
            id = node.parent;
        }
        items.reverse();
        items
    }

    pub fn page(&self, scope: u32, offset: usize) -> Result<Page, &Diagnostic> {
        let nodes = self.index.as_ref()?;
        let scope = if (scope as usize) < nodes.len() {
            scope
        } else {
            0
        };
        let node = &nodes[scope as usize];
        let offset = offset.min(node.children.len().saturating_sub(1)) / PAGE_ROWS * PAGE_ROWS;
        let row = |id: u32| {
            let node = &nodes[id as usize];
            Row {
                id,
                label: label(&self.raw.source, node),
                kind: node.kind,
                preview: node_preview(&self.raw.source, node),
                children: node.children.len() as u32,
                start: node.span.start,
                end: node.span.end,
                duplicate: false,
                records: node.records,
                path: Some(if id == scope {
                    path(nodes, id as usize)
                } else {
                    segment(node)
                }),
            }
        };
        Ok(Page {
            scope: row(scope),
            parent: (scope > 0).then_some(node.parent),
            parent_offset: node.position,
            offset,
            rows: node
                .children
                .iter()
                .skip(offset)
                .take(PAGE_ROWS)
                .copied()
                .map(row)
                .collect(),
        })
    }

    pub fn prepare_format(&self) -> Result<(), String> {
        let nodes = self.index.as_ref().map_err(|error| error.message.clone())?;
        self.layout.get_or_init(|| {
            let mut changes = Vec::new();
            for node in nodes {
                if node.kind != ELEMENT
                    || node.preserve
                    || node
                        .children
                        .iter()
                        .any(|&child| matches!(nodes[child as usize].kind, TEXT | CDATA))
                {
                    continue;
                }
                let mut children = node
                    .children
                    .iter()
                    .map(|&child| &nodes[child as usize])
                    .filter(|child| child.kind != ATTRIBUTE)
                    .peekable();
                if children.peek().is_none() {
                    continue;
                }
                changes.extend(children.map(|child| (child.span.start, node.depth)));
                changes.extend(node.close.map(|close| (close, node.depth - 1)));
            }
            changes.sort_unstable();
            changes
        });
        Ok(())
    }

    pub fn draft_layout(&self) -> Result<Vec<(usize, usize)>, String> {
        self.prepare_format()?;
        let mut byte = 0;
        let mut units = 0;
        Ok(self
            .layout
            .get()
            .expect("prepared XML layout")
            .iter()
            .map(|&(position, depth)| {
                units += self.raw.source[byte..position].encode_utf16().count();
                byte = position;
                (units, depth)
            })
            .collect())
    }

    pub fn source_page(
        &self,
        position: usize,
        end: Option<usize>,
        formatted: bool,
    ) -> Result<SourcePage, String> {
        let mut page = self.raw.source_range_inner(position, end);
        let source = &self.raw.source;
        let start = page.start;
        let mut removed = 0;
        let mut wide = Vec::new();
        if !page.text.is_ascii() {
            for (offset, ch) in page.text.char_indices().filter(|(_, ch)| !ch.is_ascii()) {
                removed += ch.len_utf8() - ch.len_utf16();
                wide.push((start + offset + ch.len_utf8(), removed));
            }
        }
        let utf16_at = |byte| {
            let index = wide.partition_point(|&(end, _)| end <= byte);
            byte - start - index.checked_sub(1).map_or(0, |i| wide[i].1)
        };
        if let Ok(nodes) = &self.index {
            let index = nodes.partition_point(|node| node.span.start < page.start);
            let color = |range: Range<usize>, kind| {
                let (from, to) = (range.start.max(page.start), range.end.min(page.end));
                (from < to).then(|| (utf16_at(from), utf16_at(to), kind))
            };
            for node in &nodes[index.saturating_sub(1)..] {
                if node.span.start >= page.end {
                    break;
                }
                if let Some(token) = color(node.name.clone(), "key") {
                    page.tokens.push(token);
                }
                if node.kind != ELEMENT
                    && let Some(token) = color(node.value.clone(), "string")
                {
                    page.tokens.push(token);
                }
            }
        }
        if !formatted {
            return Ok(page);
        }
        let changes = self.layout.get().ok_or("Preview is still preparing.")?;
        let first = changes.partition_point(|&(pos, _)| pos < page.start);
        page.line += first;
        let mut byte = page.start;
        let mut output = String::with_capacity(page.text.len());
        let mut shifts = Vec::new();
        let mut added = 0;
        for &(pos, depth) in &changes[first..] {
            if pos >= page.end {
                break;
            }
            let raw = utf16_at(pos);
            let at = raw + added;
            let len = depth * 2 + 1;
            page.insertions.push((at, at + len));
            output.push_str(&source[byte..pos]);
            output.push('\n');
            output.extend(std::iter::repeat_n(' ', depth * 2));
            byte = pos;
            added += len;
            shifts.push((raw, added));
        }
        let shifted = |position, include_boundary| {
            let index = shifts.partition_point(|&(raw, _)| {
                raw < position || (include_boundary && raw == position)
            });
            position + index.checked_sub(1).map_or(0, |i| shifts[i].1)
        };
        page.anchor = shifted(page.anchor, true);
        page.highlight_end = page.highlight_end.map(|end| shifted(end, false));
        for (start, end, _) in &mut page.tokens {
            *start = shifted(*start, true);
            *end = shifted(*end, false);
        }
        output.push_str(&source[byte..page.end]);
        page.text = output;
        Ok(page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_namespaces_and_source_spans() {
        let source = "\u{feff}<?xml version=\"1.0\" encoding=\"UTF-8\"?>\r\n<r xmlns=\"urn:a\" xmlns:q=\"urn:q\">🚀<i key = '' q:code=\"A&amp;B\"/>tail<![CDATA[<&>]]><!--end--><?target payload?><i xmlns=\"urn:b\"/><i/></r>";
        let nodes = parse(source, 4 * MAX_BYTES, || false).unwrap();
        let attribute = nodes
            .iter()
            .find(|node| node.identity == "@Q{urn:q}code")
            .unwrap();
        assert_eq!(&source[attribute.span.clone()], "q:code=\"A&amp;B\"");
        assert_eq!(node_preview(source, attribute), "A&B");
        let empty = nodes.iter().find(|node| node.identity == "@key").unwrap();
        assert_eq!(&source[empty.span.clone()], "key = ''");
        let elements: Vec<_> = nodes.iter().filter(|node| node.kind == ELEMENT).collect();
        assert_eq!(elements[1].identity, "Q{urn:a}i");
        assert_eq!(elements[2].identity, "Q{urn:b}i");
        assert_eq!(elements[3].sibling, 2);
        assert_eq!(elements[3].records, elements[1].records);
        assert_ne!(elements[2].records, elements[1].records);
        assert!(
            nodes
                .iter()
                .any(|node| node.kind == CDATA && &source[node.value.clone()] == "<&>")
        );
        let editor = inspect_xml(source).unwrap();
        let offset = editor
            .iter()
            .find(|node| node.label == "@q:code")
            .unwrap()
            .start;
        assert_eq!(
            offset,
            source[..attribute.span.start].encode_utf16().count()
        );
    }

    #[test]
    fn rejects_malformed_xml_and_keeps_external_references_inert() {
        for source in [
            "<r/><s/>",
            "<r><a></r>",
            "<r><x:child/></r>",
            "<r xmlns:a='urn:a' xmlns:b='urn:a' a:k='1' b:k='2'/>",
            "<r>&unknown;</r>",
            "<r>&#0;</r>",
            "<!DOCTYPE r SYSTEM 'file:///unavailable'><r/>",
            "<?xml version='1.0' encoding='UTF-16'?><r/>",
        ] {
            assert!(parse(source, 4 * MAX_BYTES, || false).is_err(), "{source}");
        }
        let accepted = "<?xml-stylesheet href='file:///unavailable'?><r xmlns:xi='http://www.w3.org/2001/XInclude'><xi:include href='file:///unavailable'/></r>";
        assert!(parse(accepted, 4 * MAX_BYTES, || false).is_ok());
        assert!(parse(accepted, 0, || false).is_err());
        assert!(parse(accepted, 4 * MAX_BYTES, || true).is_err());
    }

    #[test]
    fn display_indentation_respects_mixed_content_and_space() {
        let source = "<r><list><a/><a/></list><mixed>A<b/>B</mixed><space xml:space='preserve'><a/><b/></space></r>";
        let document = PagedXml::new(source.into(), 4 * MAX_BYTES);
        document.prepare_format().unwrap();
        let start = source.find("A<b/>").unwrap();
        let page = document.source_page(start, Some(start + 6), true).unwrap();
        assert!(page.text.contains("<list>\n    <a/>\n    <a/>\n  </list>"));
        assert!(page.text.contains("<mixed>A<b/>B</mixed>"));
        assert!(page.text.contains("space='preserve'><a/><b/></space>"));
        assert_eq!(
            &page.text[page.anchor..page.highlight_end.unwrap()],
            "A<b/>B"
        );
        assert_eq!(document.source_page(0, None, false).unwrap().text, source);
    }

    #[test]
    fn indexes_dense_xml_within_budget_and_pages_repeated_children() {
        let source = format!(
            "<feed>{}</feed>",
            "<entry id='007'><value>xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx</value></entry>"
                .repeat(20_001)
        );
        let budget = 64 * 1024 * 1024;
        let document = PagedXml::new(source, budget);
        assert!(document.retained_bytes() < budget);
        let root = document.page(0, 0).unwrap().rows[0].id;
        let last = document.page(root, 20_000).unwrap();
        assert_eq!(last.scope.children, 20_001);
        assert_eq!(last.rows[0].path.as_deref(), Some("entry[20001]"));
        let row = &last.rows[0];
        let page = document
            .source_page(row.start, Some(row.end), false)
            .unwrap();
        assert!(page.text[page.anchor..page.highlight_end.unwrap()].starts_with("<entry"));
    }
}
