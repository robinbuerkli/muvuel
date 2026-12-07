use super::{Index, Kind, PagedJson, decode_string, preview};
use crate::{MAX_BYTES, Value, strict_ast, validate_whitespace};
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, cmp::Ordering, io::Write, sync::Arc};

use super::decimal::Decimal;

const PAGE_SIZE: usize = 50;
const ROW_LIMIT: usize = 300_000;
const KEY_BYTES: usize = 16 * MAX_BYTES;
type Field = Vec<String>;

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TableQuery {
    scope: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    path: Option<Vec<String>>,
    #[serde(default)]
    filters: Vec<Condition>,
    #[serde(default)]
    any: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sort: Option<Sort>,
    #[serde(default)]
    columns: Vec<Field>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Condition {
    field: Field,
    op: Operator,
    #[serde(default)]
    operand: String,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
enum Operator {
    Contains,
    Equals,
    Greater,
    GreaterEqual,
    Less,
    LessEqual,
    Exists,
    Missing,
    Null,
}

#[derive(Clone, Deserialize, Serialize)]
struct Sort {
    field: Field,
    descending: bool,
    #[serde(default)]
    numeric: bool,
}

#[derive(Serialize)]
pub struct RecordPage {
    columns: Vec<Field>,
    fields: Vec<Field>,
    rows: Vec<RecordRow>,
    total: usize,
    offset: usize,
    ambiguous: usize,
    partial: bool,
}

#[derive(Serialize)]
struct RecordRow {
    index: u32,
    span: [usize; 2],
    cells: Vec<CellPreview>,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RecordLocation {
    Outside,
    Filtered,
    Partial,
    Row(usize),
}

#[derive(Serialize)]
struct CellPreview {
    kind: &'static str,
    text: String,
    span: Option<[usize; 2]>,
}

#[derive(Clone, Copy)]
enum Cell {
    Present(u32),
    Ambiguous,
    Missing,
}

enum Scalar<'a> {
    Null,
    Boolean(bool),
    Number(Decimal),
    String(Cow<'a, str>),
}

impl Scalar<'_> {
    fn order(&self) -> u8 {
        match self {
            Self::Null => 0,
            Self::Boolean(_) => 1,
            Self::Number(_) => 2,
            Self::String(_) => 3,
        }
    }

    fn cmp(&self, other: &Self) -> Ordering {
        self.order()
            .cmp(&other.order())
            .then_with(|| match (self, other) {
                (Self::Boolean(a), Self::Boolean(b)) => a.cmp(b),
                (Self::Number(a), Self::Number(b)) => a.cmp(b),
                (Self::String(a), Self::String(b)) => a.cmp(b),
                _ => Ordering::Equal,
            })
    }
}

enum SortKey<'a> {
    Value(Scalar<'a>),
    Other(u8),
}

impl SortKey<'_> {
    fn cmp(&self, other: &Self, descending: bool) -> Ordering {
        match (self, other) {
            (Self::Value(a), Self::Value(b)) => {
                let order = a.cmp(b);
                if descending { order.reverse() } else { order }
            }
            (Self::Other(a), Self::Other(b)) => a.cmp(b),
            (Self::Other(_), Self::Value(_)) => Ordering::Greater,
            (Self::Value(_), Self::Other(_)) => Ordering::Less,
        }
    }
}

pub struct RecordResult {
    document: Arc<PagedJson>,
    scope: u32,
    rows: Vec<u32>,
    columns: Vec<Field>,
    fields: Vec<Field>,
    ambiguous: usize,
    partial: bool,
    offsets: Vec<(usize, usize)>,
}

impl Index {
    fn child_ids(&self, entry: u32) -> &[u32] {
        let (start, count) = self.entries[entry as usize].children;
        &self.children[start as usize..(start + count) as usize]
    }

    fn cell(&self, source: &str, mut row: u32, path: &[String]) -> Cell {
        for segment in path {
            if !matches!(self.entries[row as usize].kind, Kind::Object) {
                return Cell::Missing;
            }
            let matched = self.child_ids(row).iter().copied().find(|&id| {
                let (start, end) = self.entries[id as usize].key;
                let raw = &source[start as usize..end as usize];
                raw.len() <= segment.len() * 6 + 2
                    && decode_string(raw).is_some_and(|key| key == segment.as_str())
            });
            let Some(id) = matched else {
                return Cell::Missing;
            };
            if self.entries[id as usize].duplicate {
                return Cell::Ambiguous;
            }
            row = id;
        }
        Cell::Present(row)
    }

    fn at_path(&self, source: &str, path: &[String]) -> Option<u32> {
        let mut id = 0;
        for segment in path {
            id = match self.entries[id as usize].kind {
                Kind::Array => *self.child_ids(id).get(segment.parse::<usize>().ok()?)?,
                Kind::Object => match self.cell(source, id, std::slice::from_ref(segment)) {
                    Cell::Present(child) => child,
                    _ => return None,
                },
                _ => return None,
            };
        }
        Some(id)
    }

    fn discover(&self, source: &str, rows: &[u32]) -> Vec<Field> {
        let mut fields = Vec::new();
        for depth in [1, 2] {
            for &row in rows.iter().take(PAGE_SIZE) {
                for &child in self.child_ids(row).iter().take(64) {
                    let (start, end) = self.entries[child as usize].key;
                    if end - start > 512 {
                        continue;
                    }
                    let Some(key) = decode_string(&source[start as usize..end as usize]) else {
                        continue;
                    };
                    if depth == 1 {
                        add_field(&mut fields, vec![key.into_owned()]);
                    } else if matches!(self.entries[child as usize].kind, Kind::Object) {
                        for &nested in self.child_ids(child).iter().take(24) {
                            let (start, end) = self.entries[nested as usize].key;
                            if end - start <= 512
                                && let Some(name) =
                                    decode_string(&source[start as usize..end as usize])
                            {
                                add_field(&mut fields, vec![key.to_string(), name.into_owned()]);
                            }
                        }
                    }
                    if fields.len() == if depth == 1 { 16 } else { 32 } {
                        break;
                    }
                }
                if fields.len() == if depth == 1 { 16 } else { 32 } {
                    break;
                }
            }
        }
        fields
    }
}

fn add_field(fields: &mut Vec<Field>, field: Field) {
    if fields.len() < 32 && !fields.contains(&field) {
        fields.push(field);
    }
}

fn scalar(kind: Kind, raw: &str) -> Option<Scalar<'_>> {
    match kind {
        Kind::Null => Some(Scalar::Null),
        Kind::Boolean => Some(Scalar::Boolean(raw == "true")),
        Kind::Number => Some(Scalar::Number(Decimal::new(raw))),
        Kind::String => decode_string(raw).map(Scalar::String),
        Kind::Object | Kind::Array => None,
    }
}

