use super::TableResult;
use std::io::{self, Seek, Write};
use zip::{ZipWriter, write::SimpleFileOptions};

pub(super) fn write_csv(
    table: &TableResult,
    output: impl Write,
    cancelled: impl Fn() -> bool,
) -> Result<(), String> {
    let mut csv = csv::WriterBuilder::new()
        .terminator(csv::Terminator::CRLF)
        .from_writer(output);
    table.visit_table(
        |row| {
            csv.write_record(row.iter().map(|cell| cell.as_bytes()))
                .map_err(|error| format!("Could not write CSV. {error}"))
        },
        cancelled,
    )?;
    csv.flush()
        .map_err(|error| format!("Could not write CSV. {error}"))
}

const PARTS: &[(&str, &str)] = &[
    (
        "[Content_Types].xml",
        r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
<Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
</Types>"#,
    ),
    (
        "_rels/.rels",
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#,
    ),
    (
        "xl/workbook.xml",
        r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
<sheets><sheet name="Records" sheetId="1" r:id="rId1"/></sheets>
</workbook>"#,
    ),
    (
        "xl/_rels/workbook.xml.rels",
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
</Relationships>"#,
    ),
];

pub(super) fn write_xlsx(
    table: &TableResult,
    output: impl Write + Seek,
    cancelled: impl Fn() -> bool,
) -> Result<(), String> {
    fn write_error(error: impl std::fmt::Display) -> String {
        format!("Could not write XLSX. {error}")
    }
    let mut zip = ZipWriter::new(output);
    let options = SimpleFileOptions::default();
    for &(name, xml) in PARTS {
        zip.start_file(name, options).map_err(write_error)?;
        zip.write_all(xml.as_bytes()).map_err(write_error)?;
    }
    zip.start_file("xl/worksheets/sheet1.xml", options)
        .map_err(write_error)?;
    zip.write_all(br#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#)
        .map_err(write_error)?;
    let mut row_number = 0;
    table.visit_table(
        |row| {
            row_number += 1;
            write!(zip, "<row r=\"{row_number}\">").map_err(write_error)?;
            for (column, text) in row.iter().enumerate() {
                // Records has at most eight data columns plus the index.
                let letter = char::from(b'A' + column as u8);
                if text.encode_utf16().nth(32_767).is_some() {
                    return Err(format!("Cell {letter}{row_number} exceeds Excel’s 32,767-character limit. Export as CSV to keep the full value."));
                }
                write!(zip, r#"<c r="{letter}{row_number}" t="inlineStr"><is><t xml:space="preserve">"#)
                    .map_err(write_error)?;
                write_cell_text(&mut zip, text).map_err(write_error)?;
                zip.write_all(b"</t></is></c>").map_err(write_error)?;
            }
            zip.write_all(b"</row>").map_err(write_error)
        },
        cancelled,
    )?;
    zip.write_all(b"</sheetData></worksheet>")
        .map_err(write_error)?;
    zip.finish().map_err(write_error)?;
    Ok(())
}

fn write_cell_text(mut output: impl Write, text: &str) -> io::Result<()> {
    let mut start = 0;
    for (index, ch) in text.char_indices() {
        let replacement = match ch {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '_' if text
                .as_bytes()
                .get(index + 1..index + 7)
                .is_some_and(|tail| {
                    tail[0] == b'x'
                        && tail[1..5].iter().all(u8::is_ascii_hexdigit)
                        && tail[5] == b'_'
                }) =>
            {
                "_x005F_"
            }
            '\r'
            | '\0'..='\u{8}'
            | '\u{b}'..='\u{c}'
            | '\u{e}'..='\u{1f}'
            | '\u{fffe}'
            | '\u{ffff}' => {
                output.write_all(&text.as_bytes()[start..index])?;
                write!(output, "_x{:04X}_", u32::from(ch))?;
                start = index + ch.len_utf8();
                continue;
            }
            _ => continue,
        };
        output.write_all(&text.as_bytes()[start..index])?;
        output.write_all(replacement.as_bytes())?;
        start = index + ch.len_utf8();
    }
    output.write_all(&text.as_bytes()[start..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use calamine::{Data, Reader, Xlsx};
    use muvuel_core::{PagedJson, RecordResult, TableQuery};
    use std::{io::Cursor, sync::Arc};

    #[test]
    fn exports_the_full_projection_in_sort_order() {
        let source = format!(
            "[{}]",
            (0..72)
                .map(|i| format!(
                    r#"{{"n":{i},"id":"001","value":" &<,\n\"quoted\" ","extra":false}}"#
                ))
                .collect::<Vec<_>>()
                .join(",")
        );
        let query: TableQuery = serde_json::from_str(
            r#"{"scope":0,"sort":{"field":["n"],"descending":true},"columns":[["id"],["value"]]}"#,
        )
        .unwrap();
        let table = TableResult::Json(
            RecordResult::build(Arc::new(PagedJson::new(source)), &query, false, || false).unwrap(),
        );
        let mut csv = Vec::new();
        write_csv(&table, &mut csv, || false).unwrap();
        let mut csv = csv::Reader::from_reader(csv.as_slice());
        assert_eq!(csv.headers().unwrap(), vec!["Index", "/id", "/value"]);
        let records = csv.records().collect::<Result<Vec<_>, _>>().unwrap();
        assert_eq!(records.len(), 72);
        assert_eq!(&records[0], vec!["71", "001", " &<,\n\"quoted\" "]);
        assert_eq!(&records[71][0], "0");

        let mut bytes = Cursor::new(Vec::new());
        write_xlsx(&table, &mut bytes, || false).unwrap();
        bytes.rewind().unwrap();
        let mut workbook = Xlsx::new(bytes).unwrap();
        let sheet = workbook.worksheet_range("Records").unwrap();
        assert_eq!(sheet.get_size(), (73, 3));
        assert_eq!(sheet[(0, 2)], Data::String("/value".into()));
        assert_eq!(sheet[(1, 0)], Data::String("71".into()));
        assert_eq!(sheet[(1, 1)], Data::String("001".into()));
        assert_eq!(sheet[(1, 2)], Data::String(" &<,\n\"quoted\" ".into()));
        assert_eq!(sheet[(72, 0)], Data::String("0".into()));
    }
}
