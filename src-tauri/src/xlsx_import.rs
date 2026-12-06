use crate::tabular_import::{MAX_INPUT_BYTES, MAX_JSON_BYTES, Snapshot, unique_headers};
use calamine::{DataRef, Reader, SheetType, Xlsx};
use std::{
    borrow::Cow,
    collections::BTreeMap,
    error::Error,
    io::{Cursor, Seek, Write},
};

pub(crate) const INPUT_LIMIT: &str =
    "XLSX import supports up to 16 MiB. Split the workbook and reopen it.";
const OUTPUT_LIMIT: &str = "The converted XLSX exceeds 32 MiB. Split the workbook and reopen it.";
const EXPANDED_LIMIT: u64 = 64 * muvuel_core::MAX_BYTES as u64;

pub(crate) fn to_json(bytes: &[u8]) -> Result<(String, Option<String>), String> {
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(INPUT_LIMIT.into());
    }
    convert(Cursor::new(bytes)).map_err(|error| format!("Could not import XLSX. {error}"))
}

fn convert(mut reader: Cursor<&[u8]>) -> Result<(String, Option<String>), Box<dyn Error>> {
    let mut archive = zip::ZipArchive::new(&mut reader)?;
    let mut expanded = 0u64;
    for index in 0..archive.len() {
        expanded = expanded.saturating_add(archive.by_index_raw(index)?.size());
        if expanded > EXPANDED_LIMIT {
            return Err(
                "The expanded XLSX exceeds 64 MiB. Split the workbook and reopen it.".into(),
            );
        }
    }
    drop(archive);
    reader.rewind()?;

    let mut workbook = Xlsx::new(reader)?;
    let worksheets: Vec<_> = workbook
        .sheets_metadata()
        .iter()
        .filter(|sheet| sheet.typ == SheetType::WorkSheet)
        .map(|sheet| sheet.name.clone())
        .collect();
    let mut first_table = None;
    let mut output = Snapshot::new(OUTPUT_LIMIT);
    output.write_all(b"{")?;
    for (index, name) in worksheets.into_iter().enumerate() {
        let mut cells = workbook.worksheet_cells_reader(&name)?;
        let mut header_row = None;
        let mut originals = BTreeMap::new();
        let mut header_bytes = 0;
        // Discover occupied columns without allocating a rectangle for sparse worksheets.
        while let Some(cell) = cells.next_cell()? {
            let value = cell.get_value();
            if matches!(value, DataRef::Empty) {
                continue;
            }
            let (row, column) = cell.get_position();
            let header = if row == *header_row.get_or_insert(row) {
                let text = cell_text(value);
                header_bytes += text.len();
                if header_bytes > MAX_JSON_BYTES {
                    return Err(OUTPUT_LIMIT.into());
                }
                text.into_owned()
            } else {
                String::new()
            };
            originals.entry(column).or_insert(header);
        }
        drop(cells);
        let names = unique_headers(
            originals
                .iter()
                .map(|(&column, name)| (column as usize, name.as_str())),
        );
        let headers: BTreeMap<_, _> = originals.into_keys().zip(names).collect();

        output.write_all(if index == 0 { b"\n" } else { b",\n" })?;
        serde_json::to_writer(&mut output, &name)?;
        output.write_all(b":[")?;

        let mut cells = workbook.worksheet_cells_reader(&name)?;
        let mut previous_row = None;
        while let Some(cell) = cells.next_cell()? {
            let (row, column) = cell.get_position();
            let value = cell.get_value();
            if Some(row) == header_row || matches!(value, DataRef::Empty) {
                continue;
            }
            if previous_row == Some(row) {
                output.write_all(b",")?;
            } else {
                output.write_all(if previous_row.is_some() {
                    b"},\n{"
                } else {
                    b"\n{"
                })?;
                previous_row = Some(row);
            }
            serde_json::to_writer(&mut output, &headers[&column])?;
            output.write_all(b":")?;
            match value {
                DataRef::Int(value) => serde_json::to_writer(&mut output, value)?,
                DataRef::Float(value) => serde_json::to_writer(&mut output, value)?,
                DataRef::Bool(value) => serde_json::to_writer(&mut output, value)?,
                _ => serde_json::to_writer(&mut output, &cell_text(value))?,
            }
        }
        if previous_row.is_some() {
            output.write_all(b"}\n")?;
            first_table.get_or_insert(name);
        }
        output.write_all(b"]")?;
    }
    output.write_all(b"\n}")?;
    Ok((output.into_string(), first_table))
}

fn cell_text<'a>(value: &'a DataRef<'_>) -> Cow<'a, str> {
    match value {
        DataRef::String(value) | DataRef::DateTimeIso(value) | DataRef::DurationIso(value) => {
            Cow::Borrowed(value)
        }
        DataRef::SharedString(value) => Cow::Borrowed(value),
        DataRef::Int(value) => value.to_string().into(),
        DataRef::Float(value) => value.to_string().into(),
        DataRef::Bool(value) => value.to_string().into(),
        DataRef::DateTime(value) if value.is_duration() => value
            .as_duration()
            .map_or_else(|| value.to_string(), |value| value.to_string())
            .into(),
        DataRef::DateTime(value) => value
            .as_datetime()
            .map_or_else(|| value.to_string(), |value| format!("{value:?}"))
            .into(),
        DataRef::Error(value) => value.to_string().into(),
        DataRef::Empty => Cow::Borrowed(""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_sparse_worksheets_with_typed_values_and_selects_the_first_table() {
        let (source, first_table) =
            to_json(include_bytes!("../../ui/tests/fixtures/places.xlsx")).unwrap();
        assert_eq!(first_table.as_deref(), Some("Places"));
        let workbook: serde_json::Value = serde_json::from_str(&source).unwrap();
        assert_eq!(
            workbook,
            serde_json::json!({
                "Blank": [],
                "Places": [
                    {"Place": "00123", "Place (2)": "Zürich", "Column 3": true, "Count": 5.0},
                    {"Place (2)": "Bern"}
                ],
                "Totals": [{"Total": 12.5, "When": "2025-01-01T12:00:00"}]
            })
        );
        assert!(source.find("\"Blank\"").unwrap() < source.find("\"Places\"").unwrap());
        assert!(to_json(b"not a workbook").is_err());
    }
}