impl Condition {
    fn compile(&self) -> Result<Option<Scalar<'_>>, String> {
        if matches!(
            self.op,
            Operator::Contains | Operator::Exists | Operator::Missing | Operator::Null
        ) {
            return Ok(None);
        }
        let raw = self.operand.trim_matches([' ', '\t', '\n', '\r']);
        let invalid = "Enter a JSON scalar such as 503, \"pending\", true, or null.";
        validate_whitespace(raw, true).map_err(|_| invalid)?;
        let parsed = strict_ast(raw, true).map_err(|_| invalid)?;
        let kind = match parsed.value {
            Some(Value::StringLit(_)) => Kind::String,
            Some(Value::NumberLit(_)) => Kind::Number,
            Some(Value::BooleanLit(_)) => Kind::Boolean,
            Some(Value::NullKeyword(_)) => Kind::Null,
            _ => return Err(invalid.into()),
        };
        if !matches!(self.op, Operator::Equals) && !matches!(kind, Kind::Number) {
            return Err("Numeric comparisons need a JSON number.".into());
        }
        Ok(scalar(kind, raw))
    }

    fn matches(
        &self,
        cell: Cell,
        index: &Index,
        source: &str,
        target: &Option<Scalar<'_>>,
    ) -> Result<bool, String> {
        let id = match cell {
            Cell::Present(id) => id,
            Cell::Missing => return Ok(matches!(self.op, Operator::Missing)),
            Cell::Ambiguous => return Ok(false),
        };
        let entry = index.entries[id as usize];
        let raw = &source[entry.start as usize..entry.end as usize];
        Ok(match self.op {
            Operator::Exists => true,
            Operator::Missing => false,
            Operator::Null => matches!(entry.kind, Kind::Null),
            Operator::Contains if !matches!(entry.kind, Kind::String) => false,
            Operator::Contains => {
                if raw.len() > MAX_BYTES && memchr::memchr(b'\\', raw.as_bytes()).is_some() {
                    return Err("An escaped field exceeds the 1 MiB filter limit.".into());
                }
                decode_string(raw).is_some_and(|text| text.contains(&self.operand))
            }
            _ => {
                if raw.len() > MAX_BYTES && matches!(entry.kind, Kind::Number | Kind::String) {
                    return Err("A scalar field exceeds the 1 MiB comparison limit.".into());
                }
                let (Some(value), Some(target)) = (scalar(entry.kind, raw), target) else {
                    return Ok(false);
                };
                if value.order() != target.order() {
                    return Ok(false);
                }
                let order = value.cmp(target);
                match self.op {
                    Operator::Equals => order.is_eq(),
                    Operator::Greater => order.is_gt(),
                    Operator::GreaterEqual => !order.is_lt(),
                    Operator::Less => order.is_lt(),
                    Operator::LessEqual => !order.is_gt(),
                    _ => unreachable!(),
                }
            }
        })
    }
}

