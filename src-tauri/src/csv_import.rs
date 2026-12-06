use csv::{ReaderBuilder, StringRecord};
use serde::Serializer;
use std::io::Write;

use crate::tabular_import::{Snapshot, unique_headers};

const OUTPUT_LIMIT: &str =
    "The converted CSV exceeds 32 MiB. Split it into smaller files and reopen it.";

pub(crate) fn to_json(source: &str) -> Result<String, String> {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let reader = |delimiter| {
        ReaderBuilder::new()
            .delimiter(delimiter)
            .from_reader(source.as_bytes())
    };
    let delimiter = b",;\t"
        .iter()
        .copied()
        .max_by_key(|&delimiter| {
            let mut sample = reader(delimiter);
            let width = sample.headers().map_or(0, StringRecord::len);
            let consistent = width > 1 && sample.records().take(8).all(|row| row.is_ok());
            (consistent, width, delimiter == b',')
        })
        .expect("at least one delimiter");
    let mut input = reader(delimiter);
    let originals = input.headers().map_err(csv_error)?.clone();
    if originals.is_empty() {
        return Err("CSV needs a header row.".into());
    }
    let headers = unique_headers(originals.iter().enumerate());

    let mut output = Snapshot::new(OUTPUT_LIMIT);
    output.write_all(b"[").map_err(|_| OUTPUT_LIMIT)?;
    let mut row = StringRecord::new();
    let mut has_rows = false;
    while input.read_record(&mut row).map_err(csv_error)? {
        if has_rows {
            output.write_all(b",").map_err(|_| OUTPUT_LIMIT)?;
        }
        has_rows = true;
        output.write_all(b"\n").map_err(|_| OUTPUT_LIMIT)?;
        serde_json::Serializer::new(&mut output)
            .collect_map(headers.iter().zip(row.iter()))
            .map_err(|error| error.to_string())?;
    }
    if has_rows {
        output.write_all(b"\n").map_err(|_| OUTPUT_LIMIT)?;
    }
    output.write_all(b"]").map_err(|_| OUTPUT_LIMIT)?;
    Ok(output.into_string())
}

fn csv_error(error: csv::Error) -> String {
    format!("Could not read CSV. {error}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_column_order_and_text_with_quoted_multiline_values() {
        assert_eq!(
            to_json(
                "\u{feff}Zip;Place;Note\r\n00123;Zürich;\"a,b; \"\"quoted\"\"\r\nnext line\"\r\n"
            )
            .unwrap(),
            "[\n{\"Zip\":\"00123\",\"Place\":\"Zürich\",\"Note\":\"a,b; \\\"quoted\\\"\\r\\nnext line\"}\n]"
        );
        assert_eq!(
            to_json("names\nAlice\n").unwrap(),
            "[\n{\"names\":\"Alice\"}\n]"
        );
    }

    #[test]
    fn retains_duplicate_and_unnamed_columns_and_rejects_ragged_rows() {
        let result: serde_json::Value =
            serde_json::from_str(&to_json("x,x,x (2),\n1,2,3,\n").unwrap()).unwrap();
        assert_eq!(
            result[0],
            serde_json::json!({"x":"1", "x (3)":"2", "x (2)":"3", "Column 4":""})
        );
        assert!(to_json("x,y\n1,2,3\n").is_err());
        assert!(to_json("").is_err());
    }
}
