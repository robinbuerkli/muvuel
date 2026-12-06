#![forbid(unsafe_code)]

use jsonc_parser::{ParseOptions, ast::Value, common::Ranged, parse_to_ast};
use serde::Serialize;
use std::collections::HashSet;

mod formatter;
mod paged;
pub use formatter::format_json;
pub use paged::{
    FindOptions, FindResult, MAX_FILE_BYTES, Page, PagedJson, RecordPage, RecordResult, SourcePage,
    TableQuery, find_draft,
};

pub const MAX_BYTES: usize = 1024 * 1024;
const MAX_NODES: usize = 10_000;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    pub parent: Option<usize>,
    pub next: usize,
    pub depth: usize,
    pub label: String,
    pub kind: &'static str,
    pub preview: String,
    pub children: usize,
    pub entry_start: usize,
    pub start: usize,
    pub end: usize,
    pub duplicate: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Diagnostic {
    pub message: String,
    pub offset: usize,
}

pub fn inspect(source: &str) -> Result<Vec<Node>, Diagnostic> {
    if source.len() > MAX_BYTES {
        return Err(Diagnostic {
            message: "This preview supports JSON up to 1 MiB.".into(),
            offset: 0,
        });
    }

    let offsets = validate_whitespace(source, true)?;
    let parsed = strict_ast(source, true)?;
    let mut nodes = Vec::new();
    if let Some(root) = parsed.value.as_ref() {
        append(
            root,
            ("root".into(), None),
            None,
            false,
            source,
            &offsets,
            &mut nodes,
        )?;
    }
    Ok(nodes)
}

fn strict_ast(source: &str, editor: bool) -> Result<jsonc_parser::ParseResult<'_>, Diagnostic> {
    let options = ParseOptions {
        allow_comments: false,
        allow_loose_object_property_names: false,
        allow_trailing_commas: false,
        allow_missing_commas: false,
        allow_single_quoted_strings: false,
        allow_hexadecimal_numbers: false,
        allow_unary_plus_numbers: false,
        allow_bare_decimal_point_numbers: false,
        allow_non_finite_numbers: false,
        allow_extended_string_escapes: false,
    };
    parse_to_ast(source, &Default::default(), &options).map_err(|error| Diagnostic {
        message: error.to_string(),
        offset: if editor {
            offset_to_utf16(source, error.range().start)
        } else {
            error.range().start
        },
    })
}

fn validate_whitespace(source: &str, editor: bool) -> Result<Vec<(usize, usize)>, Diagnostic> {
    let mut quoted = false;
    let mut escaped = false;
    let mut removed = 0;
    let mut offsets = Vec::new();
    let mut delimiters = 0;
    // The JSONC scanner accepts whitespace and raw string controls outside strict JSON.
    for (position, ch) in source.char_indices() {
        if (quoted && ch < ' ')
            || (!quoted && ch.is_whitespace() && !matches!(ch, ' ' | '\t' | '\n' | '\r'))
        {
            return Err(Diagnostic {
                message: "Illegal whitespace or unescaped control character.".into(),
                offset: position - removed,
            });
        }
        if !editor && !quoted && matches!(ch, '[' | '{' | ',' | ':') {
            delimiters += 1;
            // shortcut: bound the temporary AST until the index can be built directly from tokens.
            if delimiters > 2_000_000 {
                return Err(Diagnostic {
                    message: "This file exceeds the read-only structure limit. Source is still available.".into(),
                    offset: position,
                });
            }
        }
        if escaped {
            escaped = false;
        } else if ch == '"' {
            quoted = !quoted;
        } else if quoted && ch == '\\' {
            escaped = true;
        }
        if editor && !ch.is_ascii() {
            removed += ch.len_utf8() - ch.len_utf16();
            offsets.push((position + ch.len_utf8(), removed));
        }
    }
    Ok(offsets)
}

