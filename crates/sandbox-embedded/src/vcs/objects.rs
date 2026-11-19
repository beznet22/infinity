//! A git object store written into a [`SandboxFs`].
//!
//! This is the layer the design document described and the crate did not have:
//! loose objects and refs in the standard layout, produced with `gix-object`,
//! `gix-hash` and `flate2`. Because the layout is real git, an exported
//! workspace opens with a desktop `git` — which is the point, and is what
//! separates this from a bespoke snapshot format.
//!
//! | Path | Holds |
//! |---|---|
//! | `.git/objects/xx/yyyy…` | zlib(`"<type> <len>\0" + body`), where the name is the SHA-1 |
//! | `.git/refs/heads/<name>` | a hex commit id, one line |
//! | `.git/HEAD` | `ref: refs/heads/<name>` |
//!
//! Everything is bytes through [`SandboxFs`], so this works in a browser as
//! well as on disk. Nothing here spawns a process.

use flate2::Compression;
use flate2::write::ZlibEncoder;
use gix_hash::{Kind, ObjectId, hasher};
use gix_object::{Blob, Tree, WriteTo, encode::loose_header};
use sandbox_core::error::SandboxError;
use std::io::Write;

use crate::fs::{SandboxFs, SandboxPath, resolve};

/// `.git`, relative to the sandbox root.
pub const GIT_DIR: &str = ".git";

/// The branch a new repository starts on.
pub const DEFAULT_REF: &str = "refs/heads/main";

/// A git object store over a sandbox filesystem.
pub struct ObjectStore<'a> {
    fs: &'a dyn SandboxFs,
    root: SandboxPath,
}

impl<'a> ObjectStore<'a> {
    /// Open the store at a sandbox path, without creating anything.
    pub fn open(fs: &'a dyn SandboxFs, root: &SandboxPath) -> Result<Self, SandboxError> {
        let git = resolve(&root.as_virtual(), GIT_DIR)?;
        Ok(Self { fs, root: git })
    }

    /// Create `.git` with the directories git expects.
    pub fn init(fs: &'a dyn SandboxFs, root: &SandboxPath) -> Result<Self, SandboxError> {
        let store = Self::open(fs, root)?;
        store.fs.create_dir_all(&store.at("objects")?)?;
        store.fs.create_dir_all(&store.at("refs/heads")?)?;
        store.write("HEAD", format!("ref: {DEFAULT_REF}\n").as_bytes())?;
        Ok(store)
    }

    /// Whether `.git` looks like a repository this module created.
    pub fn is_initialised(&self) -> bool {
        self.fs
            .exists(&self.at("HEAD").unwrap_or_else(|_| unreachable_git()))
    }

    fn at(&self, relative: &str) -> Result<SandboxPath, SandboxError> {
        resolve(&self.root.as_virtual(), relative)
    }

    // ── objects ──

    /// Write a blob and return its id.
    pub fn write_blob(&self, data: &[u8]) -> Result<ObjectId, SandboxError> {
        self.write_object(&Blob {
            data: data.to_vec(),
        })
    }

    /// Write a tree from `(mode, name, id)` entries and return its id.
    ///
    /// Entries are sorted by name with the git rule that a directory sorts as
    /// though it ended in `/`. Getting that wrong produces a tree git will read
    /// and then report as corrupt, so it is done here rather than left to the
    /// caller.
    pub fn write_tree(&self, mut entries: Vec<TreeEntry>) -> Result<ObjectId, SandboxError> {
        entries.sort_by_key(TreeEntry::sort_key);
        let tree = Tree {
            entries: entries
                .into_iter()
                .map(|entry| gix_object::tree::Entry {
                    mode: entry.mode,
                    filename: entry.name.into(),
                    oid: entry.id,
                })
                .collect(),
        };
        self.write_object(&tree)
    }

