use super::formatter::Layout;
use super::{Diagnostic, validate_whitespace};
use jsonc_parser::{Scanner, ScannerOptions, tokens::Token};
use serde::Serialize;
use std::{collections::HashMap, mem::size_of, sync::OnceLock};

mod coordinate_map;
mod decimal;
mod disk;
mod find;
mod map_crs;
mod records;
mod xml;
pub use coordinate_map::{CoordinateMap, MapAvailability, MapMapping};
pub use disk::DiskJson;
pub use find::{
    FIND_CONTEXT_MATCH, FIND_CONTEXT_RADIUS, FindContext, FindContextRequest, FindOptions,
    FindResult, FindTarget, find_draft, find_draft_from, find_text,
};
pub use map_crs::MapCrs;
pub use records::{RecordLocation, RecordPage, RecordResult, TableQuery, XmlRecordResult};
pub use xml::{PagedXml, PayloadFormat, inspect_xml};

const PAGE_ROWS: usize = 200;
const INDEX_BUDGET_EXCEEDED: &str =
    "Structure exceeds the available index budget. JSON text is still available.";
pub const PAGE_BYTES: usize = 8 * 1024;

pub struct PagedJson {
    source: String,
    index: Result<Index, Diagnostic>,
    layout: OnceLock<Result<Vec<LayoutPage>, String>>,
    lines: Vec<usize>,
}

struct LayoutPage {
    layout: Layout,
    visible: bool,
    line: usize,
}

#[derive(Default)]
struct Index {
    entries: Vec<Entry>,
    children: Vec<u32>,
}

#[derive(Clone, Copy)]
struct Entry {
    start: u32,
    end: u32,
    key: (u32, u32),
    parent: u32,
    position: u32,
    children: (u32, u32),
    kind: Kind,
    duplicate: bool,
    records: bool,
}

impl Entry {
    fn entry_start(&self) -> u32 {
        if self.key.1 == 0 {
            self.start
        } else {
            self.key.0
        }
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Object,
    Array,
    String,
    Number,
    Boolean,
    Null,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    scope: Row,
    parent: Option<u32>,
    parent_offset: usize,
    offset: usize,
    rows: Vec<Row>,
}

#[derive(Serialize)]
pub struct Breadcrumb {
    id: u32,
    label: String,
    position: usize,
    duplicate: bool,
}

#[derive(Serialize)]
struct Row {
    id: u32,
    label: String,
    kind: &'static str,
    preview: String,
    children: u32,
    start: usize,
    end: usize,
    duplicate: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    records: Option<u32>,
}

#[derive(Serialize)]
pub struct SourcePage {
    text: String,
    start: usize,
    end: usize,
    anchor: usize,
    highlight_end: Option<usize>,
    tokens: Vec<(usize, usize, &'static str)>,
    previous: Option<usize>,
    next: Option<usize>,
    line: usize,
    continues_line: bool,
    containers: Vec<SourceContainer>,
    hidden: Vec<HiddenSource>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    insertions: Vec<(usize, usize)>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    source_segments: Vec<(usize, usize, usize)>,
}

#[derive(Serialize)]
struct SourceContainer {
    start: usize,
    close: usize,
    opening: usize,
}

#[derive(Serialize)]
struct HiddenSource {
    from: usize,
    to: usize,
    placeholder: Option<usize>,
}

pub fn newline_count(bytes: &[u8]) -> usize {
    bytes.iter().filter(|&&byte| byte == b'\n').count()
}

impl SourcePage {
    pub fn unindexed(
        text: &str,
        start: usize,
        position: usize,
        highlight_end: Option<usize>,
        previous: Option<usize>,
        next: Option<usize>,
        line: (usize, bool),
    ) -> Self {
        let local = text.floor_char_boundary(position.saturating_sub(start).min(text.len()));
        Self {
            text: text.into(),
            start,
            end: start + text.len(),
            anchor: text[..local].encode_utf16().count(),
            highlight_end: highlight_end.map(|last| {
                let last =
                    text.ceil_char_boundary(last.saturating_sub(start).clamp(local, text.len()));
                text[..last].encode_utf16().count()
            }),
            previous,
            next,
            tokens: Vec::new(),
            line: line.0,
            continues_line: line.1,
            containers: Vec::new(),
            hidden: Vec::new(),
            insertions: Vec::new(),
            source_segments: Vec::new(),
        }
    }
}

impl PagedJson {
    pub fn new(source: String) -> Self {
        Self::with_node_limit(source, 2_000_000)
    }

