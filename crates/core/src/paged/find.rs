use super::{
    Index, Kind, PAGE_ROWS, PagedJson, PagedXml,
    xml::{XmlNode, unescape_xml},
};
use crate::{MAX_BYTES, offset_to_utf16};
use memchr::{memchr, memmem::Finder};
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use std::io::Read;

const MATCH_LIMIT: usize = 4096;
const CHUNK: usize = 256 * 1024;
const REGEX_BYTES: usize = 16 * MAX_BYTES;

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FindOptions {
    term: String,
    scope: Scope,
    case_sensitive: bool,
    regex: bool,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Scope {
    Both,
    Keys,
    Values,
    Source,
}

#[derive(Default, Serialize)]
pub struct FindResult {
    matches: Vec<[usize; 2]>,
    targets: Vec<Option<FindTarget>>,
    partial: bool,
    raw: bool,
    continuation: Option<usize>,
}

#[derive(Serialize)]
pub struct FindTarget {
    pub(super) node: u32,
    pub(super) scope: u32,
    pub(super) offset: usize,
    pub(super) records: Option<u32>,
}

impl PagedJson {
    pub fn target_at(&self, position: usize) -> Option<FindTarget> {
        self.index.as_ref().ok()?.find_target(position)
    }
}

pub const FIND_CONTEXT_RADIUS: usize = 48;
pub const FIND_CONTEXT_MATCH: usize = 128;

#[derive(Deserialize)]
pub struct FindContextRequest {
    pub range: [usize; 2],
    pub node: Option<u32>,
}

#[derive(Serialize)]
pub struct FindContext {
    pub path: Option<String>,
    before: String,
    matched: String,
    after: String,
}

impl FindContext {
    pub fn new(source: &str, [start, end]: [usize; 2], path: Option<String>) -> Self {
        let start = source.floor_char_boundary(start.min(source.len()));
        let end = end.max(start);
        let shown_end =
            source.ceil_char_boundary(end.min(start + FIND_CONTEXT_MATCH).min(source.len()));
        let left = source.floor_char_boundary(start.saturating_sub(FIND_CONTEXT_RADIUS));
        let right = source.ceil_char_boundary(
            shown_end
                .saturating_add(FIND_CONTEXT_RADIUS)
                .min(source.len()),
        );
        let after = if shown_end < end {
            "…"
        } else {
            &source[shown_end..right]
        };
        Self {
            path,
            before: source[left..start].into(),
            matched: source[start..shown_end].into(),
            after: after.into(),
        }
    }
}

impl Index {
    fn context_path(&self, source: &str, mut id: u32) -> Option<String> {
        let mut parts = Vec::new();
        let mut bytes = 0;
        loop {
            let entry = self.entries.get(id as usize)?;
            if entry.parent == u32::MAX {
                break;
            }
            let (start, end) = entry.key;
            let part = if end == 0 {
                entry.position.to_string()
            } else {
                if end - start > 1024 {
                    return None;
                }
                super::decode_string(&source[start as usize..end as usize])?
                    .replace('~', "~0")
                    .replace('/', "~1")
            };
            bytes += part.len() + 1;
            if bytes > 1024 {
                return None;
            }
            parts.push(part);
            id = entry.parent;
        }
        parts.reverse();
        Some(if parts.is_empty() {
            String::new()
        } else {
            format!("/{}", parts.join("/"))
        })
    }

    fn find_target(&self, position: usize) -> Option<FindTarget> {
        let start = |entry: &super::Entry| {
            if entry.key.1 == 0 {
                entry.start
            } else {
                entry.key.0
            }
        };
        // Entries are in source order, including the keys that precede their values.
        let mut node = self
            .entries
            .partition_point(|entry| start(entry) as usize <= position)
            .checked_sub(1)? as u32;
        while self.entries.get(node as usize)?.end as usize <= position {
            node = self.entries[node as usize].parent;
        }
        Some(self.target(node))
    }

    fn target(&self, node: u32) -> FindTarget {
        let entry = self.entries[node as usize];
        let mut ancestor = node;
        let mut records = None;
        while let Some(entry) = self.entries.get(ancestor as usize) {
            if entry.records {
                records = Some(ancestor);
                break;
            }
            ancestor = entry.parent;
        }
        FindTarget {
            node,
            scope: if entry.parent == u32::MAX {
                node
            } else {
                entry.parent
            },
            offset: entry.position as usize / PAGE_ROWS * PAGE_ROWS,
            records,
        }
    }
}

pub fn find_draft(
    source: String,
    options: &FindOptions,
    cancelled: impl Fn() -> bool,
) -> Result<FindResult, String> {
    find_draft_from(source, options, 0, cancelled)
}

pub fn find_draft_from(
    source: String,
    options: &FindOptions,
    from: usize,
    cancelled: impl Fn() -> bool,
) -> Result<FindResult, String> {
    if source.len() > MAX_BYTES {
        return Err("This draft exceeds the editable size limit.".into());
    }
    let document = PagedJson::new(source);
    let mut result = document.find_from(options, from, cancelled)?;
    draft_offsets(&mut result, &document.source);
    Ok(result)
}

fn draft_offsets(result: &mut FindResult, source: &str) {
    let mut positions: Vec<_> = result.matches.iter().flatten().copied().collect();
    positions.sort_unstable();
    positions.dedup();
    let mut last = 0;
    let mut utf16 = 0;
    let offsets: Vec<_> = positions
        .iter()
        .map(|&position| {
            utf16 += offset_to_utf16(&source[last..position], position - last);
            last = position;
            utf16
        })
        .collect();
    for offset in result.matches.iter_mut().flatten() {
        *offset = offsets[positions.binary_search(offset).expect("known match offset")];
    }
}

fn xml_target(nodes: &[XmlNode], node: u32) -> FindTarget {
    let entry = &nodes[node as usize];
    let mut parent = node;
    let records = loop {
        let ancestor = &nodes[parent as usize];
        if ancestor.records.is_some() || parent == 0 {
            break ancestor.records;
        }
        parent = ancestor.parent;
    };
    FindTarget {
        node,
        scope: entry.parent,
        offset: entry.position / PAGE_ROWS * PAGE_ROWS,
        records,
    }
}

impl PagedXml {
    pub fn find_context(&self, hit: &FindContextRequest) -> FindContext {
        let path = self.index.as_ref().ok().and_then(|nodes| {
            let id = hit.node? as usize;
            nodes.get(id)?;
            super::xml::bounded_path(nodes, id, 1024)
        });
        FindContext::new(&self.raw.source, hit.range, path)
    }

    pub fn find_from(
        &self,
        options: &FindOptions,
        from: usize,
        cancelled: impl Fn() -> bool,
        editor: bool,
    ) -> Result<FindResult, String> {
        let source = &self.raw.source;
        let nodes = self.index.as_ref().ok();
        let mut scan = Scan {
            matcher: Matcher::new(options)?,
            index: None,
            result: FindResult::default(),
            regex_bytes: REGEX_BYTES,
            cancelled,
            from,
        };
        if let Some(nodes) = nodes.filter(|_| !matches!(options.scope, Scope::Source)) {
            let expanded = !options.regex
                && (options.term.starts_with("Q{") || options.term.starts_with("@Q{"));
            for (id, node) in nodes.iter().enumerate().skip(1) {
                if node.span.end < from {
                    continue;
                }
                let target = || Some(xml_target(nodes, id as u32));
                if !node.name.is_empty()
                    && !matches!(options.scope, Scope::Values)
                    && !scan.search_token(
                        if expanded {
                            &node.identity
                        } else {
                            &source[node.name.clone()]
                        },
                        |start, end| {
                            if expanded {
                                [node.name.start, node.name.end]
                            } else {
                                [node.name.start + start, node.name.start + end]
                            }
                        },
                        |_| target(),
                    )
                {
                    break;
                }
                if node.value.is_empty()
                    || matches!(options.scope, Scope::Keys)
                    || !matches!(node.kind, "attribute" | "text" | "cdata")
                {
                    continue;
                }
                let raw = &source[node.value.clone()];
                if node.kind != "cdata" && raw.contains('&') {
                    if raw.len() > MAX_BYTES {
                        scan.result.partial = true;
                        continue;
                    }
                    let Ok(decoded) = unescape_xml(raw) else {
                        continue;
                    };
                    let mut shifts = Vec::new();
                    let mut removed = 0;
                    for (start, _) in raw.match_indices('&') {
                        let stop = start + raw[start..].find(';').expect("validated reference") + 1;
                        let length = unescape_xml(&raw[start..stop])
                            .expect("validated reference")
                            .len();
                        removed += stop - start - length;
                        shifts.push((stop - removed, removed));
                    }
                    let original = |at| {
                        at + shifts[..shifts.partition_point(|&(end, _)| end <= at)]
                            .last()
                            .map_or(0, |&(_, total)| total)
                    };
                    if !scan.search_token(
                        &decoded,
                        |start, end| {
                            [
                                node.value.start + original(start),
                                node.value.start + original(end),
                            ]
                        },
                        |_| target(),
                    ) {
                        break;
                    }
                } else if !scan.search_token(
                    raw,
                    |start, end| [node.value.start + start, node.value.start + end],
                    |_| target(),
                ) {
                    break;
                }
            }
        } else {
            scan.result.raw = true;
            let start = if options.regex {
                0
            } else {
                source.ceil_char_boundary(from.min(source.len()))
            };
            scan.search_token(
                &source[start..],
                |a, b| [start + a, start + b],
                |at| {
                    let nodes = nodes?;
                    let mut id = nodes
                        .partition_point(|node| node.span.start <= at)
                        .checked_sub(1)?;
                    while id > 0 && nodes[id].span.end <= at {
                        id = nodes[id].parent as usize;
                    }
                    Some(xml_target(nodes, id as u32))
                },
            );
        }
        if editor {
            draft_offsets(&mut scan.result, source);
        }
        Ok(scan.result)
    }
}

impl PagedJson {
    pub fn find_context(&self, hit: &FindContextRequest) -> FindContext {
        let path = self
            .index
            .as_ref()
            .ok()
            .and_then(|index| index.context_path(&self.source, hit.node?));
        FindContext::new(&self.source, hit.range, path)
    }

    pub fn find(
        &self,
        options: &FindOptions,
        cancelled: impl Fn() -> bool,
    ) -> Result<FindResult, String> {
        self.find_from(options, 0, cancelled)
    }

    pub fn find_from(
        &self,
        options: &FindOptions,
        from: usize,
        cancelled: impl Fn() -> bool,
    ) -> Result<FindResult, String> {
        let matcher = Matcher::new(options)?;
        let index = self.index.as_ref().ok();
        let mut scan = Scan {
            matcher,
            index,
            result: FindResult::default(),
            regex_bytes: REGEX_BYTES,
            cancelled,
            from,
        };
        scan.result.raw = index.is_none() || matches!(options.scope, Scope::Source);
        if scan.result.raw {
            let start = if options.regex {
                0
            } else {
                self.source.ceil_char_boundary(from.min(self.source.len()))
            };
            scan.token(&self.source[start..], start, false, None);
        } else if let Some(index) = index {
            for (id, entry) in index.entries.iter().enumerate() {
                if (entry.end as usize) < from {
                    continue;
                }
                let node = Some(id as u32);
                let (start, end) = (entry.key.0 as usize, entry.key.1 as usize);
                if end != 0
                    && !matches!(options.scope, Scope::Values)
                    && !scan.token(&self.source[start..end], start, true, node)
                {
                    break;
                }
                if !matches!(options.scope, Scope::Keys)
                    && !matches!(entry.kind, Kind::Array | Kind::Object)
                    && !scan.token(
                        &self.source[entry.start as usize..entry.end as usize],
                        entry.start as usize,
                        matches!(entry.kind, Kind::String),
                        node,
                    )
                {
                    break;
                }
            }
        }
        Ok(scan.result)
    }
}

pub fn find_text(
    mut reader: impl Read,
    options: &FindOptions,
    from: usize,
    cancelled: impl Fn() -> bool,
) -> Result<FindResult, String> {
    let matcher = Matcher::new(options)?;
    let overlap = match &matcher {
        Matcher::Literal(_, overlap) | Matcher::Folded(_, overlap) => *overlap,
        Matcher::Pattern(_) => return Err("Files opened as text support literal Find.".into()),
    };
    let mut result = FindResult {
        raw: true,
        ..FindResult::default()
    };
    let mut bytes = vec![0; CHUNK + overlap + 4];
    let mut size = 0;
    let mut base = from;
    loop {
        if cancelled() {
            result.partial = true;
            break;
        }
        while size < bytes.len() {
            let read = reader
                .read(&mut bytes[size..])
                .map_err(|_| "Could not read the file during Find.")?;
            if read == 0 {
                break;
            }
            size += read;
        }
        if size == 0 {
            break;
        }
        let full = size == bytes.len();
        let text = match std::str::from_utf8(&bytes[..size]) {
            Ok(text) => text,
            Err(error) if full && error.error_len().is_none() => {
                std::str::from_utf8(&bytes[..error.valid_up_to()]).expect("valid UTF-8 prefix")
            }
            Err(_) => return Err("This file contains invalid UTF-8.".into()),
        };
        let limit = if full {
            text.floor_char_boundary(CHUNK)
        } else {
            text.len()
        };
        let consumed = matcher.literal_hits(text, limit, |start, end| {
            if cancelled() {
                result.partial = true;
                return false;
            }
            if result.matches.len() == MATCH_LIMIT {
                result.continuation = Some(base + start);
                result.partial = true;
                return false;
            }
            result.matches.push([base + start, base + end]);
            true
        });
        let Some(consumed) = consumed else {
            break;
        };
        if !full {
            break;
        }
        bytes.copy_within(consumed..size, 0);
        size -= consumed;
        base += consumed;
    }
    Ok(result)
}

enum Matcher<'a> {
    Literal(Box<Finder<'a>>, usize),
    Folded(Regex, usize),
    Pattern(Regex),
}

impl<'a> Matcher<'a> {
    fn new(options: &'a FindOptions) -> Result<Self, String> {
        let term = &options.term;
        if term.is_empty() || term.len() > 512 {
            return Err("Enter a search term up to 512 UTF-8 bytes.".into());
        }
        if !options.regex && options.case_sensitive {
            return Ok(Self::Literal(
                Box::new(Finder::new(term.as_bytes())),
                term.len(),
            ));
        }
        let pattern = if options.regex {
            term.clone()
        } else {
            regex::escape(term)
        };
        let pattern = RegexBuilder::new(&pattern)
            .case_insensitive(!options.case_sensitive)
            .size_limit(512 * 1024)
            .dfa_size_limit(512 * 1024)
            .nest_limit(32)
            .build()
            .map_err(|error| error.to_string())?;
        Ok(if options.regex {
            Self::Pattern(pattern)
        } else {
            Self::Folded(pattern, 4 * term.chars().count())
        })
    }

    fn literal_hits(
        &self,
        text: &str,
        limit: usize,
        mut add: impl FnMut(usize, usize) -> bool,
    ) -> Option<usize> {
        let mut consumed = limit;
        let mut save = |start, end| {
            consumed = consumed.max(end);
            add(start, end)
        };
        let complete = match self {
            Self::Literal(finder, len) => finder
                .find_iter(text.as_bytes())
                .take_while(|&start| start < limit)
                .all(|start| save(start, start + len)),
            Self::Folded(regex, _) => regex
                .find_iter(text)
                .take_while(|hit| hit.start() < limit)
                .all(|hit| save(hit.start(), hit.end())),
            Self::Pattern(_) => unreachable!(),
        };
        complete.then_some(consumed)
    }
}

struct Scan<'a, F> {
    matcher: Matcher<'a>,
    index: Option<&'a Index>,
    result: FindResult,
    regex_bytes: usize,
    cancelled: F,
    from: usize,
}