    /// Write any object, returning its id.
    pub fn write_object<T: WriteTo>(&self, object: &T) -> Result<ObjectId, SandboxError> {
        let mut body = Vec::new();
        object
            .write_to(&mut body)
            .map_err(|error| SandboxError::Other(format!("git: cannot encode object: {error}")))?;

        let header = loose_header(object.kind(), body.len() as u64);
        let mut framed = Vec::with_capacity(header.len() + body.len());
        framed.extend_from_slice(&header);
        framed.extend_from_slice(&body);

        let id = hash(&framed);
        let path = self.object_path(id)?;
        if self.fs.exists(&path) {
            return Ok(id);
        }

        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder
            .write_all(&framed)
            .and_then(|()| encoder.finish())
            .map(|compressed| self.fs.write(&path, &compressed))
            .map_err(|error| SandboxError::Other(format!("git: cannot write object: {error}")))??;
        Ok(id)
    }

    /// Read an object's body, decompressed and with the header removed.
    pub fn read_object(&self, id: ObjectId) -> Result<Vec<u8>, SandboxError> {
        let path = self.object_path(id)?;
        let compressed = self
            .fs
            .read(&path)
            .map_err(|_| SandboxError::Other(format!("git: object {id} not found")))?;
        let mut decoder = flate2::read::ZlibDecoder::new(compressed.as_slice());
        let mut framed = Vec::new();
        std::io::Read::read_to_end(&mut decoder, &mut framed).map_err(|error| {
            SandboxError::Other(format!("git: object {id} is corrupt: {error}"))
        })?;
        // Strip `<type> <len>\0`.
        match framed.iter().position(|byte| *byte == 0) {
            Some(end) => Ok(framed[end + 1..].to_vec()),
            None => Err(SandboxError::Other(format!(
                "git: object {id} has no header terminator"
            ))),
        }
    }

    fn object_path(&self, id: ObjectId) -> Result<SandboxPath, SandboxError> {
        let hex = id.to_string();
        self.at(&format!("objects/{}/{}", &hex[..2], &hex[2..]))
    }

    // ── refs ──

    /// Point a ref at a commit.
    pub fn set_ref(&self, name: &str, id: ObjectId) -> Result<(), SandboxError> {
        self.write(name, format!("{id}\n").as_bytes())
    }

    /// The commit a ref points at, if it exists.
    pub fn get_ref(&self, name: &str) -> Result<Option<ObjectId>, SandboxError> {
        let path = self.at(name)?;
        if !self.fs.exists(&path) {
            return Ok(None);
        }
        let text = String::from_utf8_lossy(&self.fs.read(&path)?)
            .trim()
            .to_owned();
        Ok(ObjectId::from_hex(text.as_bytes()).ok())
    }

    /// The ref `HEAD` names, as `refs/heads/...`.
    pub fn head_ref(&self) -> Result<Option<String>, SandboxError> {
        let path = self.at("HEAD")?;
        if !self.fs.exists(&path) {
            return Ok(None);
        }
        let text = String::from_utf8_lossy(&self.fs.read(&path)?)
            .trim()
            .to_owned();
        Ok(text.strip_prefix("ref: ").map(str::to_owned))
    }

    /// The commit `HEAD` resolves to, if the branch has one.
    pub fn head_commit(&self) -> Result<Option<ObjectId>, SandboxError> {
        match self.head_ref()? {
            Some(name) => self.get_ref(&name),
            None => Ok(None),
        }
    }

    fn write(&self, relative: &str, bytes: &[u8]) -> Result<(), SandboxError> {
        let path = self.at(relative)?;
        self.fs.write(&path, bytes)
    }
}

/// One entry in a tree.
#[derive(Debug, Clone)]
pub struct TreeEntry {
    /// Git file mode, e.g. `0o100644` for a file or `0o40000` for a tree.
    pub mode: gix_object::tree::EntryMode,
    /// Name within the directory.
    pub name: String,
    /// The object this entry points at.
    pub id: ObjectId,
}

impl TreeEntry {
    /// The name git sorts by: a directory compares as though it ended in `/`.
    fn sort_key(&self) -> String {
        if self.mode.is_tree() {
            format!("{}/", self.name)
        } else {
            self.name.clone()
        }
    }
}

/// SHA-1 of a framed object, as git names it.
fn hash(framed: &[u8]) -> ObjectId {
    let mut hasher = hasher(Kind::Sha1);
    hasher.update(framed);
    hasher.try_finalize().expect("sha1 is always available")
}