    pub fn with_budget(source: String, bytes: usize) -> Self {
        // Leave space for vector growth, key lookup and temporarily decoded strings.
        let nodes = bytes.saturating_sub(source.capacity().saturating_mul(2)) / 128;
        Self::with_node_limit(source, nodes)
    }

    fn with_node_limit(source: String, nodes: usize) -> Self {
        let index = Index::build(&source, nodes);
        Self::with_index(source, index)
    }

    fn with_index(source: String, index: Result<Index, Diagnostic>) -> Self {
        let mut line = 1;
        let lines = source
            .as_bytes()
            .chunks(PAGE_BYTES)
            .map(|chunk| {
                let first = line;
                line += newline_count(chunk);
                first
            })
            .collect();
        Self {
            source,
            index,
            layout: OnceLock::new(),
            lines,
        }
    }

    pub fn exceeded_budget(&self) -> bool {
        self.index
            .as_ref()
            .is_err_and(|error| error.message == INDEX_BUDGET_EXCEEDED)
    }

    pub fn retained_bytes(&self) -> usize {
        let index = self.index.as_ref().map_or(0, |index| {
            index.entries.capacity() * size_of::<Entry>()
                + index.children.capacity() * size_of::<u32>()
        });
        let checkpoints = self.lines.len() * size_of::<LayoutPage>();
        self.source.capacity() + index + checkpoints + self.lines.capacity() * size_of::<usize>()
    }

    pub fn write_formatted(&self, output: impl std::io::Write) -> Result<(), String> {
        self.index.as_ref().map_err(|error| error.message.clone())?;
        super::formatter::format_copy(&self.source, output)
    }

    pub fn prepare_format(&self) -> Result<(), String> {
        self.index.as_ref().map_err(|error| error.message.clone())?;
        self.layout
            .get_or_init(|| {
                let mut checkpoint = Layout::default();
                let mut line = 1;
                let mut pages = Vec::with_capacity(self.source.len().div_ceil(PAGE_BYTES));
                for offset in (0..self.source.len()).step_by(PAGE_BYTES) {
                    let mut page = LayoutPage {
                        layout: checkpoint,
                        visible: false,
                        line,
                    };
                    let start = self.source.ceil_char_boundary(offset);
                    let end = self
                        .source
                        .ceil_char_boundary((offset + PAGE_BYTES).min(self.source.len()));
                    for byte in self.source.as_bytes()[start..end].iter().copied() {
                        if let Some((gap, _)) = checkpoint.advance(byte)? {
                            page.visible = true;
                            line += usize::from(gap == "\n");
                        }
                    }
                    pages.push(page);
                }
                Ok(pages)
            })
            .as_ref()
            .map(|_| ())
            .map_err(Clone::clone)
    }

    pub fn formatted_source_range(
        &self,
        position: usize,
        end: Option<usize>,
    ) -> Result<SourcePage, String> {
        self.formatted_source_with_folds(position, end, &[])
    }