impl<F: Fn() -> bool> Scan<'_, F> {
    fn token(&mut self, raw: &str, base: usize, quoted: bool, node: Option<u32>) -> bool {
        if (self.cancelled)() {
            self.result.partial = true;
            return false;
        }
        let mut escaped = None;
        let (text, base) = if quoted {
            let inner = &raw[1..raw.len() - 1];
            if memchr(b'\\', inner.as_bytes()).is_none() {
                (std::borrow::Cow::Borrowed(inner), base + 1)
            } else if raw.len() <= MAX_BYTES
                && let Some(decoded) = super::decode_string(raw)
            {
                escaped = Some(EscapedOffsets::new(inner));
                (decoded, base + 1)
            } else {
                // shortcut: bound decoding memory until long escaped tokens are streamed.
                self.result.partial = true;
                return true;
            }
        } else {
            (std::borrow::Cow::Borrowed(raw), base)
        };

        let index = self.index;
        self.search_token(
            &text,
            |start, end| {
                let [start, end] = escaped.as_mut().map_or([start, end], |offsets| {
                    [offsets.advance(start), offsets.advance(end)]
                });
                [base + start, base + end]
            },
            |at| {
                index.and_then(|index| match node {
                    Some(id) => Some(index.target(id)),
                    None => index.find_target(at),
                })
            },
        )
    }

    fn search_token(
        &mut self,
        text: &str,
        mut coordinates: impl FnMut(usize, usize) -> [usize; 2],
        target: impl Fn(usize) -> Option<FindTarget>,
    ) -> bool {
        let result = &mut self.result;
        let mut add = |start, end| {
            if (self.cancelled)() {
                result.partial = true;
                return false;
            }
            let [start, end] = coordinates(start, end);
            if start < self.from {
                return true;
            }
            if result.matches.len() == MATCH_LIMIT {
                result.partial = true;
                if !matches!(self.matcher, Matcher::Pattern(_)) {
                    result.continuation = Some(start);
                }
                return false;
            }
            result.matches.push([start, end]);
            result.targets.push(target(start));
            true
        };

        let overlap = match &self.matcher {
            Matcher::Pattern(regex) => {
                if text.len() > MAX_BYTES {
                    self.result.partial = true;
                    return true;
                }
                let mut hits = regex.find_iter(text);
                let mut offset = 0;
                loop {
                    let work = (text.len() - offset).max(1);
                    if work > self.regex_bytes || (self.cancelled)() {
                        result.partial = true;
                        return false;
                    }
                    self.regex_bytes -= work;
                    let Some(found) = hits.next() else {
                        return true;
                    };
                    if !add(found.start(), found.end()) {
                        return false;
                    }
                    offset = found.end();
                }
            }
            Matcher::Literal(_, overlap) | Matcher::Folded(_, overlap) => *overlap,
        };
        let mut cursor = 0;
        while cursor < text.len() {
            if (self.cancelled)() {
                self.result.partial = true;
                return false;
            }
            let limit = text.ceil_char_boundary((cursor + CHUNK).min(text.len()));
            let end = text.ceil_char_boundary((limit + overlap).min(text.len()));
            let next =
                self.matcher
                    .literal_hits(&text[cursor..end], limit - cursor, |start, end| {
                        add(cursor + start, cursor + end)
                    });
            let Some(next) = next else {
                return false;
            };
            cursor += next;
        }
        true
    }
}

