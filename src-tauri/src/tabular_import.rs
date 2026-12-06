use std::{
    collections::{HashMap, HashSet},
    io::{self, Write},
};

pub(crate) const MAX_INPUT_BYTES: usize = 16 * muvuel_core::MAX_BYTES;
pub(crate) const MAX_JSON_BYTES: usize = 32 * muvuel_core::MAX_BYTES;

pub(crate) struct Snapshot {
    bytes: Vec<u8>,
    limit_error: &'static str,
}

impl Snapshot {
    pub fn new(limit_error: &'static str) -> Self {
        Self {
            bytes: Vec::new(),
            limit_error,
        }
    }

    pub fn into_string(self) -> String {
        String::from_utf8(self.bytes).expect("JSON serialization emits UTF-8")
    }
}

impl Write for Snapshot {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.bytes.len() + bytes.len() > MAX_JSON_BYTES {
            return Err(io::Error::other(self.limit_error));
        }
        self.bytes.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) fn unique_headers<'a>(
    originals: impl IntoIterator<Item = (usize, &'a str)>,
) -> Vec<String> {
    let originals: Vec<_> = originals.into_iter().collect();
    let reserved: HashSet<&str> = originals.iter().map(|(_, name)| *name).collect();
    let mut counts = HashMap::new();
    let mut used = HashSet::new();
    originals
        .into_iter()
        .map(|(index, name)| {
            let suffix = counts.entry(name).or_insert(1);
            if !name.is_empty() && *suffix == 1 {
                *suffix += 1;
                return name.to_owned();
            }
            let base = if name.is_empty() {
                format!("Column {}", index + 1)
            } else {
                name.to_owned()
            };
            let mut number = if name.is_empty() { 1 } else { *suffix };
            loop {
                let candidate = if number == 1 {
                    base.clone()
                } else {
                    format!("{base} ({number})")
                };
                number += 1;
                if !reserved.contains(candidate.as_str()) && used.insert(candidate.clone()) {
                    if !name.is_empty() {
                        *suffix = number;
                    }
                    return candidate;
                }
            }
        })
        .collect()
}
