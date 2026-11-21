//! Snapshotting a sandbox, so a host can persist it across a reload.
//!
//! Capturing through [`SnapshotStream`] reads one file at a time and yields
//! bounded chunks. [`Snapshot`] remains the materialised form for callers that
//! explicitly need the whole tree.

use sandbox_core::error::SandboxError;

use crate::fs::{SANDBOX_ROOT, SandboxFs, resolve};

pub mod codec;

pub use codec::{SnapshotDecoder, SnapshotStream};

/// Resource bounds applied while capturing, encoding, decoding, or restoring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SnapshotLimits {
    pub max_entries: usize,
    pub max_directories: usize,
    pub max_depth: usize,
    pub max_path_bytes: usize,
    pub max_file_bytes: u64,
    pub max_total_bytes: u64,
    pub chunk_bytes: usize,
}

impl Default for SnapshotLimits {
    fn default() -> Self {
        Self {
            max_entries: 10_000,
            max_directories: 1_000,
            max_depth: 64,
            max_path_bytes: 4_096,
            max_file_bytes: 32 * 1024 * 1024,
            max_total_bytes: 128 * 1024 * 1024,
            chunk_bytes: 64 * 1024,
        }
    }
}

/// One file in a snapshot: its path relative to the sandbox root, and its bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotFile {
    /// Path relative to [`SANDBOX_ROOT`], never absolute and never containing
    /// `..` — a snapshot that could address outside the sandbox would be a way
    /// to write anywhere on the next restore.
    pub path: String,
    /// The file's contents, verbatim.
    pub bytes: Vec<u8>,
}

/// A whole sandbox, as data a host can persist and read back.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// Every regular file, sorted by path for a stable byte-for-byte result.
    pub files: Vec<SnapshotFile>,
    /// Empty directories cannot be inferred from file paths.
    pub directories: Vec<String>,
}

impl Snapshot {
    /// Walk a sandbox and collect every file with default resource limits.
    pub fn capture(fs: &dyn SandboxFs) -> Result<Self, SandboxError> {
        Self::capture_with_limits(fs, SnapshotLimits::default())
    }

    /// Walk a sandbox and collect every file and directory with explicit limits.
    pub fn capture_with_limits(
        fs: &dyn SandboxFs,
        limits: SnapshotLimits,
    ) -> Result<Self, SandboxError> {
        validate_limits(limits)?;
        let _snapshot = fs.snapshot_guard()?;
        let root = resolve(SANDBOX_ROOT, ".")?;
        let mut budget = CaptureBudget::default();
        let mut files = Vec::new();
        let mut directories = Vec::new();
        walk(
            fs,
            &root,
            "",
            0,
            limits,
            &mut budget,
            &mut files,
            &mut directories,
        )?;
        files.sort_by(|a, b| a.path.cmp(&b.path));
        directories.sort();
        Ok(Self { files, directories })
    }

    /// The number of files captured.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// The number of directories captured, including empty directories.
    pub fn directory_len(&self) -> usize {
        self.directories.len()
    }

    /// Whether the snapshot holds no files or directories.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.directories.is_empty()
    }

    /// Encode with the default resource limits.
    pub fn encode(&self) -> Result<Vec<u8>, SandboxError> {
        codec::encode_snapshot(self, SnapshotLimits::default())
    }

    /// Encode with explicit resource limits.
    pub fn encode_with_limits(&self, limits: SnapshotLimits) -> Result<Vec<u8>, SandboxError> {
        codec::encode_snapshot(self, limits)
    }

    /// Decode a v2 stream, or a valid legacy v1 stream.
    pub fn decode(bytes: &[u8]) -> Result<Self, SandboxError> {
        Self::decode_with_limits(bytes, SnapshotLimits::default())
    }

    /// Decode with explicit resource limits.
    pub fn decode_with_limits(bytes: &[u8], limits: SnapshotLimits) -> Result<Self, SandboxError> {
        codec::decode_snapshot(bytes, limits)
    }
}

pub(crate) fn validate_limits(limits: SnapshotLimits) -> Result<(), SandboxError> {
    if limits.max_entries == 0
        || limits.max_depth == 0
        || limits.max_path_bytes == 0
        || limits.max_file_bytes == 0
        || limits.max_total_bytes == 0
        || limits.chunk_bytes == 0
    {
        return Err(SandboxError::Other(
            "snapshot: all resource limits must be greater than zero".to_owned(),
        ));
    }
    Ok(())
}

pub(crate) fn validate_path(path: &str, limits: SnapshotLimits) -> Result<(), SandboxError> {
    if path.is_empty() {
        return Err(SandboxError::Other("snapshot: empty path".to_owned()));
    }
    if path.len() > limits.max_path_bytes {
        return Err(SandboxError::Other(format!(
            "snapshot: path exceeds {} bytes",
            limits.max_path_bytes
        )));
    }
    if path.starts_with('/') || path.contains('\\') || path.contains('\0') {
        return Err(SandboxError::Other(format!(
            "snapshot: invalid path: {path:?}"
        )));
    }
    let components: Vec<&str> = path.split('/').collect();
    if components.len() > limits.max_depth {
        return Err(SandboxError::Other(format!(
            "snapshot: path exceeds depth {}: {path}",
            limits.max_depth
        )));
    }
    if components
        .iter()
        .any(|component| component.is_empty() || *component == "." || *component == "..")
    {
        return Err(SandboxError::Other(format!(
            "snapshot: non-canonical path: {path}"
        )));
    }
    Ok(())
}

