//! Versioned, checksummed, incrementally produced snapshot bytes.

use std::collections::BTreeSet;

use crc32fast::Hasher;
use sandbox_core::error::SandboxError;

use super::{Snapshot, SnapshotFile, SnapshotLimits, validate_limits, validate_path};
use crate::fs::{SANDBOX_ROOT, SandboxFs, SnapshotGuard, resolve};

pub(crate) const MAGIC: &[u8] = b"EDSNAP2\0";
const LEGACY_MAGIC: &[u8] = b"EDSNAP1\0";
const KIND_END: u8 = 0;
const KIND_FILE: u8 = 1;
const KIND_DIRECTORY: u8 = 2;

#[derive(Debug, Clone)]
enum IndexedEntry {
    Directory {
        path: String,
    },
    File {
        path: String,
        size: u64,
        source: usize,
    },
}

struct CurrentFile {
    bytes: Vec<u8>,
    offset: usize,
    checksum: u32,
    header_sent: bool,
}

/// A bounded chunk producer over either a live filesystem or a materialised snapshot.
pub struct SnapshotStream<'a> {
    fs: Option<&'a dyn SandboxFs>,
    snapshot: Option<&'a Snapshot>,
    entries: Vec<IndexedEntry>,
    limits: SnapshotLimits,
    started: bool,
    index: usize,
    current: Option<CurrentFile>,
    finished: bool,
    crc: Hasher,
    _snapshot: Option<Box<dyn SnapshotGuard + 'a>>,
}

impl<'a> SnapshotStream<'a> {
    /// Index a filesystem without reading file contents.
    pub fn capture(fs: &'a dyn SandboxFs, limits: SnapshotLimits) -> Result<Self, SandboxError> {
        validate_limits(limits)?;
        let snapshot = fs.snapshot_guard()?;
        let root = resolve(SANDBOX_ROOT, ".")?;
        let mut entries = Vec::new();
        let mut budget = StreamBudget::default();
        index_fs(fs, &root, "", 0, limits, &mut budget, &mut entries)?;
        entries.sort_by(|left, right| entry_path(left).cmp(entry_path(right)));
        Ok(Self {
            fs: Some(fs),
            snapshot: None,
            entries,
            limits,
            started: false,
            index: 0,
            current: None,
            finished: false,
            crc: Hasher::new(),
            _snapshot: Some(snapshot),
        })
    }

    /// Encode a materialised snapshot, cloning only one file at a time.
    pub fn from_snapshot(
        snapshot: &'a Snapshot,
        limits: SnapshotLimits,
    ) -> Result<Self, SandboxError> {
        let entries = index_snapshot(snapshot, limits)?;
        Ok(Self {
            fs: None,
            snapshot: Some(snapshot),
            entries,
            limits,
            started: false,
            index: 0,
            current: None,
            finished: false,
            crc: Hasher::new(),
            _snapshot: None,
        })
    }

