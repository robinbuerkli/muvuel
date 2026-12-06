use muvuel_core::{PAGE_BYTES, SourcePage, newline_count};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::Mutex,
    time::SystemTime,
};

#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub(crate) struct FileReference {
    pub path: PathBuf,
    pub bytes: u64,
    pub modified: Option<SystemTime>,
}

pub(crate) struct DiskSource {
    pub reference: FileReference,
    lines: Mutex<Vec<(usize, bool)>>,
}

impl DiskSource {
    pub fn new(reference: FileReference) -> Self {
        Self {
            reference,
            lines: Mutex::new(vec![(1, false)]),
        }
    }

    fn line_at(&self, file: &File, block: usize) -> Result<(usize, bool), String> {
        let mut lines = self
            .lines
            .lock()
            .map_err(|_| "Could not read source line numbers.")?;
        if block >= lines.len() {
            let mut reader = BufReader::with_capacity(128 * 1024, file);
            reader
                .seek(SeekFrom::Start(((lines.len() - 1) * PAGE_BYTES) as u64))
                .map_err(|_| "Could not seek to the source line.")?;
            let mut bytes = [0; PAGE_BYTES];
            let mut line = lines.last().expect("initial line").0;
            while block >= lines.len() {
                reader
                    .read_exact(&mut bytes)
                    .map_err(|_| "Could not count source lines.")?;
                line += newline_count(&bytes);
                lines.push((line, bytes[PAGE_BYTES - 1] != b'\n'));
            }
        }
        Ok(lines[block])
    }
}

impl FileReference {
    pub fn open(path: &Path) -> Result<(Self, File), String> {
        if !path.is_file() {
            return Err("Choose an available regular local file.".into());
        }
        let file = File::open(path).map_err(|_| "Could not open this file.")?;
        let metadata = file
            .metadata()
            .map_err(|_| "Could not read file metadata.")?;
        if !metadata.is_file() {
            return Err("Choose a regular local file.".into());
        }
        let reference = Self {
            path: path.to_owned(),
            bytes: metadata.len(),
            modified: metadata.modified().ok(),
        };
        Ok((reference, file))
    }

    pub fn reopen(&self) -> Result<File, String> {
        let (current, file) = Self::open(&self.path)?;
        if current != *self {
            return Err(
                "The original file changed. Open it again to inspect its current contents.".into(),
            );
        }
        Ok(file)
    }

    pub fn unchanged(&self, file: &File) -> Result<(), String> {
        let metadata = file.metadata().map_err(|_| "Could not check the file.")?;
        if metadata.len() != self.bytes || metadata.modified().ok() != self.modified {
            return Err("The file changed while reading. Open it again.".into());
        }
        Ok(())
    }

    pub fn read_all(&self, file: &mut File) -> Result<String, String> {
        let mut bytes = Vec::with_capacity(self.bytes as usize);
        file.take(self.bytes + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "Could not read this file.")?;
        self.unchanged(file)?;
        if bytes.len() as u64 != self.bytes {
            return Err("The file changed while opening. Try again.".into());
        }
        String::from_utf8(bytes).map_err(|_| "Choose a UTF-8 JSON file.".into())
    }
}

impl DiskSource {
    pub fn page(&self, position: usize, end: Option<usize>) -> Result<SourcePage, String> {
        let mut file = self.reference.reopen()?;
        let len = self.reference.bytes as usize;
        let position = position.min(len.saturating_sub(1));
        let offset = position / PAGE_BYTES * PAGE_BYTES;
        let line = self.line_at(&file, offset / PAGE_BYTES)?;
        let boundary = offset.saturating_add(PAGE_BYTES).min(len);
        let mut bytes = vec![0; boundary.saturating_add(3).min(len) - offset];
        file.seek(SeekFrom::Start(offset as u64))
            .and_then(|_| file.read_exact(&mut bytes))
            .map_err(|_| "Could not read this source window. Reopen the file if it changed.")?;
        self.reference.unchanged(&file)?;
        let ceil = |at: usize| {
            at + bytes[at..]
                .iter()
                .take_while(|byte| **byte & 0xc0 == 0x80)
                .count()
        };
        let start = if offset == 0 { 0 } else { ceil(0) };
        let stop = ceil(boundary - offset);
        let text = std::str::from_utf8(&bytes[start..stop]).map_err(
            |_| "This window is not valid UTF-8. Convert the file to UTF-8 and reopen it.",
        )?;
        Ok(SourcePage::unindexed(
            text,
            offset + start,
            position,
            end,
            offset.checked_sub(PAGE_BYTES),
            (offset + stop < len).then_some(offset + stop),
            line,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn reads_utf8_windows_and_detects_replaced_source() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        let first = format!("\r\n{}🚀", " ".repeat(PAGE_BYTES - 3));
        write!(file, "{first}tail").unwrap();
        let (reference, _) = FileReference::open(file.path()).unwrap();
        let source = DiskSource::new(reference);
        let page = serde_json::to_value(source.page(0, None).unwrap()).unwrap();
        assert_eq!(page["text"], first);
        assert_eq!(page["line"], 1);
        let next = page["next"].as_u64().unwrap() as usize;
        let page = serde_json::to_value(source.page(next, Some(next + 2)).unwrap()).unwrap();
        assert_eq!(page["text"], "tail");
        assert_eq!(page["line"], 2);
        assert_eq!(page["continues_line"], true);
        assert_eq!(page["highlight_end"], 2);
        assert_eq!(page["previous"], 0);
        std::fs::write(file.path(), "changed").unwrap();
        assert!(source.page(next, None).is_err());
    }
}
