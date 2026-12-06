use super::formatter::Layout;
use super::{Diagnostic, Ranged, Value, strict_ast, validate_whitespace};
use jsonc_parser::{Scanner, tokens::Token};
use serde::Serialize;
use std::{collections::HashSet, mem::size_of, sync::OnceLock};

mod decimal;
mod find;
mod records;
pub use find::{FindOptions, FindResult, find_draft};
pub use records::{RecordPage, RecordResult, TableQuery};

pub const MAX_FILE_BYTES: usize = 100 * 1024 * 1024;
const PAGE_ROWS: usize = 200;
const PAGE_BYTES: usize = 8 * 1024;

pub struct PagedJson {
    source: String,
    index: Result<Index, Diagnostic>,
    layout: OnceLock<Result<Vec<(Layout, bool)>, String>>,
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
struct Row {
    id: u32,
    label: String,
    kind: Kind,
    preview: String,
    children: u32,
    start: u32,
    end: u32,
    duplicate: bool,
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
}

impl PagedJson {
    pub fn new(source: String) -> Self {
        let index = Index::build(&source);
        Self {
            source,
            index,
            layout: OnceLock::new(),
        }
    }

    pub fn retained_bytes(&self) -> usize {
        let index = self.index.as_ref().map_or(0, |index| {
            index.entries.capacity() * size_of::<Entry>()
                + index.children.capacity() * size_of::<u32>()
        });
        let checkpoints = self.source.len().div_ceil(PAGE_BYTES) * size_of::<(Layout, bool)>();
        self.source.capacity() + index + checkpoints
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
                let mut pages = Vec::with_capacity(self.source.len().div_ceil(PAGE_BYTES));
                for offset in (0..self.source.len()).step_by(PAGE_BYTES) {
                    let before = checkpoint;
                    let mut visible = false;
                    let start = self.source.ceil_char_boundary(offset);
                    let end = self
                        .source
                        .ceil_char_boundary((offset + PAGE_BYTES).min(self.source.len()));
                    for byte in self.source.as_bytes()[start..end].iter().copied() {
                        visible |= checkpoint.advance(byte)?.is_some();
                    }
                    pages.push((before, visible));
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
        let pages = self
            .layout
            .get()
            .and_then(|result| result.as_ref().ok())
            .ok_or("Preview is still preparing.")?;
        let mut page = self.source_range(position, end);
        let index = (position.min(self.source.len().saturating_sub(1))) / PAGE_BYTES;
        let mut layout = pages[index].0;
        page.previous = pages[..index]
            .iter()
            .rposition(|(_, visible)| *visible)
            .map(|i| i * PAGE_BYTES);
        page.next = pages[index + 1..]
            .iter()
            .position(|(_, visible)| *visible)
            .map(|i| (index + 1 + i) * PAGE_BYTES);
        let mut starts = Vec::with_capacity(PAGE_BYTES + 2);
        let mut ends = Vec::with_capacity(PAGE_BYTES + 2);
        let mut output = String::with_capacity(page.text.len());
        let mut offset = 0;
        for ch in page.text.chars() {
            let before = offset;
            let first = ch.encode_utf8(&mut [0; 4]).as_bytes()[0];
            let units = ch.len_utf16();
            if let Some((gap, indent)) = layout.advance(first)? {
                output.push_str(gap);
                output.extend(std::iter::repeat_n(' ', indent));
                offset += gap.len() + indent;
                starts.extend(std::iter::repeat_n(offset, units));
                output.push(ch);
                offset += units;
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

    pub fn source_range(&self, position: usize, highlight_end: Option<usize>) -> SourcePage {
        let len = self.source.len();
        let position = position.min(len.saturating_sub(1));
        let offset = position / PAGE_BYTES * PAGE_BYTES;
        let start = self.source.ceil_char_boundary(offset);
        let end = self
            .source
            .ceil_char_boundary((offset + PAGE_BYTES).min(len));
        let position = self.source.floor_char_boundary(position).max(start);
        SourcePage {
            text: self.source[start..end].into(),
            start,
            end,
            previous: offset.checked_sub(PAGE_BYTES),
            next: (end < len).then_some(end),
            anchor: self.source[start..position].encode_utf16().count(),
            highlight_end: highlight_end.map(|last| {
                let last = self.source.ceil_char_boundary(last.clamp(position, end));
                self.source[start..last].encode_utf16().count()
            }),
            tokens: self
                .index
                .as_ref()
                .map(|index| index.source_tokens(&self.source, start, end))
                .unwrap_or_default(),
        }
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

    fn build(source: &str) -> Result<Self, Diagnostic> {
        validate_whitespace(source, false)?;
        let parsed = strict_ast(source, false)?;
        let root = parsed.value.as_ref().ok_or_else(|| Diagnostic {
            message: "This file contains no JSON value.".into(),
            offset: 0,
        })?;
        let mut index = Self::default();
        index.add(root, u32::MAX, 0, (0, 0), false);
        Ok(index)
    }

    fn add(
        &mut self,
        value: &Value<'_>,
        parent: u32,
        position: usize,
        key: (u32, u32),
        duplicate: bool,
    ) -> u32 {
        let range = value.range();
        let (kind, count) = match value {
            Value::Object(object) => (Kind::Object, object.properties.len()),
            Value::Array(array) => (Kind::Array, array.elements.len()),
            Value::StringLit(_) => (Kind::String, 0),
            Value::NumberLit(_) => (Kind::Number, 0),
            Value::BooleanLit(_) => (Kind::Boolean, 0),
            Value::NullKeyword(_) => (Kind::Null, 0),
        };
        let id = self.entries.len() as u32;
        let first = self.children.len();
        self.entries.push(Entry {
            start: range.start as u32,
            end: range.end as u32,
            key,
            parent,
            position: position as u32,
            kind,
            children: (first as u32, count as u32),
            duplicate,
            records: matches!(value, Value::Array(array) if array.elements.iter().all(|item| matches!(item, Value::Object(_)))),
        });
        self.children.resize(first + count, 0);
        match value {
            Value::Object(object) => {
                let mut seen = HashSet::new();
                let repeated: HashSet<_> = object
                    .properties
                    .iter()
                    .map(|property| property.name.as_str())
                    .filter(|key| !seen.insert(*key))
                    .collect();
                for (position, property) in object.properties.iter().enumerate() {
                    let key = property.name.range();
                    self.children[first + position] = self.add(
                        &property.value,
                        id,
                        position,
                        (key.start as u32, key.end as u32),
                        repeated.contains(property.name.as_str()),
                    );
                }
            }
            Value::Array(array) => {
                for (position, value) in array.elements.iter().enumerate() {
                    self.children[first + position] = self.add(value, id, position, (0, 0), false);
                }
            }
            _ => {}
        }
        id
    }

    fn row(&self, id: u32, source: &str) -> Row {
        let entry = self.entries[id as usize];
        let (key_start, key_end) = (entry.key.0 as usize, entry.key.1 as usize);
        let label = match (entry.parent, key_end) {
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
        };
        let children = entry.children.1;
        let preview = match entry.kind {
            Kind::Object => format!("{{{children}}}"),
            Kind::Array => format!("[{children}]"),
            _ => preview(&source[entry.start as usize..entry.end as usize]),
        };
        Row {
            id,
            label,
            kind: entry.kind,
            preview,
            children,
            start: entry.entry_start(),
            end: entry.end,
            duplicate: entry.duplicate,
        }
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
        assert_eq!(
            &source[name.start as usize..name.start as usize + 7],
            r#""name":"#
        );
        let first = document.source_range(name.start as usize, Some(name.end as usize));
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
}