fn validate_field(field: &Field) -> bool {
    !field.is_empty() && field.len() <= 12 && field.iter().map(String::len).sum::<usize>() <= 512
}

impl PagedJson {
    pub fn records_scope_at(&self, path: &[String]) -> Option<u32> {
        let index = self.index.as_ref().ok()?;
        let scope = index.at_path(&self.source, path)?;
        index.entries[scope as usize].records.then_some(scope)
    }
}

impl RecordResult {
    pub fn build(
        document: Arc<PagedJson>,
        query: &TableQuery,
        editor: bool,
        cancelled: impl Fn() -> bool,
    ) -> Result<Self, String> {
        let source = &document.source;
        let index = document
            .index
            .as_ref()
            .map_err(|error| error.message.clone())?;
        let scope = if let Some(path) = &query.path {
            if path.len() > 128 || path.iter().map(String::len).sum::<usize>() > MAX_BYTES {
                return Err("The selected array path is too long.".into());
            }
            index
                .at_path(source, path)
                .ok_or("The selected array is no longer at its original path.")?
        } else {
            query.scope
        };
        if !index
            .entries
            .get(scope as usize)
            .is_some_and(|entry| entry.records)
        {
            return Err("Choose an array of objects in Structure.".into());
        }
        if query.filters.len() > 16
            || query.columns.len() > 8
            || query.filters.iter().any(|condition| {
                !validate_field(&condition.field) || condition.operand.len() > 4096
            })
            || query.columns.iter().any(|field| !validate_field(field))
            || query
                .sort
                .as_ref()
                .is_some_and(|sort| !validate_field(&sort.field))
        {
            return Err("Use up to 16 conditions and 8 columns with valid field paths.".into());
        }
        let operands = query
            .filters
            .iter()
            .map(Condition::compile)
            .collect::<Result<Vec<_>, _>>()?;
        let records = index.child_ids(scope);
        let fields = index.discover(source, records);
        let mut partial = false;
        let columns = if query.columns.is_empty() {
            fields
                .iter()
                .filter(|field| field.len() == 1)
                .take(6)
                .cloned()
                .collect()
        } else {
            query.columns.clone()
        };
        let mut rows = Vec::with_capacity(records.len().min(ROW_LIMIT));
        let mut keys = Vec::new();
        let mut key_bytes = 0;
        let mut ambiguous = 0;
        for &row in records {
            ensure_current(&cancelled)?;
            let mut skip = false;
            let mut accepted = query.filters.is_empty() || !query.any;
            for (condition, target) in query.filters.iter().zip(&operands) {
                let cell = index.cell(source, row, &condition.field);
                skip |= matches!(cell, Cell::Ambiguous);
                let yes = condition.matches(cell, index, source, target)?;
                if query.any {
                    accepted |= yes;
                } else {
                    accepted &= yes;
                }
            }
            if accepted {
                if rows.len() + keys.len() == ROW_LIMIT {
                    partial = true;
                    break;
                }
                if let Some(sort) = &query.sort {
                    let key = match index.cell(source, row, &sort.field) {
                        Cell::Missing => SortKey::Other(2),
                        Cell::Ambiguous => {
                            skip = true;
                            SortKey::Other(1)
                        }
                        Cell::Present(id) => {
                            let entry = index.entries[id as usize];
                            let raw = &source[entry.start as usize..entry.end as usize];
                            if matches!(entry.kind, Kind::String | Kind::Number) {
                                key_bytes += raw.len();
                                if key_bytes > KEY_BYTES || raw.len() > MAX_BYTES {
                                    return Err("The sort exceeds the 16 MiB key budget or contains a key larger than 1 MiB.".into());
                                }
                            }
                            scalar(entry.kind, raw).map_or(SortKey::Other(0), SortKey::Value)
                        }
                    };
                    keys.push((row, key));
                } else {
                    rows.push(row);
                }
            }
            ambiguous += usize::from(skip);
        }
        if let Some(sort) = &query.sort {
            ensure_current(&cancelled)?;
            keys.sort_unstable_by(|(a, left), (b, right)| {
                left.cmp(right, sort.descending).then_with(|| a.cmp(b))
            });
            ensure_current(&cancelled)?;
            rows.extend(keys.into_iter().map(|(row, _)| row));
        }
        let offsets = if editor {
            validate_whitespace(source, true).expect("table source was validated")
        } else {
            Vec::new()
        };
        Ok(Self {
            document,
            scope,
            rows,
            columns,
            fields,
            ambiguous,
            partial,
            offsets,
        })
    }