    /// Produce the next bounded chunk, or `None` after the checksum trailer.
    pub fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, SandboxError> {
        if self.finished {
            return Ok(None);
        }
        if !self.started {
            self.started = true;
            self.crc.update(MAGIC);
            return Ok(Some(MAGIC.to_vec()));
        }

        loop {
            if let Some(current) = &mut self.current {
                if current.offset == current.bytes.len() && current.header_sent {
                    self.current = None;
                    self.index += 1;
                    continue;
                }
                let mut chunk = Vec::with_capacity(self.limits.chunk_bytes);
                if !current.header_sent {
                    write_file_header(
                        &mut chunk,
                        entry_path(&self.entries[self.index]),
                        current.bytes.len() as u64,
                        current.checksum,
                    )?;
                    current.header_sent = true;
                }
                let room = self.limits.chunk_bytes.saturating_sub(chunk.len()).max(1);
                let end = (current.offset + room).min(current.bytes.len());
                chunk.extend_from_slice(&current.bytes[current.offset..end]);
                current.offset = end;
                self.crc.update(&chunk);
                return Ok(Some(chunk));
            }

            if self.index >= self.entries.len() {
                let mut chunk = Vec::with_capacity(5);
                chunk.push(KIND_END);
                self.crc.update(&chunk);
                chunk.extend_from_slice(&self.crc.clone().finalize().to_le_bytes());
                self.finished = true;
                return Ok(Some(chunk));
            }

            let entry = &self.entries[self.index];
            match entry {
                IndexedEntry::Directory { path } => {
                    let mut chunk = Vec::new();
                    write_path_record(&mut chunk, KIND_DIRECTORY, path)?;
                    self.crc.update(&chunk);
                    self.index += 1;
                    return Ok(Some(chunk));
                }
                IndexedEntry::File { path, size, source } => {
                    if *size > self.limits.max_file_bytes {
                        return Err(SandboxError::Other(format!(
                            "snapshot: {path} exceeds file size limit {}",
                            self.limits.max_file_bytes
                        )));
                    }
                    let bytes = match (self.fs, self.snapshot) {
                        (Some(fs), None) => {
                            let resolved = resolve(SANDBOX_ROOT, path)?;
                            fs.read(&resolved)?
                        }
                        (None, Some(snapshot)) => snapshot
                            .files
                            .get(*source)
                            .ok_or_else(|| {
                                SandboxError::Other(format!(
                                    "snapshot: missing source file for {path}"
                                ))
                            })?
                            .bytes
                            .clone(),
                        _ => {
                            return Err(SandboxError::Other(
                                "snapshot: stream has no source".to_owned(),
                            ));
                        }
                    };
                    if bytes.len() as u64 != *size {
                        return Err(SandboxError::Other(format!(
                            "snapshot: {path} changed while being captured"
                        )));
                    }
                    let checksum = crc32fast::hash(&bytes);
                    self.current = Some(CurrentFile {
                        bytes,
                        offset: 0,
                        checksum,
                        header_sent: false,
                    });
                }
            }
        }
    }
}

fn entry_path(entry: &IndexedEntry) -> &str {
    match entry {
        IndexedEntry::Directory { path } | IndexedEntry::File { path, .. } => path,
    }
}

#[derive(Default)]
struct StreamBudget {
    entries: usize,
    directories: usize,
    total_bytes: u64,
}

fn index_fs(
    fs: &dyn SandboxFs,
    dir: &crate::fs::SandboxPath,
    prefix: &str,
    depth: usize,
    limits: SnapshotLimits,
    budget: &mut StreamBudget,
    entries: &mut Vec<IndexedEntry>,
) -> Result<(), SandboxError> {
    if depth > limits.max_depth {
        return Err(SandboxError::Other(format!(
            "snapshot: directory depth exceeds {}",
            limits.max_depth
        )));
    }
    for entry in fs.list(dir)? {
        let path = if prefix.is_empty() {
            entry.name.clone()
        } else {
            format!("{prefix}/{}", entry.name)
        };
        validate_path(&path, limits)?;
        budget.entries += 1;
        if budget.entries > limits.max_entries {
            return Err(SandboxError::Other(format!(
                "snapshot: entry count exceeds {}",
                limits.max_entries
            )));
        }
        if entry.is_dir {
            budget.directories += 1;
            if budget.directories > limits.max_directories {
                return Err(SandboxError::Other(format!(
                    "snapshot: directory count exceeds {}",
                    limits.max_directories
                )));
            }
            entries.push(IndexedEntry::Directory { path: path.clone() });
            let child = resolve(&dir.as_virtual(), &entry.name)?;
            index_fs(fs, &child, &path, depth + 1, limits, budget, entries)?;
        } else {
            if entry.size > limits.max_file_bytes {
                return Err(SandboxError::Other(format!(
                    "snapshot: {path} exceeds file size limit {}",
                    limits.max_file_bytes
                )));
            }
            budget.total_bytes = budget
                .total_bytes
                .checked_add(entry.size)
                .ok_or_else(|| SandboxError::Other("snapshot: byte count overflow".to_owned()))?;
            if budget.total_bytes > limits.max_total_bytes {
                return Err(SandboxError::Other(format!(
                    "snapshot: total bytes exceed {}",
                    limits.max_total_bytes
                )));
            }
            entries.push(IndexedEntry::File {
                path,
                size: entry.size,
                source: 0,
            });
        }
    }
    Ok(())
}

