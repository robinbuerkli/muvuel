use super::*;
use crate::paged::xml::{PagedXml, XmlNode, unescape_xml};

pub struct XmlRecordResult {
    document: Arc<PagedXml>,
    rows: Vec<u32>,
    fields: Vec<Field>,
    columns: Vec<Field>,
    ambiguous: usize,
    partial: bool,
    editor: bool,
}

enum XmlCell<'a> {
    Missing,
    Text(Cow<'a, str>, u32),
    Structured(Vec<u32>),
}

fn cell<'a>(nodes: &[XmlNode], source: &'a str, row: u32, field: &Field) -> XmlCell<'a> {
    let [name] = field.as_slice() else {
        return XmlCell::Missing;
    };
    let mut matches = nodes[row as usize].children.iter().copied().filter(|&id| {
        let child = &nodes[id as usize];
        matches!(child.kind, "attribute" | "element") && child.identity == *name
    });
    let Some(first) = matches.next() else {
        return XmlCell::Missing;
    };
    let node = &nodes[first as usize];
    if let Some(second) = matches.next() {
        return XmlCell::Structured([first, second].into_iter().chain(matches).collect());
    }
    if node.kind == "attribute" {
        let text = &source[node.value.clone()];
        return XmlCell::Text(unescape_xml(text).expect("validated XML attribute"), first);
    }
    let mut content = node
        .children
        .iter()
        .map(|&id| &nodes[id as usize])
        .filter(|child| child.kind != "attribute");
    match (content.next(), content.next()) {
        (None, _) => XmlCell::Text(Cow::Borrowed(""), first),
        (Some(text), None) if text.kind == "text" => {
            let raw = &source[text.value.clone()];
            if raw.len() > MAX_BYTES && raw.contains('&') {
                return XmlCell::Structured(vec![first]);
            }
            XmlCell::Text(unescape_xml(raw).expect("validated XML text"), first)
        }
        (Some(text), None) if text.kind == "cdata" => {
            XmlCell::Text(Cow::Borrowed(&source[text.value.clone()]), first)
        }
        _ => XmlCell::Structured(vec![first]),
    }
}

fn numeric(text: &str) -> Option<Decimal> {
    let text = text.trim();
    if text.is_empty() || text.len() > 512 {
        return None;
    }
    // Explicit numeric operators accept XML identifiers with leading zeroes.
    static NUMBER: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    NUMBER
        .get_or_init(|| {
            regex::Regex::new(r"^-?[0-9]+(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?$")
                .expect("constant number pattern")
        })
        .is_match(text)
        .then(|| Decimal::new(text))
}