    fn source_offset(&self, byte: u32) -> usize {
        let byte = byte as usize;
        let index = self.offsets.partition_point(|&(end, _)| end <= byte);
        byte - index.checked_sub(1).map_or(0, |i| self.offsets[i].1)
    }

    pub fn locate(&self, position: usize) -> RecordLocation {
        let index = self
            .document
            .index
            .as_ref()
            .expect("record result has an index");
        let children = index.child_ids(self.scope);
        let before = children.partition_point(|&id| {
            self.source_offset(index.entries[id as usize].start) <= position
        });
        let Some(&row) = before.checked_sub(1).and_then(|i| children.get(i)) else {
            return RecordLocation::Outside;
        };
        if position >= self.source_offset(index.entries[row as usize].end) {
            return RecordLocation::Outside;
        }
        match self.rows.iter().position(|&id| id == row) {
            Some(offset) => RecordLocation::Row(offset),
            None if self.partial => RecordLocation::Partial,
            None => RecordLocation::Filtered,
        }
    }

    pub fn page(&self, offset: usize) -> RecordPage {
        let source = &self.document.source;
        let index = self
            .document
            .index
            .as_ref()
            .expect("record result has an index");
        let offset = offset.min(self.rows.len().saturating_sub(1)) / PAGE_SIZE * PAGE_SIZE;
        let span = |id: u32| {
            let entry = index.entries[id as usize];
            [entry.start, entry.end].map(|byte| self.source_offset(byte))
        };
        let rows = self.rows[offset..self.rows.len().min(offset + PAGE_SIZE)]
            .iter()
            .map(|&row| {
                let cells = self
                    .columns
                    .iter()
                    .map(|field| match index.cell(source, row, field) {
                        Cell::Missing => CellPreview {
                            kind: "missing",
                            text: "Missing".into(),
                            span: None,
                        },
                        Cell::Ambiguous => CellPreview {
                            kind: "ambiguous",
                            text: "Ambiguous".into(),
                            span: None,
                        },
                        Cell::Present(id) => {
                            let entry = index.entries[id as usize];
                            let (kind, text) = match entry.kind {
                                Kind::Object => ("object", format!("{{{}}}", entry.children.1)),
                                Kind::Array => ("array", format!("[{}]", entry.children.1)),
                                kind => (
                                    match kind {
                                        Kind::Null => "null",
                                        Kind::Boolean => "boolean",
                                        Kind::Number => "number",
                                        _ => "string",
                                    },
                                    preview(&source[entry.start as usize..entry.end as usize]),
                                ),
                            };
                            CellPreview {
                                kind,
                                text,
                                span: Some(span(id)),
                            }
                        }
                    })
                    .collect();
                RecordRow {
                    index: index.entries[row as usize].position,
                    span: span(row),
                    cells,
                }
            })
            .collect();
        RecordPage {
            columns: self.columns.clone(),
            fields: self.fields.clone(),
            rows,
            total: self.rows.len(),
            offset,
            ambiguous: self.ambiguous,
            partial: self.partial,
        }
    }