    pub fn formatted_source_with_folds(
        &self,
        position: usize,
        end: Option<usize>,
        folds: &[(usize, usize)],
    ) -> Result<SourcePage, String> {
        let pages = self
            .layout
            .get()
            .and_then(|result| result.as_ref().ok())
            .ok_or("Preview is still preparing.")?;
        let mut page = self.source_range_inner(position, end);
        let index = (position.min(self.source.len().saturating_sub(1))) / PAGE_BYTES;
        let mut layout = pages[index].layout;
        page.line = pages[index].line;
        page.continues_line = page.start > 0;
        page.previous = pages[..index]
            .iter()
            .rposition(|page| page.visible)
            .map(|i| i * PAGE_BYTES);
        page.next = pages[index + 1..]
            .iter()
            .position(|page| page.visible)
            .map(|i| (index + 1 + i) * PAGE_BYTES);
        let mut starts = Vec::with_capacity(PAGE_BYTES + 2);
        let mut ends = Vec::with_capacity(PAGE_BYTES + 2);
        let mut output = String::with_capacity(page.text.len());
        let mut offset = 0;
        let mut previous_end = None;
        for (byte, ch) in page.text.char_indices() {
            let before = offset;
            let first = ch.encode_utf8(&mut [0; 4]).as_bytes()[0];
            let units = ch.len_utf16();
            if let Some((gap, indent)) = layout.advance(first)? {
                output.push_str(gap);
                output.extend(std::iter::repeat_n(' ', indent));
                offset += gap.len() + indent;
                if previous_end == Some((offset, byte)) {
                    page.source_segments.last_mut().unwrap().1 += units;
                } else {
                    page.source_segments.push((offset, offset + units, byte));
                }
                starts.extend(std::iter::repeat_n(offset, units));
                output.push(ch);
                offset += units;
                previous_end = Some((offset, byte + ch.len_utf8()));
            } else {
                starts.push(offset);
            }
            ends.extend(std::iter::repeat_n(before, units));
        }
        starts.push(offset);
        ends.push(offset);
        page.anchor = starts[page.anchor];
        page.highlight_end = page.highlight_end.map(|end| ends[end].max(page.anchor));
        for (start, end, _) in &mut page.tokens {
            *start = starts[*start];
            *end = ends[*end];
        }
        if page.next.is_none() && !output.is_empty() {
            output.push('\n');
        }
        self.add_source_folds(&mut page, folds, true);
        for container in &mut page.containers {
            container.opening = starts[container.opening];
        }
        for hidden in &mut page.hidden {
            hidden.from = ends[hidden.from];
            hidden.to = if hidden.to == starts.len() - 1 {
                output.encode_utf16().count()
            } else {
                starts[hidden.to]
            };
        }
        page.text = output;
        Ok(page)
    }

    pub fn page(&self, scope: u32, offset: usize) -> Result<Page, &Diagnostic> {
        let index = self.index.as_ref()?;
        let scope = if (scope as usize) < index.entries.len() {
            scope
        } else {
            0
        };
        let entry = index.entries[scope as usize];
        let (first, count) = (entry.children.0 as usize, entry.children.1 as usize);
        let offset = offset.min(count.saturating_sub(1)) / PAGE_ROWS * PAGE_ROWS;
        let rows = index.children[first + offset..first + count.min(offset + PAGE_ROWS)]
            .iter()
            .map(|&id| index.row(id, &self.source))
            .collect();
        Ok(Page {
            scope: index.row(scope, &self.source),
            parent: (entry.parent != u32::MAX).then_some(entry.parent),
            parent_offset: entry.position as usize,
            offset,
            rows,
        })
    }

    pub fn source_page(&self, position: usize) -> SourcePage {
        self.source_range(position, None)
    }

    pub fn breadcrumbs(&self, mut node: u32) -> Vec<Breadcrumb> {
        let Ok(index) = &self.index else {
            return Vec::new();
        };
        let mut items = Vec::new();
        while let Some(entry) = index.entries.get(node as usize) {
            let label = if entry.parent == u32::MAX {
                String::new()
            } else {
                index
                    .label(node, &self.source)
                    .replace('~', "~0")
                    .replace('/', "~1")
            };
            items.push(Breadcrumb {
                id: node,
                label,
                position: entry.position as usize,
                duplicate: entry.duplicate,
            });
            node = entry.parent;
        }
        items.reverse();
        items
    }

    pub fn source_range(&self, position: usize, highlight_end: Option<usize>) -> SourcePage {
        self.source_with_folds(position, highlight_end, &[])
    }

    pub fn source_with_folds(
        &self,
        position: usize,
        end: Option<usize>,
        folds: &[(usize, usize)],
    ) -> SourcePage {
        let mut page = self.source_range_inner(position, end);
        self.add_source_folds(&mut page, folds, false);
        page
    }

    fn source_range_inner(&self, position: usize, highlight_end: Option<usize>) -> SourcePage {
        let len = self.source.len();
        let position = position.min(len.saturating_sub(1));
        let offset = position / PAGE_BYTES * PAGE_BYTES;
        let start = self.source.ceil_char_boundary(offset);
        let end = self
            .source
            .ceil_char_boundary((offset + PAGE_BYTES).min(len));
        let mut page = SourcePage::unindexed(
            &self.source[start..end],
            start,
            position,
            highlight_end,
            offset.checked_sub(PAGE_BYTES),
            (end < len).then_some(end),
            (
                self.lines.get(offset / PAGE_BYTES).copied().unwrap_or(1),
                start > 0 && self.source.as_bytes()[start - 1] != b'\n',
            ),
        );
        if let Ok(index) = &self.index {
            page.tokens = index.source_tokens(&self.source, start, end);
        }
        page
    }