#[derive(Default)]
struct CaptureBudget {
    entries: usize,
    directories: usize,
    total_bytes: u64,
}

#[expect(
    clippy::too_many_arguments,
    reason = "the recursive walk threads limits, budget, and both output collections"
)]
fn walk(
    fs: &dyn SandboxFs,
    dir: &crate::fs::SandboxPath,
    prefix: &str,
    depth: usize,
    limits: SnapshotLimits,
    budget: &mut CaptureBudget,
    files: &mut Vec<SnapshotFile>,
    directories: &mut Vec<String>,
) -> Result<(), SandboxError> {
    if depth > limits.max_depth {
        return Err(SandboxError::Other(format!(
            "snapshot: directory depth exceeds {}",
            limits.max_depth
        )));
    }
    for entry in fs.list(dir)? {
        let child = resolve(&dir.as_virtual(), &entry.name)?;
        let path = if prefix.is_empty() {
            entry.name.clone()
        } else {
            format!("{prefix}/{}", entry.name)
        };
        validate_path(&path, limits)?;
        budget.entries = budget
            .entries
            .checked_add(1)
            .ok_or_else(|| SandboxError::Other("snapshot: entry count overflow".to_owned()))?;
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
            directories.push(path.clone());
            walk(
                fs,
                &child,
                &path,
                depth + 1,
                limits,
                budget,
                files,
                directories,
            )?;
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
            let bytes = fs.read(&child)?;
            if bytes.len() as u64 != entry.size {
                return Err(SandboxError::Other(format!(
                    "snapshot: {path} changed while being captured"
                )));
            }
            files.push(SnapshotFile { path, bytes });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::tests_support::{at, memory};

    #[test]
    fn a_capture_holds_every_file_with_its_bytes() {
        let (fs, _dir) = memory();
        fs.write(&at("a.txt"), b"one").expect("bug: write a");
        fs.write(&at("nested/b.bin"), &[0u8, 1, 255])
            .expect("bug: write nested");

        let snapshot = Snapshot::capture(fs.as_ref()).expect("bug: capture");
        assert_eq!(snapshot.len(), 2);
        assert_eq!(snapshot.directory_len(), 1);
        assert_eq!(snapshot.files[0].path, "a.txt");
        assert_eq!(snapshot.files[0].bytes, b"one");
        assert_eq!(snapshot.files[1].path, "nested/b.bin");
        assert_eq!(snapshot.files[1].bytes, vec![0u8, 1, 255]);
    }

    #[test]
    fn an_empty_sandbox_produces_an_empty_snapshot() {
        let (fs, _dir) = memory();
        assert!(
            Snapshot::capture(fs.as_ref())
                .expect("bug: capture empty")
                .is_empty()
        );
    }

    #[test]
    fn an_empty_directory_is_preserved() {
        let (fs, _dir) = memory();
        fs.create_dir_all(&at("empty/deep")).expect("bug: mkdir");
        let snapshot = Snapshot::capture(fs.as_ref()).expect("bug: capture");
        assert_eq!(snapshot.directories, ["empty", "empty/deep"]);
    }

    #[test]
    fn encode_then_decode_round_trips_exactly() {
        let (fs, _dir) = memory();
        fs.write(&at("a.txt"), b"one").expect("bug: write a");
        fs.write(&at("deep/c.bin"), &[9u8, 8, 7, 0])
            .expect("bug: write c");

        let original = Snapshot::capture(fs.as_ref()).expect("bug: capture");
        let encoded = original.encode().expect("bug: encode");
        let decoded = Snapshot::decode(&encoded).expect("bug: decode");
        assert_eq!(decoded, original);
    }

    #[test]
    fn a_foreign_buffer_is_refused() {
        assert!(Snapshot::decode(b"not a snapshot").is_err());
    }

    #[test]
    fn a_truncated_buffer_is_refused_rather_than_partially_restored() {
        let (fs, _dir) = memory();
        fs.write(&at("a.txt"), b"payload").expect("bug: write");
        let encoded = Snapshot::capture(fs.as_ref())
            .expect("bug: capture")
            .encode()
            .expect("bug: encode");
        let truncated = &encoded[..encoded.len() - 3];
        assert!(
            Snapshot::decode(truncated).is_err(),
            "half a workspace must not decode as a whole one"
        );
    }

    #[test]
    fn the_paths_in_a_snapshot_are_relative_and_contain_no_traversal() {
        let (fs, _dir) = memory();
        fs.write(&at("a/b/c.txt"), b"x").expect("bug: write");
        let snapshot = Snapshot::capture(fs.as_ref()).expect("bug: capture");
        for file in &snapshot.files {
            assert!(!file.path.starts_with('/'), "{}", file.path);
            assert!(!file.path.contains(".."), "{}", file.path);
        }
    }

    #[test]
    fn capture_stops_when_the_total_byte_budget_is_exceeded() {
        let (fs, _dir) = memory();
        fs.write(&at("large.bin"), &[1; 32]).expect("bug: write");
        let limits = SnapshotLimits {
            max_total_bytes: 16,
            ..SnapshotLimits::default()
        };
        let error = Snapshot::capture_with_limits(fs.as_ref(), limits)
            .expect_err("bug: oversized capture unexpectedly succeeded");
        assert!(error.to_string().contains("total bytes"), "{error}");
    }
}