    pub fn visit_table(
        &self,
        mut visit: impl FnMut(&[Cow<'_, str>]) -> Result<(), String>,
        cancelled: impl Fn() -> bool,
    ) -> Result<(), String> {
        visit(&table_header(&self.columns, self.partial)?)?;
        let source = &self.document.source;
        let index = self.document.index.as_ref().expect("valid records index");
        let mut cells = Vec::with_capacity(self.columns.len() + 1);
        for &row in &self.rows {
            ensure_current(&cancelled)?;
            cells.clear();
            cells.push(index.entries[row as usize].position.to_string().into());
            cells.extend(
                self.columns
                    .iter()
                    .map(|field| match index.cell(source, row, field) {
                        Cell::Missing => Cow::Borrowed(""),
                        Cell::Ambiguous => Cow::Borrowed("Ambiguous"),
                        Cell::Present(id) => {
                            let entry = index.entries[id as usize];
                            let raw = &source[entry.start as usize..entry.end as usize];
                            if matches!(entry.kind, Kind::String) {
                                decode_string(raw).expect("valid JSON string")
                            } else {
                                Cow::Borrowed(raw)
                            }
                        }
                    }),
            );
            visit(&cells)?;
        }
        Ok(())
    }

    pub fn write_json(
        &self,
        mut output: impl Write,
        budget: usize,
        cancelled: impl Fn() -> bool,
    ) -> Result<(), String> {
        if self.partial {
            return Err("Copy and export require a complete records result.".into());
        }
        let index = self
            .document
            .index
            .as_ref()
            .expect("record result has an index");
        let mut remaining = budget;
        let mut write = |bytes: &[u8]| -> Result<(), String> {
            remaining = remaining
                .checked_sub(bytes.len())
                .ok_or("Use Export for results larger than 1 MiB.")?;
            for chunk in bytes.chunks(64 * 1024) {
                ensure_current(&cancelled)?;
                output
                    .write_all(chunk)
                    .map_err(|_| "Could not write matching records.")?;
            }
            Ok(())
        };
        write(b"[")?;
        for (number, &row) in self.rows.iter().enumerate() {
            if number > 0 {
                write(b",")?;
            }
            let entry = index.entries[row as usize];
            write(&self.document.source.as_bytes()[entry.start as usize..entry.end as usize])?;
        }
        write(b"]\n")
    }
}

fn table_header(columns: &[Field], partial: bool) -> Result<Vec<Cow<'static, str>>, String> {
    if partial {
        return Err("Copy and export require a complete records result.".into());
    }
    let mut header = vec![Cow::Borrowed("Index")];
    header.extend(columns.iter().map(|field| {
        let mut path = String::new();
        for part in field {
            path.push('/');
            path.push_str(&part.replace('~', "~0").replace('/', "~1"));
        }
        Cow::Owned(path)
    }));
    Ok(header)
}

fn ensure_current(cancelled: &impl Fn() -> bool) -> Result<(), String> {
    if cancelled() {
        Err("Analysis cancelled.".into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(source: &str, query: TableQuery) -> Result<RecordResult, String> {
        RecordResult::build(
            Arc::new(PagedJson::new(source.into())),
            &query,
            true,
            || false,
        )
    }

    #[test]
    fn finds_records_beyond_the_result_budget() {
        let source = format!(r#"[{}{{"status":503}}]"#, "{},".repeat(ROW_LIMIT));
        let result = query(
            &source,
            TableQuery {
                filters: vec![Condition {
                    field: vec!["status".into()],
                    op: Operator::Equals,
                    operand: "503".into(),
                }],
                ..Default::default()
            },
        )
        .unwrap();
        let page = result.page(0);
        assert_eq!(page.total, 1);
        assert!(!page.partial);
    }

    #[test]
    fn filters_exact_types_and_distinguishes_null_missing_and_duplicates() {
        let source = r#"{"records":[{"a":9007199254740993},{"a":9007199254740992},{"a":"9007199254740993"},{"a":null},{},{"a":9007199254740993,"\u0061":1}]}"#;
        for (op, operand, expected) in [
            (Operator::Equals, "9007199254740993", 0),
            (Operator::Null, "", 3),
            (Operator::Missing, "", 4),
        ] {
            let table = query(
                source,
                TableQuery {
                    path: Some(vec!["records".into()]),
                    filters: vec![Condition {
                        field: vec!["a".into()],
                        op,
                        operand: operand.into(),
                    }],
                    ..Default::default()
                },
            )
            .unwrap()
            .page(0);
            assert_eq!(table.total, 1);
            assert_eq!(table.ambiguous, 1);
            assert_eq!(table.rows[0].index, expected);
        }
    }

    #[test]
    fn sorts_stably_and_exports_every_page_with_exact_tokens() {
        let source = format!(
            r#"[{{"a":2e0}},{{"a":10}},{{"a":"2"}},{{}},{{"a":2.0}},{{"a":null}},{}{{"a":true}}]"#,
            r#"{"a":2},"#.repeat(52)
        );
        for (descending, first) in [(false, vec![5, 58, 0, 4]), (true, vec![2, 1, 0, 4])] {
            let result = query(
                &source,
                TableQuery {
                    sort: Some(Sort {
                        field: vec!["a".into()],
                        descending,
                        numeric: false,
                    }),
                    ..Default::default()
                },
            )
            .unwrap();
            let page = result.page(0);
            assert_eq!(page.total, 59);
            assert_eq!(
                page.rows
                    .iter()
                    .take(4)
                    .map(|row| row.index)
                    .collect::<Vec<_>>(),
                first
            );
            let last = result.page(50);
            assert_eq!(last.rows.last().unwrap().index, 3);
            let mut output = Vec::new();
            result.write_json(&mut output, MAX_BYTES, || false).unwrap();
            let json = String::from_utf8(output).unwrap();
            assert_eq!(json.matches('{').count(), 59);
            assert!(json.contains(r#"{"a":2e0},{"a":2.0}"#));
            assert!(json.ends_with(",{}]\n"));
            assert!(result.write_json(Vec::new(), 8, || false).is_err());
            assert!(result.write_json(Vec::new(), MAX_BYTES, || true).is_err());
        }
    }

    #[test]
    fn locates_a_source_selection_in_the_current_sorted_and_filtered_result() {
        let source = r#"[{"a":10,"🚀":true},{"a":2},{"a":5}]"#;
        let query = TableQuery {
            sort: Some(Sort {
                field: vec!["a".into()],
                descending: true,
                numeric: false,
            }),
            filters: vec![Condition {
                field: vec!["a".into()],
                op: Operator::Greater,
                operand: "2".into(),
            }],
            ..Default::default()
        };
        let result = RecordResult::build(
            Arc::new(PagedJson::new(source.into())),
            &query,
            true,
            || false,
        )
        .unwrap();
        let at = |text| source[..source.find(text).unwrap()].encode_utf16().count();
        assert_eq!(result.locate(at("🚀")), RecordLocation::Row(0));
        assert_eq!(result.locate(at("2")), RecordLocation::Filtered);
        assert_eq!(result.locate(at("5")), RecordLocation::Row(1));
        assert_eq!(result.locate(0), RecordLocation::Outside);
    }

    #[test]
    fn keeps_nested_paths_distinct_and_revalidates_arrays() {
        let source = r#"[{"🚀":0,"properties.mag":5,"properties":{"mag":9}}]"#;
        let result = query(
            source,
            TableQuery {
                columns: vec![
                    vec!["properties.mag".into()],
                    vec!["properties".into(), "mag".into()],
                ],
                ..Default::default()
            },
        )
        .unwrap();
        let page = result.page(0);
        let cells = &page.rows[0].cells;
        assert_eq!((&cells[0].text[..], &cells[1].text[..]), ("5", "9"));
        let source = source.encode_utf16().collect::<Vec<_>>();
        let [start, end] = cells[1].span.unwrap();
        assert_eq!(&source[start..end], [u16::from(b'9')]);
        assert!(query("[{},0]", TableQuery::default()).is_err());
        assert!(query("{}", TableQuery::default()).is_err());
        assert_eq!(query("[]", TableQuery::default()).unwrap().page(0).total, 0);
        let mut partial = query("[{}]", TableQuery::default()).unwrap();
        partial.partial = true;
        assert!(partial.page(0).partial);
        assert!(partial.write_json(Vec::new(), MAX_BYTES, || false).is_err());
    }
}

mod xml_records;
pub use xml_records::XmlRecordResult;