    fn add_source_folds(&self, page: &mut SourcePage, folds: &[(usize, usize)], formatted: bool) {
        let Ok(index) = &self.index else { return };
        let first = index
            .entries
            .partition_point(|entry| (entry.start as usize) < page.start);
        let mut byte = page.start;
        let mut display = 0;
        let mut newline = None;
        for entry in &index.entries[first..] {
            let start = entry.start as usize;
            if start >= page.end {
                break;
            }
            if !matches!(entry.kind, Kind::Object | Kind::Array) || entry.children.1 == 0 {
                continue;
            }
            let close = entry.end as usize - 1;
            if !formatted {
                if newline.is_none_or(|next| next < start) {
                    newline = Some(
                        self.source.as_bytes()[start..page.end]
                            .iter()
                            .position(|&byte| byte == b'\n')
                            .map_or(page.end, |next| start + next),
                    );
                }
                let next = newline.unwrap_or(page.end);
                if next >= close || (next == page.end && !self.has_line_break(next, close)) {
                    continue;
                }
            }
            display += self.source[byte..start].encode_utf16().count();
            byte = start;
            page.containers.push(SourceContainer {
                start,
                close,
                opening: display,
            });
        }
        byte = page.start;
        display = 0;
        for &(open, close) in folds {
            if !self.has_fold_delimiters(open, close) {
                continue;
            }
            if close < page.start || open >= page.end {
                continue;
            }
            let from = (open + 1).max(page.start);
            let to = close.min(page.end);
            if from < byte {
                continue;
            }
            display += self.source[byte..from].encode_utf16().count();
            let begin = display;
            display += self.source[from..to].encode_utf16().count();
            byte = to;
            page.hidden.push(HiddenSource {
                from: begin,
                to: display,
                placeholder: (open >= page.start).then_some(open),
            });
            if page.next.is_some_and(|next| next > open && next < close) {
                page.next = Some(close);
            }
            if page
                .previous
                .is_some_and(|previous| previous > open && previous < close)
            {
                page.previous = Some(open);
            }
        }
    }

    fn has_line_break(&self, start: usize, end: usize) -> bool {
        let start_block = start.div_ceil(PAGE_BYTES).min(end / PAGE_BYTES);
        let end_block = end / PAGE_BYTES;
        if start_block < end_block && self.lines[start_block] != self.lines[end_block] {
            return true;
        }
        self.source.as_bytes()[start..end.min((start_block * PAGE_BYTES).max(start))]
            .contains(&b'\n')
            || self.source.as_bytes()[start.max(end_block * PAGE_BYTES)..end].contains(&b'\n')
    }

    fn has_fold_delimiters(&self, open: usize, close: usize) -> bool {
        let bytes = self.source.as_bytes();
        open < close
            && matches!(
                (bytes.get(open), bytes.get(close)),
                (Some(b'{'), Some(b'}')) | (Some(b'['), Some(b']'))
            )
    }

    pub fn copy_fold(&self, open: usize, close: usize, formatted: bool) -> Result<String, String> {
        if !self.has_fold_delimiters(open, close) {
            return Err("The folded JSON block is unavailable.".into());
        }
        if !formatted {
            return Ok(self.source[open + 1..close].into());
        }
        let pages = self
            .layout
            .get()
            .and_then(|result| result.as_ref().ok())
            .ok_or("Preview is still preparing.")?;
        let block = open / PAGE_BYTES;
        let mut layout = pages[block].layout;
        let start = self.source.ceil_char_boundary(block * PAGE_BYTES);
        let mut output = Vec::new();
        for (index, &byte) in self.source.as_bytes()[start..=close].iter().enumerate() {
            if let Some((gap, indent)) = layout.advance(byte)? {
                let at = start + index;
                if at > open {
                    output.extend_from_slice(gap.as_bytes());
                    output.resize(output.len() + indent, b' ');
                    if at < close {
                        output.push(byte);
                    }
                }
            }
        }
        String::from_utf8(output).map_err(|_| "Could not copy the folded JSON.".into())
    }
}

impl Index {
    fn source_tokens(
        &self,
        source: &str,
        start: usize,
        end: usize,
    ) -> Vec<(usize, usize, &'static str)> {
        // Entries follow source order. The preceding entry can straddle the page boundary.
        let first = self
            .entries
            .partition_point(|entry| entry.entry_start() as usize <= start);
        let mut tokens = Vec::new();
        let mut byte = start;
        let mut offset = 0;
        let mut push = |from: u32, to: u32, class| {
            let from = (from as usize).max(start);
            let to = (to as usize).min(end);
            if from < to {
                let from_offset = offset + source[byte..from].encode_utf16().count();
                offset = from_offset + source[from..to].encode_utf16().count();
                byte = to;
                tokens.push((from_offset, offset, class));
            }
        };
        for entry in &self.entries[first.saturating_sub(1)..] {
            if entry.entry_start() as usize >= end {
                break;
            }
            push(entry.key.0, entry.key.1, "key");
            match entry.kind {
                Kind::String => push(entry.start, entry.end, "string"),
                Kind::Number => push(entry.start, entry.end, "number"),
                Kind::Boolean | Kind::Null => push(entry.start, entry.end, "literal"),
                Kind::Array | Kind::Object => {}
            }
        }
        tokens
    }

