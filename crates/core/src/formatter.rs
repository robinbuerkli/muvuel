use super::{MAX_BYTES, strict_ast, validate_whitespace};
use std::io::Write;

const DRAFT_LIMIT: &str = "Formatted JSON would exceed the 1 MiB editing limit.";
const COPY_LIMIT: &str = "Formatted JSON would exceed the 256 MiB export limit.";
const INDENT: [u8; 1024] = [b' '; 1024];

pub fn format_json(source: &str) -> Result<String, String> {
    if source.len() > MAX_BYTES {
        return Err(DRAFT_LIMIT.into());
    }
    validate_whitespace(source, true).map_err(|error| error.message)?;
    if strict_ast(source, true)
        .map_err(|error| error.message)?
        .value
        .is_none()
    {
        return Err("Enter a JSON value before formatting.".into());
    }
    let mut bytes = Vec::with_capacity(source.len());
    format_validated(source, &mut bytes, MAX_BYTES, DRAFT_LIMIT)?;
    String::from_utf8(bytes).map_err(|_| "Could not encode the formatted JSON.".into())
}

pub(crate) fn format_copy(source: &str, output: impl Write) -> Result<(), String> {
    format_validated(source, output, 256 * MAX_BYTES, COPY_LIMIT)
}

fn format_validated(
    source: &str,
    mut output: impl Write,
    mut remaining: usize,
    limit_error: &'static str,
) -> Result<(), String> {
    let mut write = |bytes: &[u8]| {
        remaining = remaining.checked_sub(bytes.len()).ok_or(limit_error)?;
        output
            .write_all(bytes)
            .map_err(|_| "Could not write formatted JSON.")
    };
    let mut previous = 0;
    let mut depth = 0;
    let mut token = |text: &[u8]| {
        let first = text[0];
        let closes = matches!(first, b']' | b'}');
        let follows_open = matches!(previous, b'[' | b'{');
        if closes {
            depth -= 1;
        }
        if (closes && !follows_open) || (!closes && matches!(previous, b'[' | b'{' | b',')) {
            write(b"\n")?;
            write(
                INDENT
                    .get(..depth * 2)
                    .ok_or("JSON nesting is too deep to format.")?,
            )?;
        }
        if previous == b':' {
            write(b" ")?;
        }
        write(text)?;
        if matches!(first, b'[' | b'{') {
            depth += 1;
        }
        previous = first;
        Ok::<_, &str>(())
    };

    // Keep raw slices so even a very long or escaped string needs no decoded copy.
    let source = source.as_bytes();
    let mut start = None;
    let mut quoted = false;
    let mut escaped = false;
    for (offset, &byte) in source.iter().enumerate() {
        if quoted {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                quoted = false;
            }
        } else if matches!(
            byte,
            b'{' | b'}' | b'[' | b']' | b',' | b':' | b' ' | b'\n' | b'\r' | b'\t'
        ) {
            if let Some(start) = start.take() {
                token(&source[start..offset])?;
            }
            if !byte.is_ascii_whitespace() {
                token(&source[offset..offset + 1])?;
            }
        } else {
            start.get_or_insert(offset);
            quoted = byte == b'"';
        }
    }
    if let Some(start) = start {
        token(&source[start..])?;
    }
    write(b"\n").map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_only_whitespace_and_keeps_exact_tokens() {
        let source =
            r#"{"z":9007199254740993,"\u007a":1.2300e+2,"a":[{},[],{"t":"text \" [ ] \\ 🧪"}]}"#;
        let expected = r#"{
  "z": 9007199254740993,
  "\u007a": 1.2300e+2,
  "a": [
    {},
    [],
    {
      "t": "text \" [ ] \\ 🧪"
    }
  ]
}
"#;
        assert_eq!(format_json(source).unwrap(), expected);
        assert_eq!(format_json(expected).unwrap(), expected);
        assert_eq!(format_json(" -0e+00 ").unwrap(), "-0e+00\n");
    }

    #[test]
    fn rejects_invalid_and_oversized_results() {
        assert!(format_json("[1,]").is_err());
        assert!(format_json(" ").is_err());
        let source = format!("[{}0]", "0,".repeat(MAX_BYTES / 4));
        assert_eq!(format_json(&source).unwrap_err(), DRAFT_LIMIT);
    }
}