fn index_snapshot(
    snapshot: &Snapshot,
    limits: SnapshotLimits,
) -> Result<Vec<IndexedEntry>, SandboxError> {
    validate_limits(limits)?;
    let count = snapshot
        .files
        .len()
        .checked_add(snapshot.directories.len())
        .ok_or_else(|| SandboxError::Other("snapshot: entry count overflow".to_owned()))?;
    if count > limits.max_entries {
        return Err(SandboxError::Other(format!(
            "snapshot: entry count exceeds {}",
            limits.max_entries
        )));
    }
    if snapshot.directories.len() > limits.max_directories {
        return Err(SandboxError::Other(format!(
            "snapshot: directory count exceeds {}",
            limits.max_directories
        )));
    }
    let mut paths = BTreeSet::new();
    let mut entries = Vec::with_capacity(count);
    for path in &snapshot.directories {
        validate_path(path, limits)?;
        if !paths.insert(path.clone()) {
            return Err(SandboxError::Other(format!(
                "snapshot: duplicate path: {path}"
            )));
        }
        entries.push(IndexedEntry::Directory { path: path.clone() });
    }
    let mut total = 0u64;
    for (index, file) in snapshot.files.iter().enumerate() {
        validate_path(&file.path, limits)?;
        if !paths.insert(file.path.clone()) {
            return Err(SandboxError::Other(format!(
                "snapshot: duplicate path: {}",
                file.path
            )));
        }
        let size = file.bytes.len() as u64;
        if size > limits.max_file_bytes {
            return Err(SandboxError::Other(format!(
                "snapshot: {} exceeds file size limit {}",
                file.path, limits.max_file_bytes
            )));
        }
        total = total
            .checked_add(size)
            .ok_or_else(|| SandboxError::Other("snapshot: byte count overflow".to_owned()))?;
        if total > limits.max_total_bytes {
            return Err(SandboxError::Other(format!(
                "snapshot: total bytes exceed {}",
                limits.max_total_bytes
            )));
        }
        entries.push(IndexedEntry::File {
            path: file.path.clone(),
            size,
            source: index,
        });
    }
    entries.sort_by(|left, right| entry_path(left).cmp(entry_path(right)));
    Ok(entries)
}

fn write_path_record(output: &mut Vec<u8>, kind: u8, path: &str) -> Result<(), SandboxError> {
    let length = u32::try_from(path.len())
        .map_err(|_| SandboxError::Other("snapshot: path length exceeds u32".to_owned()))?;
    output.push(kind);
    output.extend_from_slice(&length.to_le_bytes());
    output.extend_from_slice(path.as_bytes());
    Ok(())
}

fn write_file_header(
    output: &mut Vec<u8>,
    path: &str,
    size: u64,
    checksum: u32,
) -> Result<(), SandboxError> {
    write_path_record(output, KIND_FILE, path)?;
    output.extend_from_slice(&size.to_le_bytes());
    output.extend_from_slice(&checksum.to_le_bytes());
    Ok(())
}

pub(crate) fn encode_snapshot(
    snapshot: &Snapshot,
    limits: SnapshotLimits,
) -> Result<Vec<u8>, SandboxError> {
    let mut stream = SnapshotStream::from_snapshot(snapshot, limits)?;
    let mut encoded = Vec::new();
    while let Some(chunk) = stream.next_chunk()? {
        encoded.extend_from_slice(&chunk);
    }
    Ok(encoded)
}

pub(crate) fn decode_snapshot(
    bytes: &[u8],
    limits: SnapshotLimits,
) -> Result<Snapshot, SandboxError> {
    if bytes.starts_with(LEGACY_MAGIC) {
        return decode_legacy(bytes, limits);
    }
    let mut decoder = SnapshotDecoder::new(limits)?;
    decoder.push(bytes)?;
    decoder.finish()
}

enum DecodePhase {
    Header,
    File {
        path: String,
        remaining: u64,
        expected: u32,
        crc: Hasher,
        bytes: Vec<u8>,
    },
    Done,
}

