//! Temporary preorder index for JSON that cannot be held in memory.
use super::{Breadcrumb, PAGE_BYTES, PAGE_ROWS, Page, Row, decode_string, preview};
use crate::Diagnostic;
use std::{
    fs::File,
    io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    sync::Mutex,
};

const BUFFER: usize = 256 * 1024;
const NODE_BYTES: usize = 48;
const ROOT_PARENT: u32 = u32::MAX;
type LineCheckpoints = Vec<(usize, bool)>;

pub struct DiskJson {
    index: Mutex<IndexReader>,
    count: u32,
}

struct IndexReader {
    nodes: Window,
    checkpoints: Window,
}

struct Window {
    reader: BufReader<File>,
    position: Option<u64>,
}

impl Window {
    fn new(file: File, capacity: usize) -> Self {
        Self {
            reader: BufReader::with_capacity(capacity, file),
            position: None,
        }
    }

    fn read_at(&mut self, position: u64, bytes: &mut [u8]) -> io::Result<()> {
        if let Some(previous) = self.position.take() {
            self.reader
                .seek_relative(position as i64 - previous as i64)?;
        } else {
            self.reader.seek(SeekFrom::Start(position))?;
        }
        self.reader.read_exact(bytes)?;
        self.position = Some(position + bytes.len() as u64);
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Node {
    start: u64,
    value: u64,
    end: u64,
    parent: u32,
    ordinal: u32,
    after: u32,
    children: u32,
    checkpoint: u32,
    kind: u8,
}

impl Node {
    fn bytes(self) -> [u8; NODE_BYTES] {
        let mut bytes = [0; NODE_BYTES];
        bytes[..8].copy_from_slice(&self.start.to_le_bytes());
        bytes[8..16].copy_from_slice(&self.value.to_le_bytes());
        bytes[16..24].copy_from_slice(&self.end.to_le_bytes());
        let (slots, _) = bytes[24..44].as_chunks_mut::<4>();
        for (slot, value) in slots.iter_mut().zip([
            self.parent,
            self.ordinal,
            self.after,
            self.children,
            self.checkpoint,
        ]) {
            *slot = value.to_le_bytes();
        }
        bytes[44] = self.kind;
        bytes
    }

    fn read(bytes: [u8; NODE_BYTES]) -> Self {
        let wide = |at| u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
        let narrow = |at| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        Self {
            start: wide(0),
            value: wide(8),
            end: wide(16),
            parent: narrow(24),
            ordinal: narrow(28),
            after: narrow(32),
            children: narrow(36),
            checkpoint: narrow(40),
            kind: bytes[44],
        }
    }

    fn label(self, source: &mut Window) -> io::Result<String> {
        if self.parent == ROOT_PARENT {
            return Ok("root".into());
        }
        if self.start == self.value {
            return Ok(self.ordinal.to_string());
        }
        let mut bytes = [0; 644];
        let length = (self.value - self.start).min(bytes.len() as u64) as usize;
        source.read_at(self.start, &mut bytes[..length])?;
        let mut escaped = false;
        for (offset, &byte) in bytes[1..length].iter().enumerate() {
            match (escaped, byte) {
                (false, b'"') => {
                    let raw =
                        std::str::from_utf8(&bytes[..offset + 2]).map_err(io::Error::other)?;
                    if let Some(label) = decode_string(raw) {
                        return Ok(preview(&label));
                    }
                    break;
                }
                (false, b'\\') => escaped = true,
                _ => escaped = false,
            }
        }
        Ok(preview(&String::from_utf8_lossy(&bytes[1..length])))
    }

    fn row(self, id: u32, source: &mut Window) -> io::Result<Row> {
        let (kind, value) = match self.kind {
            b'{' => ("object", format!("{{{}}}", self.children)),
            b'[' => ("array", format!("[{}]", self.children)),
            byte => {
                let kind = match byte {
                    b'"' => "string",
                    b't' | b'f' => "boolean",
                    b'n' => "null",
                    _ => "number",
                };
                let mut bytes = [0; 644];
                let length = (self.end - self.value).min(bytes.len() as u64) as usize;
                source.read_at(self.value, &mut bytes[..length])?;
                (kind, preview(&String::from_utf8_lossy(&bytes[..length])))
            }
        };
        Ok(Row {
            id,
            label: self.label(source)?,
            kind,
            preview: value,
            children: self.children,
            start: self.start as usize,
            end: self.end as usize,
            duplicate: false,
            path: None,
            records: None,
        })
    }
}

impl IndexReader {
    fn node(&mut self, id: u32) -> io::Result<Node> {
        let mut bytes = [0; NODE_BYTES];
        self.nodes
            .read_at(u64::from(id) * NODE_BYTES as u64, &mut bytes)?;
        Ok(Node::read(bytes))
    }

    fn child_page(&mut self, parent: Node, page: usize) -> io::Result<u32> {
        let mut bytes = [0; 4];
        self.checkpoints.read_at(
            (u64::from(parent.checkpoint) + page as u64 - 1) * 4,
            &mut bytes,
        )?;
        Ok(u32::from_le_bytes(bytes))
    }
}

pub(super) struct MapReader<'a> {
    index: &'a DiskJson,
    source: Window,
}

impl super::coordinate_map::MapRead for MapReader<'_> {
    fn node(&mut self, id: u32) -> Option<super::coordinate_map::MapNode> {
        use super::{Kind, coordinate_map::MapNode};
        if id >= self.index.count {
            return None;
        }
        let node = self.index.index.lock().ok()?.node(id).ok()?;
        Some(MapNode {
            kind: match node.kind {
                b'{' => Kind::Object,
                b'[' => Kind::Array,
                b'"' => Kind::String,
                b't' | b'f' => Kind::Boolean,
                b'n' => Kind::Null,
                _ => Kind::Number,
            },
            start: node.start as usize,
            value: node.value as usize,
            end: node.end as usize,
            first: (node.children > 0).then_some(id + 1),
            parent: (node.parent != ROOT_PARENT).then_some(node.parent),
            next: (node.after < self.index.count).then_some(node.after),
            count: node.children as usize,
        })
    }