impl XmlRecordResult {
    pub fn build(
        document: Arc<PagedXml>,
        query: &TableQuery,
        editor: bool,
        cancelled: impl Fn() -> bool,
    ) -> Result<Self, String> {
        let nodes = document
            .index
            .as_ref()
            .map_err(|error| error.message.clone())?;
        let group = nodes
            .get(query.scope as usize)
            .and_then(|node| node.records)
            .ok_or("Choose a repeated sibling element in Structure.")?;
        if query.filters.len() > 16
            || query.columns.len() > 8
            || query.filters.iter().any(|condition| {
                condition.field.len() != 1
                    || !validate_field(&condition.field)
                    || condition.operand.len() > 4096
            })
            || query
                .columns
                .iter()
                .any(|field| field.len() != 1 || !validate_field(field))
            || query
                .sort
                .as_ref()
                .is_some_and(|sort| sort.field.len() != 1 || !validate_field(&sort.field))
        {
            return Err("Choose XML attributes or direct child fields.".into());
        }
        let records = nodes[nodes[group as usize].parent as usize]
            .children
            .iter()
            .copied()
            .filter(|&id| nodes[id as usize].records == Some(group));
        let mut fields = Vec::new();
        for row in records.clone().take(PAGE_SIZE) {
            for &child in nodes[row as usize].children.iter().take(64) {
                let child = &nodes[child as usize];
                if matches!(child.kind, "attribute" | "element") && child.identity.len() <= 512 {
                    add_field(&mut fields, vec![child.identity.clone()]);
                }
            }
        }
        let operands = query
            .filters
            .iter()
            .map(|condition| match condition.op {
                Operator::Greater
                | Operator::GreaterEqual
                | Operator::Less
                | Operator::LessEqual => numeric(&condition.operand)
                    .map(Some)
                    .ok_or("Enter a number for the numeric comparison."),
                _ => Ok(None),
            })
            .collect::<Result<Vec<_>, _>>()?;
        let columns = if query.columns.is_empty() {
            fields.iter().take(6).cloned().collect()
        } else {
            query.columns.clone()
        };
        let source = &document.raw.source;
        let mut rows = Vec::new();
        let mut keys = Vec::new();
        let mut key_bytes = 0;
        let mut ambiguous = 0;
        let mut partial = false;
        for row in records {
            ensure_current(&cancelled)?;
            let mut accepted = query.filters.is_empty() || !query.any;
            let mut structured = false;
            for (condition, operand) in query.filters.iter().zip(&operands) {
                let value = cell(nodes, source, row, &condition.field);
                let yes = match (&condition.op, value) {
                    (Operator::Exists, value) => !matches!(value, XmlCell::Missing),
                    (Operator::Missing, XmlCell::Missing) => true,
                    (Operator::Contains, XmlCell::Text(text, _)) => {
                        text.contains(&condition.operand)
                    }
                    (Operator::Equals, XmlCell::Text(text, _)) => text == condition.operand,
                    (op, XmlCell::Text(text, _)) if operand.is_some() => numeric(&text)
                        .is_some_and(|number| {
                            let order = number.cmp(operand.as_ref().expect("numeric operand"));
                            match op {
                                Operator::Greater => order.is_gt(),
                                Operator::GreaterEqual => !order.is_lt(),
                                Operator::Less => order.is_lt(),
                                Operator::LessEqual => !order.is_gt(),
                                _ => false,
                            }
                        }),
                    (_, XmlCell::Structured(_)) => {
                        structured = true;
                        false
                    }
                    _ => false,
                };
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
                    let key = match cell(nodes, source, row, &sort.field) {
                        XmlCell::Text(text, _) => {
                            key_bytes += if sort.numeric {
                                text.len().min(512)
                            } else {
                                text.len()
                            };
                            if key_bytes > KEY_BYTES || (!sort.numeric && text.len() > MAX_BYTES) {
                                return Err("The sort exceeds the XML key budget.".into());
                            }
                            if sort.numeric {
                                numeric(&text).map_or(SortKey::Other(1), |number| {
                                    SortKey::Value(Scalar::Number(number))
                                })
                            } else {
                                SortKey::Value(Scalar::String(text))
                            }
                        }
                        XmlCell::Structured(_) => {
                            structured = true;
                            SortKey::Other(1)
                        }
                        XmlCell::Missing => SortKey::Other(2),
                    };
                    keys.push((row, key));
                } else {
                    rows.push(row);
                }
            }
            ambiguous += usize::from(structured);
        }
        if let Some(sort) = &query.sort {
            keys.sort_unstable_by(|(a, left), (b, right)| {
                left.cmp(right, sort.descending).then_with(|| a.cmp(b))
            });
            ensure_current(&cancelled)?;
            rows.extend(keys.into_iter().map(|(row, _)| row));
        }
        Ok(Self {
            document,
            rows,
            fields,
            columns,
            ambiguous,
            partial,
            editor,
        })
    }

    pub fn page(&self, offset: usize) -> RecordPage {
        let nodes = self
            .document
            .index
            .as_ref()
            .expect("XML records have a valid index");
        let source = &self.document.raw.source;
        let offset = offset.min(self.rows.len().saturating_sub(1)) / PAGE_SIZE * PAGE_SIZE;
        let span = |id: u32| {
            let range = &nodes[id as usize].span;
            [range.start, range.end].map(|byte| {
                if self.editor {
                    crate::offset_to_utf16(source, byte)
                } else {
                    byte
                }
            })
        };
        let rows = self
            .rows
            .iter()
            .skip(offset)
            .take(PAGE_SIZE)
            .map(|&row| RecordRow {
                index: nodes[row as usize].sibling.saturating_sub(1) as u32,
                span: span(row),
                cells: self
                    .columns
                    .iter()
                    .map(|field| match cell(nodes, source, row, field) {
                        XmlCell::Missing => CellPreview {
                            kind: "missing",
                            text: "Missing".into(),
                            span: None,
                        },
                        XmlCell::Text(text, id) => CellPreview {
                            kind: "string",
                            text: preview(&text),
                            span: Some(span(id)),
                        },
                        XmlCell::Structured(ids) => CellPreview {
                            kind: "object",
                            text: if ids.len() == 1 {
                                preview(&source[nodes[ids[0] as usize].span.clone()])
                            } else {
                                format!("{} elements", ids.len())
                            },
                            span: Some(span(if ids.len() == 1 { ids[0] } else { row })),
                        },
                    })
                    .collect(),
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
        let source = &self.document.raw.source;
        let nodes = self
            .document
            .index
            .as_ref()
            .expect("valid XML records index");
        let mut cells = Vec::with_capacity(self.columns.len() + 1);
        for &row in &self.rows {
            ensure_current(&cancelled)?;
            cells.clear();
            cells.push(
                nodes[row as usize]
                    .sibling
                    .saturating_sub(1)
                    .to_string()
                    .into(),
            );
            cells.extend(self.columns.iter().map(|field| {
                match cell(nodes, source, row, field) {
                    XmlCell::Missing => Cow::Borrowed(""),
                    XmlCell::Text(text, _) => text,
                    XmlCell::Structured(ids) if ids.len() == 1 => {
                        Cow::Borrowed(&source[nodes[ids[0] as usize].span.clone()])
                    }
                    XmlCell::Structured(ids) => Cow::Owned(
                        ids.iter()
                            .map(|&id| &source[nodes[id as usize].span.clone()])
                            .collect::<Vec<_>>()
                            .join("\n"),
                    ),
                }
            }));
            visit(&cells)?;
        }
        Ok(())
    }

    pub fn write_xml(
        &self,
        mut output: impl Write,
        budget: usize,
        cancelled: impl Fn() -> bool,
    ) -> Result<(), String> {
        if self.partial {
            return Err("Copy and export require a complete records result.".into());
        }
        let nodes = self
            .document
            .index
            .as_ref()
            .expect("XML records have a valid index");
        let mut remaining = budget;
        let mut write = |text: &str| -> Result<(), String> {
            remaining = remaining
                .checked_sub(text.len())
                .ok_or("Use Export for results larger than 1 MiB.")?;
            for chunk in text.as_bytes().chunks(64 * 1024) {
                ensure_current(&cancelled)?;
                output
                    .write_all(chunk)
                    .map_err(|_| "Could not write matching records.")?;
            }
            Ok(())
        };
        write("<records")?;
        let source = &self.document.raw.source;
        if let Some(&row) = self.rows.first() {
            let mut seen = std::collections::HashSet::new();
            let mut parent = nodes[row as usize].parent as usize;
            while parent > 0 {
                for &id in &nodes[parent].children {
                    let attribute = &nodes[id as usize];
                    let name = attribute.identity.as_str();
                    if attribute.kind != "attribute" {
                        break;
                    }
                    if (name == "@xmlns" || name.starts_with("@xmlns:")) && seen.insert(name) {
                        write(" ")?;
                        write(&source[attribute.span.clone()])?;
                    }
                }
                parent = nodes[parent].parent as usize;
            }
        }
        write(">\n")?;
        for &row in &self.rows {
            write(&source[nodes[row as usize].span.clone()])?;
            write("\n")?;
        }
        write("</records>\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_and_sorts_namespaced_xml_siblings_as_text() {
        let source = "<r xmlns='urn:a'><entry status='yes' id='02'><tag>one</tag><tag>two</tag></entry><entry status='yes' id='001'/><entry xmlns='urn:b' status='yes' id='000'/><entry status='no' id='10'/></r>";
        let document = Arc::new(PagedXml::new(source.into(), 4 * MAX_BYTES));
        let scope = document
            .index
            .as_ref()
            .unwrap()
            .iter()
            .find_map(|node| node.records)
            .unwrap();
        let query = TableQuery {
            scope,
            filters: vec![Condition {
                field: vec!["@status".into()],
                op: Operator::Equals,
                operand: "yes".into(),
            }],
            sort: Some(Sort {
                field: vec!["@id".into()],
                descending: false,
                numeric: false,
            }),
            columns: vec![vec!["@id".into()], vec!["Q{urn:a}tag".into()]],
            ..Default::default()
        };
        let table = XmlRecordResult::build(document, &query, false, || false).unwrap();
        let page = table.page(0);
        assert_eq!(page.total, 2);
        assert_eq!(page.rows[0].cells[0].text, "001");
        assert_eq!(page.rows[1].cells[0].text, "02");
        assert_eq!(page.rows[1].cells[1].kind, "object");
        let mut rows = Vec::new();
        table
            .visit_table(
                |row| {
                    rows.push(row.iter().map(ToString::to_string).collect::<Vec<_>>());
                    Ok(())
                },
                || false,
            )
            .unwrap();
        assert_eq!(rows[0], ["Index", "/@id", "/Q{urn:a}tag"]);
        assert_eq!(rows[1], ["1", "001", ""]);
        assert_eq!(rows[2], ["0", "02", "<tag>one</tag>\n<tag>two</tag>"]);
        assert_eq!(
            &source[page.rows[0].span[0]..page.rows[0].span[1]],
            "<entry status='yes' id='001'/>"
        );
        let mut output = Vec::new();
        table.write_xml(&mut output, 1024, || false).unwrap();
        let exported = PagedXml::new(String::from_utf8(output).unwrap(), 4 * MAX_BYTES);
        assert_eq!(
            exported
                .index
                .unwrap()
                .iter()
                .filter(|node| node.identity == "Q{urn:a}entry")
                .count(),
            2
        );
    }

    #[test]
    fn explicit_numeric_sort_preserves_spelling_and_source_order_across_pages() {
        let source = format!(
            "<r><item id='10'/>{}<item id='2'/></r>",
            "<item id='02'/>".repeat(PAGE_SIZE)
        );
        let document = Arc::new(PagedXml::new(source, 4 * MAX_BYTES));
        let scope = document
            .index
            .as_ref()
            .unwrap()
            .iter()
            .find_map(|node| node.records)
            .unwrap();
        let mut query = TableQuery {
            scope,
            sort: Some(Sort {
                field: vec!["@id".into()],
                descending: false,
                numeric: true,
            }),
            ..Default::default()
        };
        let table = XmlRecordResult::build(document.clone(), &query, false, || false).unwrap();
        assert_eq!(table.page(0).rows.len(), PAGE_SIZE);
        assert_eq!(table.page(0).rows[0].cells[0].text, "02");
        let last = table.page(PAGE_SIZE);
        assert_eq!(last.rows.len(), 2);
        assert_eq!(last.rows[0].index as usize, PAGE_SIZE + 1);
        assert_eq!(last.rows[0].cells[0].text, "2");
        assert_eq!(last.rows[1].cells[0].text, "10");
        query.sort.as_mut().unwrap().numeric = false;
        let text = XmlRecordResult::build(document, &query, false, || false).unwrap();
        assert_eq!(text.page(PAGE_SIZE).rows[0].cells[0].text, "10");
    }
}