/// Incremental v2 decoder, suitable for bytes arriving from OPFS or a stream.
pub struct SnapshotDecoder {
    limits: SnapshotLimits,
    buffer: Vec<u8>,
    at: usize,
    phase: DecodePhase,
    magic_consumed: bool,
    files: Vec<SnapshotFile>,
    directories: Vec<String>,
    paths: BTreeSet<String>,
    entries: usize,
    total_bytes: u64,
    crc: Hasher,
}

impl SnapshotDecoder {
    pub fn new(limits: SnapshotLimits) -> Result<Self, SandboxError> {
        validate_limits(limits)?;
        Ok(Self {
            limits,
            buffer: Vec::new(),
            at: 0,
            phase: DecodePhase::Header,
            magic_consumed: false,
            files: Vec::new(),
            directories: Vec::new(),
            paths: BTreeSet::new(),
            entries: 0,
            total_bytes: 0,
            crc: Hasher::new(),
        })
    }

    pub fn push(&mut self, bytes: &[u8]) -> Result<(), SandboxError> {
        if matches!(self.phase, DecodePhase::Done) && !bytes.is_empty() {
            return Err(SandboxError::Other(
                "snapshot: trailing bytes after checksum".to_owned(),
            ));
        }
        self.buffer.extend_from_slice(bytes);
        self.process()?;
        if self.at > 0 {
            self.buffer.drain(..self.at);
            self.at = 0;
        }
        Ok(())
    }

    pub fn finish(mut self) -> Result<Snapshot, SandboxError> {
        self.process()?;
        if !matches!(self.phase, DecodePhase::Done) {
            return Err(SandboxError::Other(format!(
                "snapshot: truncated at byte {} of {}",
                self.at,
                self.buffer.len()
            )));
        }
        if self.at != self.buffer.len() {
            return Err(SandboxError::Other(
                "snapshot: trailing bytes after checksum".to_owned(),
            ));
        }
        self.files.sort_by(|a, b| a.path.cmp(&b.path));
        self.directories.sort();
        Ok(Snapshot {
            files: self.files,
            directories: self.directories,
        })
    }

