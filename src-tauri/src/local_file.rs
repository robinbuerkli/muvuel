use muvuel_core::{PAGE_BYTES, SourcePage};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub(crate) struct FileReference {
    pub path: PathBuf,
    pub bytes: u64,
    pub modified: Option<SystemTime>,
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

    pub fn page(&self, position: usize, end: Option<usize>) -> Result<SourcePage, String> {
        let mut file = self.reopen()?;
        let len = self.bytes as usize;
        let position = position.min(len.saturating_sub(1));
        let offset = position / PAGE_BYTES * PAGE_BYTES;
        let boundary = offset.saturating_add(PAGE_BYTES).min(len);
        let mut bytes = vec![0; boundary.saturating_add(3).min(len) - offset];
        file.seek(SeekFrom::Start(offset as u64))
            .and_then(|_| file.read_exact(&mut bytes))
            .map_err(|_| "Could not read this JSON window. Reopen the file if it changed.")?;
        self.unchanged(&file)?;
        let ceil = |at: usize| {
            at + bytes[at..]
                .iter()
                .take_while(|byte| **byte & 0xc0 == 0x80)
                .count()
        };
        let start = if offset == 0 { 0 } else { ceil(0) };
        let stop = ceil(boundary - offset);
        let text = std::str::from_utf8(&bytes[start..stop])
            .map_err(|_| "This part of the file is not valid UTF-8.")?;
        Ok(SourcePage::unindexed(
            text,
            offset + start,
            position,
            end,
            offset.checked_sub(PAGE_BYTES),
            (offset + stop < len).then_some(offset + stop),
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
        let first = format!("{}🚀", " ".repeat(PAGE_BYTES - 1));
        write!(file, "{first}tail").unwrap();
        let (reference, _) = FileReference::open(file.path()).unwrap();
        let page = serde_json::to_value(reference.page(0, None).unwrap()).unwrap();
        assert_eq!(page["text"], first);
        let next = page["next"].as_u64().unwrap() as usize;
        let page = serde_json::to_value(reference.page(next, Some(next + 2)).unwrap()).unwrap();
        assert_eq!(page["text"], "tail");
        assert_eq!(page["highlight_end"], 2);
        assert_eq!(page["previous"], 0);
        std::fs::write(file.path(), "changed").unwrap();
        assert!(reference.page(next, None).is_err());
    }
}