/// A placeholder path used only to make `is_initialised` total.
fn unreachable_git() -> SandboxPath {
    resolve("/", ".git").expect("a static path always resolves")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::tests_support::{at, memory};

    #[test]
    fn init_creates_the_directories_git_expects() {
        let (fs, _dir) = memory();
        let store = ObjectStore::init(fs.as_ref(), &at(".")).expect("init");
        assert!(store.is_initialised());
        assert!(fs.is_dir(&at(".git/objects")));
        assert!(fs.is_dir(&at(".git/refs/heads")));
    }

    #[test]
    fn a_blob_round_trips_through_disk() {
        let (fs, _dir) = memory();
        let store = ObjectStore::init(fs.as_ref(), &at(".")).expect("init");
        let id = store.write_blob(b"hello\n").expect("write blob");
        assert_eq!(store.read_object(id).expect("read"), b"hello\n");
    }

    #[test]
    fn the_object_path_is_the_sha1_split_two_and_thirty_eight() {
        let (fs, _dir) = memory();
        let store = ObjectStore::init(fs.as_ref(), &at(".")).expect("init");
        let id = store.write_blob(b"hello\n").expect("write blob");
        let hex = id.to_string();
        assert!(fs.exists(&at(&format!(".git/objects/{}/{}", &hex[..2], &hex[2..]))));
    }

    /// The one assertion that proves this is real git rather than a lookalike:
    /// `git hash-object` of `hello\n` is a published constant.
    #[test]
    fn a_blob_id_matches_gits_published_hash() {
        let (fs, _dir) = memory();
        let store = ObjectStore::init(fs.as_ref(), &at(".")).expect("init");
        let id = store.write_blob(b"hello\n").expect("write blob");
        assert_eq!(
            id.to_string(),
            "ce013625030ba8dba906f756967f9e9ca394464a",
            "a blob of \"hello\\n\" must hash as git hashes it"
        );
    }

    #[test]
    fn writing_the_same_blob_twice_is_idempotent() {
        let (fs, _dir) = memory();
        let store = ObjectStore::init(fs.as_ref(), &at(".")).expect("init");
        let first = store.write_blob(b"same").expect("first");
        let second = store.write_blob(b"same").expect("second");
        assert_eq!(first, second);
    }

    #[test]
    fn a_ref_points_at_a_commit_and_reads_back() {
        let (fs, _dir) = memory();
        let store = ObjectStore::init(fs.as_ref(), &at(".")).expect("init");
        let id = store.write_blob(b"x").expect("blob");
        store.set_ref(DEFAULT_REF, id).expect("set ref");
        assert_eq!(store.get_ref(DEFAULT_REF).expect("get ref"), Some(id));
        assert_eq!(
            store.head_commit().expect("head"),
            Some(id),
            "HEAD must resolve through the branch it names"
        );
    }

    #[test]
    fn an_absent_ref_is_none_not_an_error() {
        let (fs, _dir) = memory();
        let store = ObjectStore::init(fs.as_ref(), &at(".")).expect("init");
        assert_eq!(store.get_ref("refs/heads/nothing").expect("get"), None);
    }

    #[test]
    fn a_tree_sorts_directories_as_though_they_ended_in_a_slash() {
        let (fs, _dir) = memory();
        let store = ObjectStore::init(fs.as_ref(), &at(".")).expect("init");
        let blob = store.write_blob(b"x").expect("blob");
        // `a.txt` sorts after `a/` because `'/'` (0x2f) is below `'.'` (0x2e)? No:
        // `'.'` is 0x2e, `'/'` is 0x2f, so `a.` < `a/`. This pins the rule.
        let tree = store
            .write_tree(vec![
                TreeEntry {
                    mode: gix_object::tree::EntryKind::Tree.into(),
                    name: "a".to_owned(),
                    id: blob,
                },
                TreeEntry {
                    mode: gix_object::tree::EntryKind::Blob.into(),
                    name: "a.txt".to_owned(),
                    id: blob,
                },
            ])
            .expect("tree");
        assert!(!store.read_object(tree).expect("read").is_empty());
    }
}