    fn process(&mut self) -> Result<(), SandboxError> {
        if !self.magic_consumed {
            if self.buffer.len() < MAGIC.len() {
                return Ok(());
            }
            if self.take_crc(MAGIC.len())? != MAGIC {
                return Err(SandboxError::Other(
                    "snapshot: not an EDSNAP v2 stream".to_owned(),
                ));
            }
            self.magic_consumed = true;
        }
        loop {
            match &mut self.phase {
                DecodePhase::Done => return Ok(()),
                DecodePhase::File {
                    path,
                    remaining,
                    expected,
                    crc,
                    bytes,
                } => {
                    if *remaining == 0 {
                        if crc.clone().finalize() != *expected {
                            return Err(SandboxError::Other(format!(
                                "snapshot: checksum mismatch for {path}"
                            )));
                        }
                        let path = path.clone();
                        let bytes = std::mem::take(bytes);
                        self.files.push(SnapshotFile { path, bytes });
                        self.phase = DecodePhase::Header;
                        continue;
                    }
                    let available = self.buffer.len() - self.at;
                    if available == 0 {
                        return Ok(());
                    }
                    let count = available.min((*remaining).min(usize::MAX as u64) as usize);
                    let end = self.at + count;
                    let data = self.buffer[self.at..end].to_vec();
                    self.at = end;
                    self.crc.update(&data);
                    crc.update(&data);
                    bytes.extend_from_slice(&data);
                    *remaining -= count as u64;
                    continue;
                }
                DecodePhase::Header => {
                    if self.at == self.buffer.len() {
                        return Ok(());
                    }
                    let kind = self.buffer[self.at];
                    match kind {
                        KIND_END => {
                            if self.buffer.len() - self.at < 5 {
                                return Ok(());
                            }
                            self.take_crc(1)?;
                            let expected = self.take_raw(4)?;
                            let expected = u32::from_le_bytes([
                                expected[0],
                                expected[1],
                                expected[2],
                                expected[3],
                            ]);
                            if self.crc.clone().finalize() != expected {
                                return Err(SandboxError::Other(
                                    "snapshot: archive checksum mismatch".to_owned(),
                                ));
                            }
                            self.phase = DecodePhase::Done;
                            return Ok(());
                        }
                        KIND_DIRECTORY => {
                            let Some((path, consumed)) = self.peek_path_record()? else {
                                return Ok(());
                            };
                            self.take_crc(consumed)?;
                            self.record_path(path.clone())?;
                            self.directories.push(path);
                        }
                        KIND_FILE => {
                            let Some((_path, consumed)) = self.peek_path_record()? else {
                                return Ok(());
                            };
                            if self.buffer.len() - self.at < consumed + 12 {
                                return Ok(());
                            }
                            let record = self.take_crc(consumed)?;
                            let path = path_from_record(&record)?;
                            self.record_path(path.clone())?;
                            let size_bytes = self.take_crc(8)?;
                            let size = u64::from_le_bytes(
                                size_bytes.as_slice().try_into().map_err(|_| {
                                    SandboxError::Other("snapshot: invalid file length".to_owned())
                                })?,
                            );
                            let checksum_bytes = self.take_crc(4)?;
                            let checksum = u32::from_le_bytes(
                                checksum_bytes.as_slice().try_into().map_err(|_| {
                                    SandboxError::Other(
                                        "snapshot: invalid checksum field".to_owned(),
                                    )
                                })?,
                            );
                            if size > self.limits.max_file_bytes {
                                return Err(SandboxError::Other(format!(
                                    "snapshot: {path} exceeds file size limit {}",
                                    self.limits.max_file_bytes
                                )));
                            }
                            self.total_bytes =
                                self.total_bytes.checked_add(size).ok_or_else(|| {
                                    SandboxError::Other("snapshot: byte count overflow".to_owned())
                                })?;
                            if self.total_bytes > self.limits.max_total_bytes {
                                return Err(SandboxError::Other(format!(
                                    "snapshot: total bytes exceed {}",
                                    self.limits.max_total_bytes
                                )));
                            }
                            let capacity = usize::try_from(size).map_err(|_| {
                                SandboxError::Other(
                                    "snapshot: file length does not fit memory".to_owned(),
                                )
                            })?;
                            self.phase = DecodePhase::File {
                                path,
                                remaining: size,
                                expected: checksum,
                                crc: Hasher::new(),
                                bytes: Vec::with_capacity(capacity),
                            };
                        }
                        other => {
                            return Err(SandboxError::Other(format!(
                                "snapshot: unknown entry kind {other}"
                            )));
                        }
                    }
                }
            }
        }
    }

    fn record_path(&mut self, path: String) -> Result<(), SandboxError> {
        validate_path(&path, self.limits)?;
        if !self.paths.insert(path.clone()) {
            return Err(SandboxError::Other(format!(
                "snapshot: duplicate path: {path}"
            )));
        }
        self.entries += 1;
        if self.entries > self.limits.max_entries {
            return Err(SandboxError::Other(format!(
                "snapshot: entry count exceeds {}",
                self.limits.max_entries
            )));
        }
        Ok(())
    }

    fn peek_path_record(&self) -> Result<Option<(String, usize)>, SandboxError> {
        let available = self.buffer.len() - self.at;
        if available < 5 {
            return Ok(None);
        }
        let length = u32::from_le_bytes([
            self.buffer[self.at + 1],
            self.buffer[self.at + 2],
            self.buffer[self.at + 3],
            self.buffer[self.at + 4],
        ]) as usize;
        if length > self.limits.max_path_bytes {
            return Err(SandboxError::Other(format!(
                "snapshot: path exceeds {} bytes",
                self.limits.max_path_bytes
            )));
        }
        let total = 5usize
            .checked_add(length)
            .ok_or_else(|| SandboxError::Other("snapshot: length overflow".to_owned()))?;
        if available < total {
            return Ok(None);
        }
        let start = self.at + 5;
        let path = std::str::from_utf8(&self.buffer[start..start + length])
            .map_err(|_| SandboxError::Other("snapshot: path is not utf-8".to_owned()))?
            .to_owned();
        Ok(Some((path, total)))
    }

    fn take_crc(&mut self, count: usize) -> Result<Vec<u8>, SandboxError> {
        let data = self.take_raw(count)?.to_vec();
        self.crc.update(&data);
        Ok(data)
    }