struct EscapedOffsets<'a> {
    raw: &'a str,
    original: usize,
    decoded: usize,
}

impl<'a> EscapedOffsets<'a> {
    fn new(raw: &'a str) -> Self {
        Self {
            raw,
            original: 0,
            decoded: 0,
        }
    }

    fn advance(&mut self, target: usize) -> usize {
        while self.decoded < target {
            let rest = &self.raw[self.original..];
            let head = rest
                .chars()
                .next()
                .expect("decoded positions are in the string");
            let (original, decoded) = if head != '\\' {
                (head.len_utf8(), head.len_utf8())
            } else if rest.as_bytes()[1] != b'u' {
                (2, 1)
            } else {
                let code = u16::from_str_radix(&rest[2..6], 16).expect("validated escape");
                if (0xd800..=0xdbff).contains(&code) {
                    (12, 4)
                } else {
                    (
                        6,
                        char::from_u32(u32::from(code))
                            .expect("validated escape")
                            .len_utf8(),
                    )
                }
            };
            self.original += original;
            self.decoded += decoded;
        }
        self.original
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn xml_find_maps_escaped_values_to_original_source() {
        let source = "<r>🚀<x value='A&amp;B'>C&#x26;D</x></r>";
        let xml = PagedXml::new(source.into(), 4 * MAX_BYTES);
        for (term, expected) in [("A&B", "A&amp;B"), ("C&D", "C&#x26;D"), ("&B", "&amp;B")] {
            let options = FindOptions {
                term: term.into(),
                scope: Scope::Values,
                case_sensitive: true,
                regex: false,
            };
            let result = xml.find_from(&options, 0, || false, false).unwrap();
            assert_eq!(result.matches.len(), 1);
            let [start, end] = result.matches[0];
            assert_eq!(&source[start..end], expected);
            assert!(result.targets[0].is_some());
        }
    }

    #[test]
    fn xml_find_distinguishes_expanded_names() {
        let source = "<r xmlns:x='urn:a' xmlns:y='urn:b'><x:item/><y:item x:code='3'/></r>";
        let xml = PagedXml::new(source.into(), 4 * MAX_BYTES);
        for (term, expected) in [("Q{urn:b}item", "y:item"), ("@Q{urn:a}code", "x:code")] {
            let result = xml.find_from(&options(term), 0, || false, false).unwrap();
            assert_eq!(result.matches.len(), 1);
            let [start, end] = result.matches[0];
            assert_eq!(&source[start..end], expected);
        }
    }

    #[test]
    fn find_context_preserves_raw_escapes_and_bounds_unicode_snippets() {
        let source = r#"{"a/b~":["x\u0026y"]}"#;
        let json = PagedJson::new(source.into());
        let result = json.find(&options("&"), || false).unwrap();
        let context = json.find_context(&FindContextRequest {
            range: result.matches[0],
            node: result.targets[0].as_ref().map(|target| target.node),
        });
        assert_eq!(context.path.as_deref(), Some("/a~1b~0/0"));
        assert_eq!(context.matched, r"\u0026");

        let wide = "🚀".repeat(200);
        let cropped = FindContext::new(&wide, [52, wide.len()], None);
        assert_eq!(cropped.before.len(), FIND_CONTEXT_RADIUS);
        assert_eq!(cropped.matched.len(), FIND_CONTEXT_MATCH);
        assert_eq!(cropped.after, "…");
    }

    use super::*;

    fn options(term: &str) -> FindOptions {
        FindOptions {
            term: term.into(),
            scope: Scope::Both,
            case_sensitive: true,
            regex: false,
        }
    }

    #[test]
    fn streams_find_across_utf8_windows_and_resumes() {
        let query = options("🚀needle");
        let text = format!(
            "{}🚀needle {}🚀needle",
            " ".repeat(CHUNK - 1),
            "🚀needle ".repeat(MATCH_LIMIT)
        );
        let batch = find_text(text.as_bytes(), &query, 0, || false).unwrap();
        assert_eq!(batch.matches[0][0], CHUNK - 1);
        assert_eq!(batch.matches.len(), MATCH_LIMIT);
        let next = batch.continuation.unwrap();
        let rest = find_text(&text.as_bytes()[next..], &query, next, || false).unwrap();
        assert_eq!(rest.matches[0][0], next);
        assert_eq!(rest.matches.len(), 2);
        assert!(!rest.partial);
        assert!(
            find_text(text.as_bytes(), &query, 0, || true)
                .unwrap()
                .partial
        );

        let source = format!(r#"["{}"]"#, "x ".repeat(MATCH_LIMIT + 1));
        let document = PagedJson::new(source);
        let batch = document.find(&options("x"), || false).unwrap();
        let next = batch.continuation.unwrap();
        let rest = document.find_from(&options("x"), next, || false).unwrap();
        assert_eq!(rest.matches, [[next, next + 1]]);
    }

    #[test]
    fn reveals_decoded_and_duplicate_occurrences_in_source_order() {
        let doc = PagedJson::new(
            r#"{"snow":"s\u006eow🚀","snow":"snow","rocket":"\uD83D\uDE80"}"#.into(),
        );
        let result = doc.find(&options("snow"), || false).unwrap();
        assert_eq!(
            result.matches.map_slices(&doc.source),
            ["snow", r"s\u006eow", "snow", "snow"]
        );
        let result = doc.find(&options("🚀"), || false).unwrap();
        assert_eq!(
            result.matches.map_slices(&doc.source),
            ["🚀", r"\uD83D\uDE80"]
        );
    }

    #[test]
    fn links_matches_to_their_structure_nodes_and_nearest_record_array() {
        let doc = PagedJson::new(
            r#"{"events":[{"status":"missing","children":[{"status":"found"}]}],"mixed":[{},1]}"#
                .into(),
        );
        let index = doc.index.as_ref().unwrap();
        let mut query = options("found");
        for scope in [Scope::Values, Scope::Source] {
            query.scope = scope;
            let result = doc.find(&query, || false).unwrap();
            let target = result.targets[0].as_ref().unwrap();
            assert_eq!((target.node, target.scope, target.records), (6, 5, Some(4)));
            assert!(index.entries[target.records.unwrap() as usize].records);
        }
        let result = doc.find(&options("events"), || false).unwrap();
        let target = result.targets[0].as_ref().unwrap();
        assert_eq!((target.node, target.scope, target.records), (1, 0, Some(1)));
        let result = doc.find(&options("mixed"), || false).unwrap();
        assert_eq!(result.targets[0].as_ref().unwrap().records, None);
    }

    #[test]
    fn handles_raw_source_and_regex_errors_and_utf16() {
        let mut query = options("(?m)^");
        query.regex = true;
        let invalid = find_draft("🚀not json\nstill invalid".into(), &query, || false).unwrap();
        assert!(invalid.raw);
        assert_eq!(invalid.matches, [[0, 0], [11, 11]]);
        assert!(invalid.targets.iter().all(Option::is_none));
        query.term = "[".into();
        assert!(find_draft("42".into(), &query, || false).is_err());
    }

    #[test]
    fn crosses_cancellation_boundaries_and_reports_caps() {
        let doc = PagedJson::new(format!("\"{}needle here\"", "x".repeat(CHUNK - 2)));
        let mut query = options("needle");
        for sensitive in [true, false] {
            query.case_sensitive = sensitive;
            let result = doc.find(&query, || false).unwrap();
            assert_eq!(result.matches.map_slices(&doc.source), ["needle"]);
        }
        query.term = "x".into();
        assert!(doc.find(&query, || false).unwrap().partial);
        assert!(doc.find(&query, || true).unwrap().partial);
    }

    trait MatchSlices {
        fn map_slices<'a>(&self, source: &'a str) -> Vec<&'a str>;
    }

    impl MatchSlices for [[usize; 2]] {
        fn map_slices<'a>(&self, source: &'a str) -> Vec<&'a str> {
            self.iter()
                .map(|&[start, end]| &source[start..end])
                .collect()
        }
    }
}