    fn raw(&mut self, range: std::ops::Range<usize>) -> Option<Vec<u8>> {
        let mut bytes = vec![0; range.len()];
        self.source.read_at(range.start as u64, &mut bytes).ok()?;
        Some(bytes)
    }
}

impl DiskJson {
    pub(super) fn map_reader(&self, source: File) -> MapReader<'_> {
        MapReader {
            index: self,
            source: Window::new(source, 8192),
        }
    }

    pub fn build(
        source: impl Read,
        nodes: File,
        checkpoints: File,
        cancelled: impl Fn() -> bool,
    ) -> Result<(Self, LineCheckpoints), Diagnostic> {
        let mut parser = Parser {
            input: Input::new(source, cancelled),
            nodes: NodeWriter {
                file: nodes,
                pending: Vec::with_capacity(BUFFER),
                flushed: 0,
                count: 0,
            },
            checkpoints: BufWriter::with_capacity(BUFFER, checkpoints),
            checkpoint_count: 0,
        };
        let result = parser.document();
        let (nodes, checkpoints) = result.map_err(|error| Diagnostic {
            message: error.to_string(),
            offset: parser.input.absolute() as usize,
        })?;
        Ok((
            Self {
                count: parser.nodes.count,
                index: Mutex::new(IndexReader {
                    nodes: Window::new(nodes, BUFFER),
                    checkpoints: Window::new(checkpoints, 8192),
                }),
            },
            parser.input.lines,
        ))
    }

    pub fn page(&self, source: File, scope: u32, offset: usize) -> io::Result<Page> {
        let mut index = self
            .index
            .lock()
            .map_err(|_| io::Error::other("The Structure index could not be read."))?;
        let mut source = Window::new(source, 8192);
        let scope = if scope < self.count { scope } else { 0 };
        let node = index.node(scope)?;
        let count = node.children as usize;
        let offset = offset.min(count.saturating_sub(1)) / PAGE_ROWS * PAGE_ROWS;
        let mut id = if offset == 0 {
            scope + 1
        } else {
            index.child_page(node, offset / PAGE_ROWS)?
        };
        let mut rows = Vec::with_capacity((count - offset).min(PAGE_ROWS));
        for _ in offset..count.min(offset.saturating_add(PAGE_ROWS)) {
            let child = index.node(id)?;
            rows.push(child.row(id, &mut source)?);
            id = child.after;
        }
        Ok(Page {
            scope: node.row(scope, &mut source)?,
            parent: (node.parent != ROOT_PARENT).then_some(node.parent),
            parent_offset: node.ordinal as usize,
            offset,
            rows,
        })
    }

    pub fn target_at(&self, position: u64) -> io::Result<Option<super::FindTarget>> {
        let mut index = self
            .index
            .lock()
            .map_err(|_| io::Error::other("The Structure index could not be read."))?;
        let (mut low, mut high) = (0, self.count);
        while low < high {
            let middle = low + (high - low) / 2;
            if index.node(middle)?.start <= position {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        let Some(mut id) = low.checked_sub(1) else {
            return Ok(None);
        };
        loop {
            let node = index.node(id)?;
            if position < node.end {
                return Ok(Some(super::FindTarget {
                    node: id,
                    scope: if node.parent == ROOT_PARENT {
                        id
                    } else {
                        node.parent
                    },
                    offset: node.ordinal as usize / PAGE_ROWS * PAGE_ROWS,
                    records: None,
                }));
            }
            if node.parent == ROOT_PARENT {
                return Ok(None);
            }
            id = node.parent;
        }
    }

    pub fn breadcrumbs(&self, source: File, mut id: u32) -> io::Result<Vec<Breadcrumb>> {
        let mut index = self
            .index
            .lock()
            .map_err(|_| io::Error::other("The Structure index could not be read."))?;
        let mut source = Window::new(source, 8192);
        let mut items = Vec::new();
        while id < self.count {
            let node = index.node(id)?;
            let label = if node.parent == ROOT_PARENT {
                String::new()
            } else {
                node.label(&mut source)?
                    .replace('~', "~0")
                    .replace('/', "~1")
            };
            items.push(Breadcrumb {
                id,
                label,
                position: node.ordinal as usize,
                duplicate: false,
            });
            id = node.parent;
        }
        items.reverse();
        Ok(items)
    }
}

struct NodeWriter {
    file: File,
    pending: Vec<u8>,
    flushed: u64,
    count: u32,
}

impl NodeWriter {
    fn append(&mut self, mut node: Node) -> io::Result<u32> {
        let id = self.count;
        node.after = id.checked_add(1).ok_or_else(|| {
            invalid("This JSON has more values than the disk-backed Structure index can address.")
        })?;
        if self.pending.len() + NODE_BYTES > BUFFER {
            self.flush()?;
        }
        self.count = node.after;
        self.pending.extend_from_slice(&node.bytes());
        Ok(id)
    }

    fn update(&mut self, id: u32, node: Node) -> io::Result<()> {
        let position = u64::from(id) * NODE_BYTES as u64;
        if position >= self.flushed {
            let offset = (position - self.flushed) as usize;
            self.pending[offset..offset + NODE_BYTES].copy_from_slice(&node.bytes());
        } else {
            self.file.seek(SeekFrom::Start(position))?;
            self.file.write_all(&node.bytes())?;
        }
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.seek(SeekFrom::Start(self.flushed))?;
        self.file.write_all(&self.pending)?;
        self.flushed += self.pending.len() as u64;
        self.pending.clear();
        Ok(())
    }
}

struct Input<R, C> {
    reader: R,
    cancelled: C,
    bytes: Vec<u8>,
    base: u64,
    at: usize,
    end: usize,
    eof: bool,
    utf8_tail: [u8; 4],
    utf8_len: usize,
    lines: LineCheckpoints,
    line: usize,
}

impl<R: Read, C: Fn() -> bool> Input<R, C> {
    fn new(reader: R, cancelled: C) -> Self {
        Self {
            reader,
            cancelled,
            bytes: vec![0; BUFFER + 4],
            base: 0,
            at: 0,
            end: 0,
            eof: false,
            utf8_tail: [0; 4],
            utf8_len: 0,
            lines: vec![(1, false)],
            line: 1,
        }
    }

    fn absolute(&self) -> u64 {
        self.base + self.at as u64
    }

    fn fill(&mut self) -> io::Result<()> {
        if (self.cancelled)() {
            return Err(io::Error::other("Structure indexing was cancelled."));
        }
        self.base += self.end as u64;
        self.at = 0;
        let carry = self.utf8_len;
        self.bytes[..carry].copy_from_slice(&self.utf8_tail[..carry]);
        self.end = self.reader.read(&mut self.bytes[carry..carry + BUFFER])?;
        self.eof = self.end == 0;
        let data = &self.bytes[..carry + self.end];
        self.utf8_len = 0;
        if let Err(error) = std::str::from_utf8(data) {
            if self.eof || error.error_len().is_some() {
                self.at = error.valid_up_to().saturating_sub(carry);
                return Err(invalid("JSON source must be valid UTF-8."));
            }
            let tail = &data[error.valid_up_to()..];
            self.utf8_tail[..tail.len()].copy_from_slice(tail);
            self.utf8_len = tail.len();
        }
        self.bytes.copy_within(carry..carry + self.end, 0);
        // Source can continue counting on demand if the file outgrows this cache.
        let mut position = self.base;
        let mut bytes = &self.bytes[..self.end];
        while !bytes.is_empty() && self.lines.len() < 1_000_000 {
            let step = bytes.len().min(PAGE_BYTES - position as usize % PAGE_BYTES);
            self.line += memchr::memchr_iter(b'\n', &bytes[..step]).count();
            position += step as u64;
            if position.is_multiple_of(PAGE_BYTES as u64) {
                self.lines.push((self.line, bytes[step - 1] != b'\n'));
            }
            bytes = &bytes[step..];
        }
        Ok(())
    }

    fn peek(&mut self) -> io::Result<Option<u8>> {
        if self.at == self.end && !self.eof {
            self.fill()?;
        }
        Ok((self.at < self.end).then(|| self.bytes[self.at]))
    }

    fn take(&mut self, byte: u8) -> io::Result<bool> {
        if self.peek()? != Some(byte) {
            return Ok(false);
        }
        self.at += 1;
        Ok(true)
    }

    fn expect(&mut self, byte: u8, message: &'static str) -> io::Result<()> {
        if self.take(byte)? {
            Ok(())
        } else {
            Err(invalid(message))
        }
    }

    fn whitespace(&mut self) -> io::Result<()> {
        while matches!(self.peek()?, Some(b' ' | b'\n' | b'\r' | b'\t')) {
            self.at += 1;
        }
        Ok(())
    }

    fn string(&mut self) -> io::Result<()> {
        self.expect(b'"', "Expected a quoted JSON string.")?;
        while self.peek()?.is_some() {
            let data = &self.bytes[self.at..self.end];
            let special = memchr::memchr2(b'"', b'\\', data).unwrap_or(data.len());
            if data[..special].iter().any(|&byte| byte < 0x20) {
                return Err(invalid("Unescaped control character in JSON string."));
            }
            self.at += special;
            if self.at == self.end {
                continue;
            }
            if self.take(b'"')? {
                return Ok(());
            }
            self.at += 1;
            match self.peek()? {
                Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => self.at += 1,
                Some(b'u') => {
                    self.at += 1;
                    let first = self.hex()?;
                    if (0xd800..=0xdbff).contains(&first) {
                        self.expect(b'\\', "Expected a Unicode surrogate pair.")?;
                        self.expect(b'u', "Expected a Unicode surrogate pair.")?;
                        if !(0xdc00..=0xdfff).contains(&self.hex()?) {
                            return Err(invalid("Invalid Unicode surrogate pair."));
                        }
                    } else if (0xdc00..=0xdfff).contains(&first) {
                        return Err(invalid("Invalid Unicode surrogate pair."));
                    }
                }
                _ => return Err(invalid("Invalid JSON escape.")),
            }
        }
        Err(invalid("Unterminated JSON string."))
    }

    fn hex(&mut self) -> io::Result<u16> {
        let mut code = 0;
        for _ in 0..4 {
            let digit = self
                .peek()?
                .and_then(|byte| (byte as char).to_digit(16))
                .ok_or_else(|| invalid("Invalid Unicode escape."))?;
            self.at += 1;
            code = code * 16 + digit as u16;
        }
        Ok(code)
    }

    fn digits(&mut self) -> io::Result<()> {
        let start = self.absolute();
        while matches!(self.peek()?, Some(b'0'..=b'9')) {
            self.at += 1;
        }
        if start == self.absolute() {
            return Err(invalid("Expected a JSON digit."));
        }
        Ok(())
    }

    fn number(&mut self) -> io::Result<()> {
        self.take(b'-')?;
        if !self.take(b'0')? {
            self.digits()?;
        }
        if self.take(b'.')? {
            self.digits()?;
        }
        if matches!(self.peek()?, Some(b'e' | b'E')) {
            self.at += 1;
            if !self.take(b'+')? {
                self.take(b'-')?;
            }
            self.digits()?;
        }
        Ok(())
    }
}

struct Parser<R, C> {
    input: Input<R, C>,
    nodes: NodeWriter,
    checkpoints: BufWriter<File>,
    checkpoint_count: u32,
}

impl<R: Read, C: Fn() -> bool> Parser<R, C> {
    fn document(&mut self) -> io::Result<(File, File)> {
        if self.input.take(0xef)? {
            self.input.expect(0xbb, "Expected a JSON value.")?;
            self.input.expect(0xbf, "Expected a JSON value.")?;
        }
        self.input.whitespace()?;
        self.value(self.input.absolute(), ROOT_PARENT, 0, 0)?;
        self.input.whitespace()?;
        if self.input.peek()?.is_some() {
            return Err(invalid("Expected the end of the JSON document."));
        }
        self.nodes.flush()?;
        self.checkpoints.flush()?;
        self.nodes.file.rewind()?;
        self.checkpoints.seek(SeekFrom::Start(0))?;
        Ok((
            self.nodes.file.try_clone()?,
            self.checkpoints.get_ref().try_clone()?,
        ))
    }

    fn value(&mut self, start: u64, parent: u32, ordinal: u32, depth: usize) -> io::Result<()> {
        if depth > 512 {
            return Err(invalid("Maximum JSON nesting depth exceeded."));
        }
        let value = self.input.absolute();
        let kind = self
            .input
            .peek()?
            .ok_or_else(|| invalid("Expected a JSON value."))?;
        let mut node = Node {
            start,
            value,
            end: value,
            parent,
            ordinal,
            after: 0,
            children: 0,
            checkpoint: 0,
            kind,
        };
        match kind {
            b'{' | b'[' => {
                let id = self.nodes.append(node)?;
                self.container(id, &mut node, depth)?;
                node.end = self.input.absolute();
                node.after = self.nodes.count;
                self.nodes.update(id, node)?;
                return Ok(());
            }
            b'"' => self.input.string()?,
            b'-' | b'0'..=b'9' => self.input.number()?,
            b't' | b'f' | b'n' => {
                let literal: &[u8] = match kind {
                    b't' => b"true",
                    b'f' => b"false",
                    _ => b"null",
                };
                for &byte in literal {
                    self.input.expect(byte, "Invalid JSON literal.")?;
                }
            }
            _ => return Err(invalid("Expected a JSON value.")),
        }
        node.end = self.input.absolute();
        self.nodes.append(node)?;
        Ok(())
    }

    fn container(&mut self, id: u32, node: &mut Node, depth: usize) -> io::Result<()> {
        let object = node.kind == b'{';
        let close = if object { b'}' } else { b']' };
        self.input.at += 1;
        self.input.whitespace()?;
        if self.input.take(close)? {
            return Ok(());
        }
        let mut checkpoints = Vec::new();
        loop {
            let start = self.input.absolute();
            if object {
                self.input.string()?;
                self.input.whitespace()?;
                self.input
                    .expect(b':', "Expected a colon after the JSON key.")?;
                self.input.whitespace()?;
            }
            if node.children > 0 && (node.children as usize).is_multiple_of(PAGE_ROWS) {
                checkpoints.push(self.nodes.count.to_le_bytes());
            }
            self.value(start, id, node.children, depth + 1)?;
            node.children += 1;
            self.input.whitespace()?;
            if self.input.take(close)? {
                break;
            }
            self.input
                .expect(b',', "Expected a comma or closing delimiter.")?;
            self.input.whitespace()?;
        }
        node.checkpoint = self.checkpoint_count;
        self.checkpoint_count += checkpoints.len() as u32;
        self.checkpoints.write_all(checkpoints.as_flattened())?;
        Ok(())
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn writes_the_last_addressable_node_and_rejects_overflow() {
        let mut writer = NodeWriter {
            file: tempfile::tempfile().unwrap(),
            pending: Vec::new(),
            flushed: 0,
            count: u32::MAX - 1,
        };
        let node = Node {
            start: 0,
            value: 0,
            end: 1,
            parent: ROOT_PARENT,
            ordinal: 0,
            after: 0,
            children: 0,
            checkpoint: 0,
            kind: b'0',
        };
        assert_eq!(writer.append(node).unwrap(), u32::MAX - 1);
        let stored = Node::read(writer.pending.as_slice().try_into().unwrap());
        assert_eq!(stored.after, u32::MAX);
        assert!(writer.append(node).is_err());
        assert_eq!(writer.pending.len(), NODE_BYTES);
    }

    #[test]
    fn accepts_utf8_and_escape_sequences_split_between_reads() {
        let source = "\u{feff}[\n\t\"🚀\\uD83D\\uDE80\", -10.4e-2, true, null]";
        struct OneByte<R>(R);
        impl<R: Read> Read for OneByte<R> {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                let length = buffer.len().min(1);
                self.0.read(&mut buffer[..length])
            }
        }
        let (index, _) = DiskJson::build(
            OneByte(Cursor::new(source.as_bytes())),
            tempfile::tempfile().unwrap(),
            tempfile::tempfile().unwrap(),
            || false,
        )
        .unwrap_or_else(|error| panic!("{}", error.message));
        let mut source_file = tempfile::tempfile().unwrap();
        source_file.write_all(source.as_bytes()).unwrap();
        let page = index.page(source_file, 0, 0).unwrap();
        assert_eq!(page.rows[0].preview, "\"🚀\\uD83D\\uDE80\"");
        assert_eq!(page.rows[1].preview, "-10.4e-2");
    }

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn renders_source_ranges_after_four_gibibytes() {
        let start = 4_u64 * 1024 * 1024 * 1024;
        let node = Node {
            start,
            value: start,
            end: start + 2,
            parent: ROOT_PARENT,
            ordinal: 0,
            after: 1,
            children: 0,
            checkpoint: 0,
            kind: b'4',
        };
        let mut source = tempfile::tempfile().unwrap();
        source.seek(SeekFrom::Start(start)).unwrap();
        source.write_all(b"42").unwrap();
        let row = Node::read(node.bytes())
            .row(0, &mut Window::new(source, 8192))
            .unwrap();
        assert_eq!(row.start as u64, start);
        assert_eq!(row.end as u64, start + 2);
        assert_eq!(row.preview, "42");
    }
}