fn append(
    value: &Value<'_>,
    (label, key_start): (String, Option<usize>),
    parent: Option<usize>,
    duplicate: bool,
    source: &str,
    offsets: &[(usize, usize)],
    nodes: &mut Vec<Node>,
) -> Result<(), Diagnostic> {
    let to_utf16 = |position| {
        let count = offsets.partition_point(|&(end, _)| end <= position);
        position - count.checked_sub(1).map_or(0, |i| offsets[i].1)
    };
    let range = value.range();
    let start = to_utf16(range.start);
    if nodes.len() == MAX_NODES {
        return Err(Diagnostic {
            message: "This preview supports up to 10,000 JSON values.".into(),
            offset: start,
        });
    }

    let (kind, children) = match value {
        Value::Object(object) => ("object", object.properties.len()),
        Value::Array(array) => ("array", array.elements.len()),
        Value::StringLit(_) => ("string", 0),
        Value::NumberLit(_) => ("number", 0),
        Value::BooleanLit(_) => ("boolean", 0),
        Value::NullKeyword(_) => ("null", 0),
    };
    let preview = match kind {
        "object" => format!("{{{children}}}"),
        "array" => format!("[{children}]"),
        _ => {
            let token = &source[range.start..range.end];
            if let Some((end, _)) = token.char_indices().nth(160) {
                format!("{}…", &token[..end])
            } else {
                token.into()
            }
        }
    };
    let index = nodes.len();
    nodes.push(Node {
        parent,
        next: index + 1,
        depth: parent.map_or(0, |id| nodes[id].depth + 1),
        label,
        kind,
        preview,
        children,
        entry_start: key_start.map_or(start, to_utf16),
        start,
        end: to_utf16(range.end),
        duplicate,
    });

    match value {
        Value::Object(object) => {
            let mut seen = HashSet::new();
            let mut repeated = HashSet::new();
            for property in &object.properties {
                let key = property.name.as_str();
                if !seen.insert(key) {
                    repeated.insert(key);
                }
            }
            for property in &object.properties {
                let key = property.name.as_str();
                append(
                    &property.value,
                    (key.into(), Some(property.name.range().start)),
                    Some(index),
                    repeated.contains(key),
                    source,
                    offsets,
                    nodes,
                )?;
            }
        }
        Value::Array(array) => {
            for (child, value) in array.elements.iter().enumerate() {
                append(
                    value,
                    (child.to_string(), None),
                    Some(index),
                    false,
                    source,
                    offsets,
                    nodes,
                )?;
            }
        }
        _ => {}
    }
    nodes[index].next = nodes.len();
    Ok(())
}

fn offset_to_utf16(source: &str, mut offset: usize) -> usize {
    offset = offset.min(source.len());
    while !source.is_char_boundary(offset) {
        offset -= 1;
    }
    source[..offset].encode_utf16().count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_precision_order_and_duplicate_keys_with_editor_offsets() {
        let source = r#"{"🚀":[9007199254740993,1.2300e+2],"a":1,"\u0061":2}"#;
        let nodes = inspect(source).unwrap();
        assert_eq!(nodes[1].label, "🚀");
        assert_eq!(nodes[1].next, 4);
        assert_eq!(nodes[2].preview, "9007199254740993");
        assert_eq!(nodes[3].preview, "1.2300e+2");
        assert!(nodes[4].duplicate && nodes[5].duplicate);
        let utf16: Vec<_> = source.encode_utf16().collect();
        assert_eq!(
            String::from_utf16(&utf16[nodes[2].start..nodes[2].end]).unwrap(),
            nodes[2].preview
        );
    }

    #[test]
    fn rejects_extensions_and_reports_a_position() {
        for source in [
            "[1,]",
            "[1 2]",
            "// comment\n42",
            "{'x':1}",
            "+1",
            "1.",
            "01",
            "[\u{a0}1]",
            "\"a\tb\"",
            r#""\xFF""#,
            r#""\uD800""#,
        ] {
            assert!(inspect(source).is_err(), "accepted {source}");
        }
        assert!(inspect("[1,]").unwrap_err().offset > 0);
        assert_eq!(inspect("false").unwrap()[0].preview, "false");
    }

    #[test]
    fn caps_payloads_and_tree_projection() {
        assert!(inspect(&" ".repeat(MAX_BYTES + 1)).is_err());
        let wide = format!("[{}0]", "0,".repeat(MAX_NODES));
        assert!(inspect(&wide).unwrap_err().message.contains("10,000"));
    }
}