    fn take_raw(&mut self, count: usize) -> Result<&[u8], SandboxError> {
        let end = self
            .at
            .checked_add(count)
            .ok_or_else(|| SandboxError::Other("snapshot: length overflow".to_owned()))?;
        if end > self.buffer.len() {
            return Err(SandboxError::Other(format!(
                "snapshot: truncated at byte {} of {}",
                self.at,
                self.buffer.len()
            )));
        }
        let data = &self.buffer[self.at..end];
        self.at = end;
        Ok(data)
    }
}

fn path_from_record(record: &[u8]) -> Result<String, SandboxError> {
    if record.len() < 5 {
        return Err(SandboxError::Other(
            "snapshot: incomplete path record".to_owned(),
        ));
    }
    std::str::from_utf8(&record[5..])
        .map(str::to_owned)
        .map_err(|_| SandboxError::Other("snapshot: path is not utf-8".to_owned()))
}

fn decode_legacy(bytes: &[u8], limits: SnapshotLimits) -> Result<Snapshot, SandboxError> {
    validate_limits(limits)?;
    let mut at = LEGACY_MAGIC.len();
    let count = read_u32(bytes, &mut at)? as usize;
    if count > limits.max_entries {
        return Err(SandboxError::Other(format!(
            "snapshot: entry count exceeds {}",
            limits.max_entries
        )));
    }
    let mut paths = BTreeSet::new();
    let mut files = Vec::with_capacity(count.min(1_000));
    let mut total = 0u64;
    for _ in 0..count {
        let path_len = read_u32(bytes, &mut at)? as usize;
        if path_len > limits.max_path_bytes {
            return Err(SandboxError::Other(format!(
                "snapshot: path exceeds {} bytes",
                limits.max_path_bytes
            )));
        }
        let path = String::from_utf8(read(bytes, &mut at, path_len)?.to_vec())
            .map_err(|_| SandboxError::Other("snapshot: path is not utf-8".to_owned()))?;
        validate_path(&path, limits)?;
        if !paths.insert(path.clone()) {
            return Err(SandboxError::Other(format!(
                "snapshot: duplicate path: {path}"
            )));
        }
        let length = read_u32(bytes, &mut at)? as u64;
        if length > limits.max_file_bytes {
            return Err(SandboxError::Other(format!(
                "snapshot: {path} exceeds file size limit {}",
                limits.max_file_bytes
            )));
        }
        total = total
            .checked_add(length)
            .ok_or_else(|| SandboxError::Other("snapshot: byte count overflow".to_owned()))?;
        if total > limits.max_total_bytes {
            return Err(SandboxError::Other(format!(
                "snapshot: total bytes exceed {}",
                limits.max_total_bytes
            )));
        }
        let size = usize::try_from(length)
            .map_err(|_| SandboxError::Other("snapshot: invalid file length".to_owned()))?;
        files.push(SnapshotFile {
            path,
            bytes: read(bytes, &mut at, size)?.to_vec(),
        });
    }
    if at != bytes.len() {
        return Err(SandboxError::Other(
            "snapshot: trailing bytes after entries".to_owned(),
        ));
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(Snapshot {
        files,
        directories: Vec::new(),
    })
}

fn read<'a>(bytes: &'a [u8], at: &mut usize, count: usize) -> Result<&'a [u8], SandboxError> {
    let end = at
        .checked_add(count)
        .ok_or_else(|| SandboxError::Other("snapshot: length overflow".to_owned()))?;
    if end > bytes.len() {
        return Err(SandboxError::Other(format!(
            "snapshot: truncated at byte {at} of {}",
            bytes.len()
        )));
    }
    let slice = &bytes[*at..end];
    *at = end;
    Ok(slice)
}

