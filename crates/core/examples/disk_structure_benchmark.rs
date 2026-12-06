use muvuel_core::DiskJson;
use std::{
    env,
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
    time::Instant,
};

const VALUES: u64 = 50_000_001;
const VALUE: &[u8] = br#""01234567890123456789012345678901234567890123456789012","#;
const BATCH_VALUES: usize = 4096;

// Generate the same valid JSON stream on demand for hosts with limited temporary disk space.
struct Fixture {
    position: u64,
    length: u64,
    batch: Vec<u8>,
}

impl Fixture {
    fn new(values: u64) -> Self {
        Self {
            position: 0,
            length: values * VALUE.len() as u64 + 1,
            batch: VALUE.repeat(BATCH_VALUES),
        }
    }
}

impl Read for Fixture {
    fn read(&mut self, mut buffer: &mut [u8]) -> io::Result<usize> {
        let count = (self.length - self.position).min(buffer.len() as u64) as usize;
        buffer = &mut buffer[..count];
        if self.position == 0 && !buffer.is_empty() {
            buffer[0] = b'[';
            buffer = &mut buffer[1..];
            self.position += 1;
        }
        while !buffer.is_empty() {
            let offset = (self.position - 1) as usize % self.batch.len();
            let length = buffer.len().min(self.batch.len() - offset);
            buffer[..length].copy_from_slice(&self.batch[offset..offset + length]);
            self.position += length as u64;
            if self.position == self.length {
                buffer[length - 1] = b']';
            }
            buffer = &mut buffer[length..];
        }
        Ok(count)
    }
}

fn measure(source: File, input: impl Read, count: Option<u64>, bytes: u64) -> io::Result<()> {
    let start = Instant::now();
    let (index, _) = DiskJson::build(input, tempfile::tempfile()?, tempfile::tempfile()?, || {
        false
    })
    .map_err(|diagnostic| {
        io::Error::other(format!(
            "Byte {}: {}",
            diagnostic.offset, diagnostic.message
        ))
    })?;
    println!("Indexed {bytes} bytes in {:.2?}", start.elapsed());
    let root = serde_json::to_value(index.page(source.try_clone()?, 0, 0)?)?;
    let children = root["scope"]["children"].as_u64().unwrap();
    if let Some(count) = count {
        assert_eq!(children, count);
    }
    let start = Instant::now();
    let distant = index.page(source, 0, children.saturating_sub(1) as usize)?;
    let elapsed = start.elapsed();
    if let Some(count) = count {
        let distant = serde_json::to_value(distant)?;
        let row = distant["rows"].as_array().unwrap().last().unwrap();
        assert_eq!(row["start"], bytes - VALUE.len() as u64);
        assert_eq!(row["end"], bytes - 1);
        assert_eq!(distant["scope"]["children"], count);
    }
    println!("Root has {children} children. Final page read in {elapsed:.2?}.");
    Ok(())
}

fn main() -> io::Result<()> {
    if let Some(path) = env::args_os().nth(1) {
        let file = File::open(Path::new(&path))?;
        let bytes = file.metadata()?.len();
        return measure(file, File::open(path)?, None, bytes);
    }
    let mut fixture = Fixture::new(VALUES);
    let mut source = tempfile::tempfile()?;
    // Only the head and tail are read for page verification. The indexer validates the full stream.
    let mut sample = [0; 16 * 1024];
    fixture.read_exact(&mut sample)?;
    source.write_all(&sample)?;
    fixture.position = fixture.length - sample.len() as u64;
    source.seek(SeekFrom::Start(fixture.position))?;
    fixture.read_exact(&mut sample)?;
    source.write_all(&sample)?;
    source.rewind()?;
    fixture.position = 0;
    let bytes = fixture.length;
    measure(source, fixture, Some(VALUES), bytes)
}
