//! Snapshotting a sandbox, so a host can persist it across a reload.
//!
//! The browser's working copy lives in memory (see `fs::MemoryFs`), so it is
//! lost when the worker stops unless something writes it out. OPFS is the usual
//! destination, but the read and write are asynchronous and [`SandboxFs`] is
//! deliberately synchronous.
//!
//! The split is therefore:
//!
//! | Half | Where | Why there |
//! |---|---|---|
//! | capture → [`Snapshot`] | this module, synchronous | walks the tree the shell already sees |
//! | [`Snapshot`] → restore | `fs::MemoryFs::restore`, synchronous | replaces the tree in one step |
//! | bytes ↔ OPFS | the host | the only part that must be async |
//!
//! Keeping the serialisation here means the format is one definition, testable
//! on every target, and the host's async code has nothing to get wrong beyond
//! "move these bytes".

use sandbox_core::error::SandboxError;

use crate::fs::{SANDBOX_ROOT, SandboxFs, resolve};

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
}

impl Snapshot {
    /// Walk a sandbox and collect every file.
    ///
    /// Directories are implied by their files' paths, so an empty directory is
    /// not preserved — a difference worth knowing, and the reason the docs say
    /// "the file tree" rather than "the filesystem".
    pub fn capture(fs: &dyn SandboxFs) -> Result<Self, SandboxError> {
        let root = resolve(SANDBOX_ROOT, ".")?;
        let mut files = Vec::new();
        walk(fs, &root, "", &mut files)?;
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(Self { files })
    }

    /// The number of files captured.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// Whether the snapshot holds no files.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Encode to bytes for the host to hand to OPFS.
    ///
    /// The format is a length-prefixed binary stream rather than JSON: file
    /// contents are arbitrary bytes, and base64 in JSON would inflate a
    /// workspace by a third for no benefit.
    ///
    /// ```text
    /// "EDSNAP1\0"                       magic + version
    /// u32 count
    /// repeat: u32 path_len, path, u32 bytes_len, bytes
    /// ```
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&(self.files.len() as u32).to_le_bytes());
        for file in &self.files {
            let path = file.path.as_bytes();
            out.extend_from_slice(&(path.len() as u32).to_le_bytes());
            out.extend_from_slice(path);
            out.extend_from_slice(&(file.bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(&file.bytes);
        }
        out
    }

    /// Decode what [`Snapshot::encode`] produced.
    ///
    /// A truncated or foreign buffer is an error, never a partial restore: half
    /// a workspace is worse than none, because the person would see their files
    /// and not know some were missing.
    pub fn decode(bytes: &[u8]) -> Result<Self, SandboxError> {
        let mut reader = Reader { bytes, at: 0 };
        if reader.take(MAGIC.len())? != MAGIC {
            return Err(SandboxError::Other(
                "snapshot: not an EDSNAP v1 stream".to_owned(),
            ));
        }
        let count = reader.u32()? as usize;
        let mut files = Vec::with_capacity(count.min(1_000));
        for _ in 0..count {
            let path_len = reader.u32()? as usize;
            let path = String::from_utf8(reader.take(path_len)?.to_vec())
                .map_err(|_| SandboxError::Other("snapshot: path is not utf-8".to_owned()))?;
            let bytes_len = reader.u32()? as usize;
            let bytes = reader.take(bytes_len)?.to_vec();
            files.push(SnapshotFile { path, bytes });
        }
        Ok(Self { files })
    }
}

/// Magic header. Bumping the trailing digit is the format change.
const MAGIC: &[u8] = b"EDSNAP1\0";

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], SandboxError> {
        let end = self
            .at
            .checked_add(count)
            .ok_or_else(|| SandboxError::Other("snapshot: length overflow".to_owned()))?;
        if end > self.bytes.len() {
            return Err(SandboxError::Other(format!(
                "snapshot: truncated at byte {} of {}",
                self.at,
                self.bytes.len()
            )));
        }
        let slice = &self.bytes[self.at..end];
        self.at = end;
        Ok(slice)
    }

    fn u32(&mut self) -> Result<u32, SandboxError> {
        let raw = self.take(4)?;
        Ok(u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]))
    }
}

fn walk(
    fs: &dyn SandboxFs,
    dir: &crate::fs::SandboxPath,
    prefix: &str,
    out: &mut Vec<SnapshotFile>,
) -> Result<(), SandboxError> {
    for entry in fs.list(dir)? {
        let child = resolve(&dir.as_virtual(), &entry.name)?;
        let path = if prefix.is_empty() {
            entry.name.clone()
        } else {
            format!("{prefix}/{}", entry.name)
        };
        if entry.is_dir {
            walk(fs, &child, &path, out)?;
        } else {
            out.push(SnapshotFile {
                path,
                bytes: fs.read(&child)?,
            });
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
        fs.write(&at("a.txt"), b"one").expect("write");
        fs.write(&at("nested/b.bin"), &[0u8, 1, 255])
            .expect("write");

        let snapshot = Snapshot::capture(fs.as_ref()).expect("capture");
        assert_eq!(snapshot.len(), 2);
        assert_eq!(snapshot.files[0].path, "a.txt");
        assert_eq!(snapshot.files[0].bytes, b"one");
        assert_eq!(snapshot.files[1].path, "nested/b.bin");
        assert_eq!(snapshot.files[1].bytes, vec![0u8, 1, 255]);
    }

    #[test]
    fn an_empty_sandbox_produces_an_empty_snapshot() {
        let (fs, _dir) = memory();
        assert!(Snapshot::capture(fs.as_ref()).expect("capture").is_empty());
    }

    #[test]
    fn encode_then_decode_round_trips_exactly() {
        let (fs, _dir) = memory();
        fs.write(&at("a.txt"), b"one").expect("write");
        fs.write(&at("deep/c.bin"), &[9u8, 8, 7, 0]).expect("write");

        let original = Snapshot::capture(fs.as_ref()).expect("capture");
        let decoded = Snapshot::decode(&original.encode()).expect("decode");
        assert_eq!(decoded, original);
    }

    #[test]
    fn a_foreign_buffer_is_refused() {
        assert!(Snapshot::decode(b"not a snapshot").is_err());
    }

    #[test]
    fn a_truncated_buffer_is_refused_rather_than_partially_restored() {
        let (fs, _dir) = memory();
        fs.write(&at("a.txt"), b"payload").expect("write");
        let encoded = Snapshot::capture(fs.as_ref()).expect("capture").encode();
        let truncated = &encoded[..encoded.len() - 3];
        assert!(
            Snapshot::decode(truncated).is_err(),
            "half a workspace must not decode as a whole one"
        );
    }

    #[test]
    fn the_paths_in_a_snapshot_are_relative_and_contain_no_traversal() {
        let (fs, _dir) = memory();
        fs.write(&at("a/b/c.txt"), b"x").expect("write");
        let snapshot = Snapshot::capture(fs.as_ref()).expect("capture");
        for file in &snapshot.files {
            assert!(!file.path.starts_with('/'), "{}", file.path);
            assert!(!file.path.contains(".."), "{}", file.path);
        }
    }
}