    fn build(source: &str, max_nodes: usize) -> Result<Self, Diagnostic> {
        validate_whitespace(source, false)?;
        let scanner_source = source.strip_prefix('\u{feff}').unwrap_or(source);
        let scanner = Scanner::new(
            scanner_source,
            &ScannerOptions {
                allow_single_quoted_strings: false,
                allow_hexadecimal_numbers: false,
                allow_unary_plus_numbers: false,
                allow_bare_decimal_point_numbers: false,
                allow_non_finite_numbers: false,
                allow_extended_string_escapes: false,
            },
        );
        let mut parser = Parser {
            scanner,
            offset: source.len() - scanner_source.len(),
            max_nodes,
            index: Self::default(),
        };
        let token = parser
            .next()?
            .ok_or_else(|| parser.error("This file contains no JSON value."))?;
        parser.value(token, u32::MAX, 0, (0, 0), 0)?;
        if parser.next()?.is_some() {
            return Err(parser.error("Expected the end of the JSON document."));
        }
        let mut index = parser.index;
        let mut first = 0;
        for entry in &mut index.entries {
            entry.children.0 = first;
            first += entry.children.1;
        }
        index.children.resize(first as usize, 0);
        for (id, entry) in index.entries.iter().enumerate().skip(1) {
            let parent = index.entries[entry.parent as usize];
            index.children[(parent.children.0 + entry.position) as usize] = id as u32;
        }
        Ok(index)
    }

    fn label(&self, id: u32, source: &str) -> String {
        let entry = self.entries[id as usize];
        let (key_start, key_end) = (entry.key.0 as usize, entry.key.1 as usize);
        match (entry.parent, key_end) {
            (u32::MAX, _) => "root".into(),
            (_, 0) => entry.position.to_string(),
            (_, _) => {
                let raw = &source[key_start..key_end];
                if raw.len() <= 640
                    && let Some(key) = decode_string(raw)
                {
                    preview(&key)
                } else {
                    preview(raw)
                }
            }
        }
    }

    fn row(&self, id: u32, source: &str) -> Row {
        let entry = self.entries[id as usize];
        let children = entry.children.1;
        let preview = match entry.kind {
            Kind::Object => format!("{{{children}}}"),
            Kind::Array => format!("[{children}]"),
            _ => preview(&source[entry.start as usize..entry.end as usize]),
        };
        Row {
            id,
            label: self.label(id, source),
            kind: match entry.kind {
                Kind::Object => "object",
                Kind::Array => "array",
                Kind::String => "string",
                Kind::Number => "number",
                Kind::Boolean => "boolean",
                Kind::Null => "null",
            },
            preview,
            children,
            start: entry.entry_start() as usize,
            end: entry.end as usize,
            duplicate: entry.duplicate,
            path: None,
            records: None,
        }
    }
}

struct Parser<'a> {
    scanner: Scanner<'a>,
    offset: usize,
    max_nodes: usize,
    index: Index,
}

impl<'a> Parser<'a> {
    fn error(&self, message: &str) -> Diagnostic {
        Diagnostic {
            message: message.into(),
            offset: self.offset + self.scanner.token_start(),
        }
    }