fn read_u32(bytes: &[u8], at: &mut usize) -> Result<u32, SandboxError> {
    let raw = read(bytes, at, 4)?;
    Ok(u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::tests_support::{at, memory};

    fn snapshot() -> Snapshot {
        Snapshot {
            files: vec![
                SnapshotFile {
                    path: "a.txt".to_owned(),
                    bytes: b"alpha".to_vec(),
                },
                SnapshotFile {
                    path: "deep/b.bin".to_owned(),
                    bytes: (0..=255).collect(),
                },
                SnapshotFile {
                    path: "empty.txt".to_owned(),
                    bytes: Vec::new(),
                },
            ],
            directories: vec!["deep".to_owned(), "empty".to_owned()],
        }
    }

    #[test]
    fn chunks_are_bounded_and_round_trip() {
        let original = snapshot();
        let limits = SnapshotLimits {
            chunk_bytes: 64,
            ..SnapshotLimits::default()
        };
        let mut stream = SnapshotStream::from_snapshot(&original, limits).expect("bug: stream");
        let mut decoder = SnapshotDecoder::new(limits).expect("bug: decoder");
        while let Some(chunk) = stream.next_chunk().expect("bug: chunk") {
            assert!(!chunk.is_empty(), "an empty chunk would make no progress");
            decoder.push(&chunk).expect("bug: push");
        }
        assert_eq!(decoder.finish().expect("bug: finish"), original);
    }

    #[test]
    fn one_byte_at_a_time_decodes_the_same_snapshot() {
        let original = snapshot();
        let encoded = original.encode().expect("bug: encode");
        let mut decoder = SnapshotDecoder::new(SnapshotLimits::default()).expect("bug: decoder");
        for byte in encoded {
            decoder.push(&[byte]).expect("bug: push byte");
        }
        assert_eq!(decoder.finish().expect("bug: finish"), original);
    }

    #[test]
    fn corrupt_file_and_archive_checksums_are_refused() {
        let encoded = snapshot().encode().expect("bug: encode");
        let mut file_corrupt = encoded.clone();
        let alpha = file_corrupt
            .windows(5)
            .position(|window| window == b"alpha")
            .expect("bug: alpha bytes");
        file_corrupt[alpha] ^= 1;
        assert!(Snapshot::decode(&file_corrupt).is_err());

        let mut archive_corrupt = encoded;
        archive_corrupt[0] ^= 1;
        assert!(Snapshot::decode(&archive_corrupt).is_err());
    }

    #[test]
    fn trailing_bytes_are_refused() {
        let mut encoded = snapshot().encode().expect("bug: encode");
        encoded.push(0xff);
        assert!(Snapshot::decode(&encoded).is_err());
    }

    #[test]
    fn duplicate_paths_are_refused() {
        let duplicate = Snapshot {
            files: vec![
                SnapshotFile {
                    path: "same".to_owned(),
                    bytes: b"one".to_vec(),
                },
                SnapshotFile {
                    path: "same".to_owned(),
                    bytes: b"two".to_vec(),
                },
            ],
            directories: Vec::new(),
        };
        assert!(duplicate.encode().is_err());
    }

    #[test]
    fn a_capture_stream_reads_large_files_in_bounded_chunks() {
        let (fs, _dir) = memory();
        fs.write(&at("large.bin"), &vec![7; 4096])
            .expect("bug: write");
        let limits = SnapshotLimits {
            chunk_bytes: 128,
            ..SnapshotLimits::default()
        };
        let mut stream = SnapshotStream::capture(fs.as_ref(), limits).expect("bug: stream");
        let mut count = 0;
        while let Some(chunk) = stream.next_chunk().expect("bug: chunk") {
            assert!(chunk.len() <= limits.chunk_bytes, "{}", chunk.len());
            count += 1;
        }
        assert!(count > 30, "a 4 KiB file must arrive over many chunks");
    }

    #[test]
    fn a_v1_stream_still_decodes() {
        let mut legacy = LEGACY_MAGIC.to_vec();
        legacy.extend_from_slice(&1u32.to_le_bytes());
        legacy.extend_from_slice(&5u32.to_le_bytes());
        legacy.extend_from_slice(b"a.txt");
        legacy.extend_from_slice(&3u32.to_le_bytes());
        legacy.extend_from_slice(b"one");
        let decoded = Snapshot::decode(&legacy).expect("bug: legacy decode");
        assert_eq!(decoded.files[0].path, "a.txt");
        assert!(decoded.directories.is_empty());
    }
}