    fn next(&mut self) -> Result<Option<Token<'a>>, Diagnostic> {
        self.scanner.scan().map_err(|error| Diagnostic {
            offset: self.offset + error.range().start,
            message: error.to_string(),
        })
    }

    fn span(&self) -> (u32, u32) {
        (
            (self.offset + self.scanner.token_start()) as u32,
            (self.offset + self.scanner.token_end()) as u32,
        )
    }

    fn value(
        &mut self,
        token: Token<'a>,
        parent: u32,
        position: u32,
        key: (u32, u32),
        depth: usize,
    ) -> Result<u32, Diagnostic> {
        if self.index.entries.len() == self.max_nodes {
            return Err(self.error(INDEX_BUDGET_EXCEEDED));
        }
        if depth > 512 {
            return Err(self.error("Maximum JSON nesting depth exceeded."));
        }
        let kind = match token {
            Token::OpenBrace => Kind::Object,
            Token::OpenBracket => Kind::Array,
            Token::String(_) => Kind::String,
            Token::Number(_) => Kind::Number,
            Token::Boolean(_) => Kind::Boolean,
            Token::Null => Kind::Null,
            _ => return Err(self.error("Expected a JSON value.")),
        };
        let (start, end) = self.span();
        let id = self.index.entries.len() as u32;
        self.index.entries.push(Entry {
            start,
            end,
            key,
            parent,
            position,
            children: (0, 0),
            kind,
            duplicate: false,
            records: false,
        });
        let object = matches!(kind, Kind::Object);
        if !object && !matches!(kind, Kind::Array) {
            return Ok(id);
        }
        let close = if object {
            Token::CloseBrace
        } else {
            Token::CloseBracket
        };
        let mut token = self.next()?;
        let mut count = 0;
        let mut records = !object;
        let mut seen = HashMap::new();
        if token.as_ref() != Some(&close) {
            loop {
                let (name, key) = if object {
                    let Some(Token::String(name)) = token else {
                        return Err(self.error("Expected a quoted JSON object key."));
                    };
                    let key = self.span();
                    if self.next()? != Some(Token::Colon) {
                        return Err(self.error("Expected a colon after the object key."));
                    }
                    token = self.next()?;
                    (Some(name), key)
                } else {
                    (None, (0, 0))
                };
                let value = token.ok_or_else(|| self.error("Expected a JSON value."))?;
                records &= matches!(value, Token::OpenBrace);
                let child = self.value(value, id, count, key, depth + 1)?;
                if let Some(name) = name
                    && let Some(previous) = seen.insert(name, child)
                {
                    self.index.entries[previous as usize].duplicate = true;
                    self.index.entries[child as usize].duplicate = true;
                }
                count += 1;
                let separator = self.next()?;
                if separator.as_ref() == Some(&close) {
                    break;
                }
                if separator != Some(Token::Comma) {
                    return Err(self.error("Expected a comma or the end of the JSON container."));
                }
                token = self.next()?;
            }
        }
        let (_, end) = self.span();
        let entry = &mut self.index.entries[id as usize];
        entry.end = end;
        entry.children.1 = count;
        entry.records = records;
        Ok(id)
    }
}

fn preview(text: &str) -> String {
    match text.char_indices().nth(160) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.into(),
    }
}

fn decode_string(raw: &str) -> Option<std::borrow::Cow<'_, str>> {
    match Scanner::new(raw, &Default::default()).scan().ok()? {
        Some(Token::String(text)) => Some(text),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breadcrumbs_keep_duplicate_ancestors_and_child_positions() {
        let document = PagedJson::new(r#"{"a/b~":[{"x":1},{"x":2}],"a/b~":0}"#.into());
        let root = document.page(0, 0).unwrap();
        let array = document.page(root.rows[0].id, 0).unwrap();
        let object = document.page(array.rows[1].id, 0).unwrap();
        let crumbs = document.breadcrumbs(object.rows[0].id);
        assert_eq!(
            crumbs
                .iter()
                .map(|crumb| crumb.label.as_str())
                .collect::<Vec<_>>(),
            ["", "a~1b~0", "1", "x"]
        );
        assert!(crumbs[1].duplicate);
        assert_eq!(crumbs[2].position, 1);
        assert_eq!(crumbs[2].id, array.rows[1].id);
    }

    #[test]
    fn token_index_keeps_strict_grammar_and_enforces_its_budget() {
        for invalid in [
            "[1,]",
            "[true false]",
            "[01]",
            r#"{"a":1 "b":2}"#,
            r#"{"a":1,}"#,
            "{a:1}",
            "null null",
            "true/*x*/",
            "[NaN]",
            "[+1]",
            "[.1]",
            "[1.]",
            "{",
            "[",
            "",
        ] {
            assert!(
                PagedJson::new(invalid.into()).page(0, 0).is_err(),
                "accepted {invalid}"
            );
        }
        let source = r#"{"a":0,"\u0061":1,"a":2}"#;
        let indexed = PagedJson::new(source.into());
        assert!(
            indexed
                .page(0, 0)
                .unwrap()
                .rows
                .iter()
                .all(|row| row.duplicate)
        );
        let limited = PagedJson::with_node_limit(source.into(), 2);
        assert!(limited.page(0, 0).is_err());
        assert_eq!(limited.source_page(0).text, source);
    }

    #[test]
    fn pages_wide_branches_and_keeps_exact_values_and_duplicates() {
        let source = format!(
            r#"{{"rows":[{}9007199254740993],"a":1,"\u0061":2}}"#,
            "0,".repeat(400)
        );
        let document = PagedJson::new(source);
        let root = document.page(0, 0).unwrap();
        assert!(root.rows[1].duplicate && root.rows[2].duplicate);
        let last = document.page(root.rows[0].id, 400).unwrap();
        assert_eq!(last.parent, Some(0));
        assert_eq!(last.rows.len(), 1);
        assert_eq!(last.rows[0].label, "400");
        assert_eq!(last.rows[0].preview, "9007199254740993");
    }

    #[test]
    fn pages_utf8_at_byte_boundaries_and_keeps_invalid_source() {
        let source = format!("{}🚀rest", " ".repeat(PAGE_BYTES - 1));
        let document = PagedJson::new(source.clone());
        assert!(document.page(0, 0).is_err());
        let first = document.source_page(PAGE_BYTES - 1);
        let second = document.source_page(first.end);
        assert_eq!(first.text + &second.text, source);
        assert_eq!(second.anchor, 0);
    }

    #[test]
    fn clips_source_colors_and_selection_at_page_boundaries() {
        let source = format!(
            r#"{{"name":"{}🚀tail","n":42,"ok":true}}"#,
            "x".repeat(PAGE_BYTES - 10)
        );
        let document = PagedJson::new(source.clone());
        let page = document.page(0, 0).unwrap();
        let name = &page.rows[0];
        assert_eq!(&source[name.start..name.start + 7], r#""name":"#);
        let first = document.source_range(name.start, Some(name.end));
        assert_eq!(first.anchor, 1);
        assert_eq!(first.highlight_end, Some(first.text.encode_utf16().count()));
        assert_eq!(first.tokens, [(1, 7, "key"), (8, PAGE_BYTES + 1, "string")]);

        let next = document.source_page(first.end);
        let text: Vec<_> = next.text.encode_utf16().collect();
        let tokens: Vec<_> = next
            .tokens
            .iter()
            .map(|&(start, end, kind)| (String::from_utf16(&text[start..end]).unwrap(), kind))
            .collect();
        assert_eq!(
            tokens,
            [
                (r#"tail""#.into(), "string"),
                (r#""n""#.into(), "key"),
                ("42".into(), "number"),
                (r#""ok""#.into(), "key"),
                ("true".into(), "literal")
            ]
        );
    }

    #[test]
    fn formatted_pages_match_export_and_keep_original_spans() {
        let original = format!(
            r#"{{"long":"{}\\🚀","space":{}{{"n":1.2300e+2,"ok":true}}}}"#,
            "x".repeat(PAGE_BYTES - 10),
            " ".repeat(2 * PAGE_BYTES)
        );
        let document = PagedJson::new(original.clone());
        document.prepare_format().unwrap();
        let mut rendered = String::new();
        let mut position = Some(0);
        while let Some(start) = position {
            let page = document.formatted_source_range(start, None).unwrap();
            rendered.push_str(&page.text);
            position = page.next;
        }
        let mut expected = Vec::new();
        document.write_formatted(&mut expected).unwrap();
        assert_eq!(rendered.as_bytes(), expected);

        let start = original.find(r#""n""#).unwrap();
        let end = start + r#""n":1.2300e+2"#.len();
        let page = document.formatted_source_range(start, Some(end)).unwrap();
        let text: Vec<_> = page.text.encode_utf16().collect();
        assert_eq!(
            String::from_utf16(&text[page.anchor..page.highlight_end.unwrap()]).unwrap(),
            r#""n": 1.2300e+2"#
        );
    }

    #[test]
    fn source_folds_skip_pages_and_preserve_raw_and_formatted_lines() {
        let interior = format!("\r\n  \"value\": \"🚀{}\"\r\n", "x".repeat(3 * PAGE_BYTES));
        let source = format!("[\r\n{{{interior}}},\r\n{{\"same-line\":true}}\r\n]");
        let open = source.find('{').unwrap();
        let close = source.find('}').unwrap();
        let doc = PagedJson::new(source);
        let fold = [(open, close)];
        let first = doc.source_with_folds(0, None, &fold);
        assert_eq!(first.line, 1);
        assert_eq!(first.containers[1].opening, open);
        assert_eq!(first.hidden[0].placeholder, Some(open));
        assert_eq!(first.hidden[0].from, open + 1);
        assert_eq!(first.next, Some(close));
        let last = doc.source_with_folds(close, None, &fold);
        assert_eq!(last.previous, Some(open));
        assert_eq!(last.line, 3);
        assert!(last.continues_line);
        assert!(last.containers.is_empty());
        let text: Vec<_> = last.text.encode_utf16().collect();
        assert_eq!(text[last.hidden[0].to], b'}' as u16);
        assert_eq!(doc.copy_fold(open, close, false).unwrap(), interior);

        doc.prepare_format().unwrap();
        let first = doc.formatted_source_with_folds(0, None, &fold).unwrap();
        let last = doc
            .formatted_source_with_folds(first.next.unwrap(), None, &fold)
            .unwrap();
        assert_eq!(last.line, 3);
        assert_eq!(last.previous, Some(open));
        assert_eq!(last.containers.len(), 1);
        let text: Vec<_> = last.text.encode_utf16().collect();
        assert_eq!(text[last.hidden[0].to], b'}' as u16);
        let mut formatted = Vec::new();
        doc.write_formatted(&mut formatted).unwrap();
        let formatted = String::from_utf8(formatted).unwrap();
        assert_eq!(
            doc.copy_fold(open, close, true).unwrap(),
            formatted[formatted.find('{').unwrap() + 1..formatted.find('}').unwrap()]
        );
    }

    #[test]
    fn source_folds_hide_and_copy_non_empty_multiline_arrays() {
        let interior = format!(
            "\n  \"{}\",\n  [2],\n  [\n  ]\n",
            "x".repeat(3 * PAGE_BYTES)
        );
        let source = format!("{{\"checkpoints\":[{interior}]}}");
        let open = source.find('[').unwrap();
        let close = source.rfind(']').unwrap();
        let nested = source.find("[2]").unwrap();
        let doc = PagedJson::new(source);
        let folds = [(open, close)];

        let raw = doc.source_with_folds(0, None, &folds);
        assert_eq!(raw.containers[1].start, open);
        assert_eq!(raw.hidden[0].placeholder, Some(open));
        assert_eq!(raw.next, Some(close));
        assert_eq!(doc.copy_fold(open, close, false).unwrap(), interior);
        let raw_end = doc.source_with_folds(close, None, &folds);
        assert!(raw_end.containers.is_empty());
        assert_eq!(raw_end.previous, Some(open));
        assert_eq!(raw_end.text.as_bytes()[raw_end.hidden[0].to], b']');
        let raw_tail = doc.source_with_folds(nested, None, &[]);
        assert!(raw_tail.containers.is_empty());

        doc.prepare_format().unwrap();
        let preview = doc.formatted_source_with_folds(0, None, &folds).unwrap();
        assert_eq!(preview.containers[1].start, open);
        assert_eq!(preview.hidden[0].placeholder, Some(open));
        assert_eq!(preview.next, Some(close));
        let mut formatted = Vec::new();
        doc.write_formatted(&mut formatted).unwrap();
        let formatted = String::from_utf8(formatted).unwrap();
        assert_eq!(
            doc.copy_fold(open, close, true).unwrap(),
            formatted[formatted.find('[').unwrap() + 1..formatted.rfind(']').unwrap()]
        );
        assert!(doc.copy_fold(open, close + 1, false).is_err());
    }
}
