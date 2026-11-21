//! A jailed, session-scoped virtual filesystem.
//!
//! Two implementations, one trait: `MemoryFs` for the browser (an in-crate
//! sorted tree, hydrated from and flushed to OPFS by the host) and `CapFs` for
//! native targets (backed by `cap-std`, so isolation is enforced by descriptors
//! rather than by string comparison).
//!
//! Every path is resolved through [`SandboxPath`], which is the only place a
//! caller-supplied string becomes a filesystem path. That is deliberate: a
//! second resolution site would be a second place to get traversal wrong.

use std::fmt;

use sandbox_core::error::SandboxError;

/// The virtual root every sandbox is mounted at.
pub const SANDBOX_ROOT: &str = "/workspace";

/// A resolved path inside a sandbox.
///
/// Constructed only by [`resolve`], so holding one is proof the path stayed
/// inside the sandbox. Components are normalised: `.` is dropped, `..` is an
/// error rather than a silent escape.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SandboxPath {
    /// Components below the root, never empty and never containing `..`.
    segments: Vec<String>,
}

impl SandboxPath {
    /// The path relative to the sandbox root, slash-separated.
    /// The root itself renders as `.`.
    pub fn as_relative(&self) -> String {
        if self.segments.is_empty() {
            ".".to_owned()
        } else {
            self.segments.join("/")
        }
    }

    /// The absolute virtual path, always under [`SANDBOX_ROOT`].
    pub fn as_virtual(&self) -> String {
        if self.segments.is_empty() {
            SANDBOX_ROOT.to_owned()
        } else {
            format!("{SANDBOX_ROOT}/{}", self.segments.join("/"))
        }
    }

    /// The final path segment, or the root's name.
    pub fn file_name(&self) -> &str {
        self.segments.last().map_or("workspace", String::as_str)
    }
}

impl fmt::Display for SandboxPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.as_virtual())
    }
}

/// Resolve a caller-supplied path against a virtual working directory.
///
/// `cwd` is a virtual absolute path (`/workspace/notes`); `requested` may be
/// relative to it or absolute within the sandbox. Both are normalised, and any
/// attempt to leave the sandbox is an error — the same rule
/// `ProcessSandboxExecutor::resolve` applies, so callers see one vocabulary.
pub fn resolve(cwd: &str, requested: &str) -> Result<SandboxPath, SandboxError> {
    if requested.is_empty() {
        return Err(SandboxError::Other("empty path".to_owned()));
    }
    // A Windows-style prefix or a NUL byte is not a sandbox path. Rejecting
    // these by inspection keeps behaviour identical on every host.
    if requested.contains('\0') || requested.contains('\\') {
        return Err(SandboxError::Other(format!(
            "path must stay inside the sandbox: {requested}"
        )));
    }

    let base = strip_root(cwd);
    let mut segments: Vec<String> = if requested.starts_with('/') {
        Vec::new()
    } else {
        base
    };
    let incoming = strip_root(&normalise_slashes(requested));

    for component in incoming {
        match component.as_str() {
            "." => {}
            ".." => {
                // Popping past the root is an escape attempt, not a no-op.
                if segments.pop().is_none() {
                    return Err(SandboxError::Other(format!(
                        "path must stay inside the sandbox: {requested}"
                    )));
                }
            }
            _ => segments.push(component),
        }
    }

    Ok(SandboxPath { segments })
}

/// The root itself is not a component; everything under it is.
fn strip_root(path: &str) -> Vec<String> {
    let trimmed = path.strip_prefix(SANDBOX_ROOT).unwrap_or(path);
    let trimmed = trimmed.trim_start_matches('/');
    trimmed
        .split('/')
        .filter(|segment| !segment.is_empty())
        .map(str::to_owned)
        .collect()
}

fn normalise_slashes(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut last_was_slash = false;
    for ch in path.chars() {
        if ch == '/' {
            if !last_was_slash {
                out.push(ch);
            }
            last_was_slash = true;
        } else {
            out.push(ch);
            last_was_slash = false;
        }
    }
    out
}

/// A directory entry as the shell sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    /// Name only, not a path.
    pub name: String,
    /// Whether this entry is a directory.
    pub is_dir: bool,
    /// Size in bytes; `0` for directories.
    pub size: u64,
}

/// A held point-in-time lease over one workspace.
pub trait SnapshotGuard {}

/// The filesystem a sandbox operates on.
///
/// Deliberately small and synchronous: the shell dispatcher is synchronous by
/// design (it runs inside a single turn slice), and every backend can serve a
/// synchronous call. An async trait here would force `?Send` gymnastics on wasm
/// for no benefit.
pub trait SandboxFs: Send + Sync {
    /// Hold a read lease over this workspace while capturing a snapshot.
    fn snapshot_guard(&self) -> Result<Box<dyn SnapshotGuard + '_>, SandboxError>;

    /// Read a whole file.
    fn read(&self, path: &SandboxPath) -> Result<Vec<u8>, SandboxError>;

    /// Write a whole file, creating parent directories.
    fn write(&self, path: &SandboxPath, contents: &[u8]) -> Result<(), SandboxError>;

    /// Append bytes at the current end of a file, creating it if absent.
    fn append(&self, path: &SandboxPath, contents: &[u8]) -> Result<(), SandboxError>;

    /// Create a file only if absent, returning `false` when it already exists.
    fn try_create(&self, path: &SandboxPath, contents: &[u8]) -> Result<bool, SandboxError>;

    /// Create a directory only if absent, returning `false` when it already exists.
    fn try_create_dir(&self, path: &SandboxPath) -> Result<bool, SandboxError>;

    /// Create a file, failing if it already exists.
    fn create_new(&self, path: &SandboxPath, contents: &[u8]) -> Result<(), SandboxError> {
        if self.try_create(path, contents)? {
            Ok(())
        } else {
            Err(SandboxError::Other(format!(
                "file already exists: {}. Use edit_file to modify existing files.",
                path.as_relative()
            )))
        }
    }

    /// Remove a file. Directories require [`SandboxFs::remove_dir_all`].
    fn remove(&self, path: &SandboxPath) -> Result<(), SandboxError>;

    /// Remove a directory and everything under it.
    fn remove_dir_all(&self, path: &SandboxPath) -> Result<(), SandboxError>;

    /// Create a directory and its parents. Succeeds if it already exists.
    fn create_dir_all(&self, path: &SandboxPath) -> Result<(), SandboxError>;

    /// List a directory, sorted for determinism.
    fn list(&self, path: &SandboxPath) -> Result<Vec<DirEntry>, SandboxError>;

    /// Whether the path exists, without distinguishing file from directory.
    fn exists(&self, path: &SandboxPath) -> bool;

    /// Whether the path is a directory.
    fn is_dir(&self, path: &SandboxPath) -> bool;

    /// Rename or move a file within the sandbox.
    fn rename(&self, from: &SandboxPath, to: &SandboxPath) -> Result<(), SandboxError>;

    /// Copy a file within the sandbox.
    fn copy(&self, from: &SandboxPath, to: &SandboxPath) -> Result<(), SandboxError>;

    /// Make a completed file durable before returning.
    ///
    /// Native backends sync the file and its parent directory. Memory and OPFS
    /// backends have no synchronous durability operation; OPFS persistence is
    /// committed through its asynchronous adapter.
    fn commit(&self, _path: &SandboxPath) -> Result<(), SandboxError> {
        Err(SandboxError::Other(
            "this backend has no synchronous durable commit operation".to_owned(),
        ))
    }
}

#[cfg(not(target_family = "wasm"))]
pub use native::CapFs;
#[cfg(target_family = "wasm")]
mod wasm;
#[cfg(target_family = "wasm")]
pub use wasm::{DirtyState, MemoryFileMeta, MemoryFs, MemoryMetadata};

#[cfg(not(target_family = "wasm"))]
mod native {
    use super::{DirEntry, SandboxFs, SandboxPath};
    use cap_std::fs::Dir;
    use cap_std_ext::dirext::CapStdExtDirExt as _;
    use sandbox_core::error::SandboxError;
    use std::collections::BTreeMap;
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex, OnceLock, RwLock, RwLockReadGuard, RwLockWriteGuard, Weak};

    /// A sandbox rooted at a `cap-std` directory handle.
    ///
    /// Isolation is enforced by the descriptor: a relative path handed to
    /// `Dir` cannot address anything outside it, so `..` is refused by the OS
    /// rather than by a string check. [`SandboxPath`] still normalises first,
    /// so callers get one error message instead of two.
    pub struct CapFs {
        dir: Dir,
        transaction: Arc<RwLock<()>>,
    }

    struct CapSnapshotGuard<'a>(
        #[expect(dead_code, reason = "held for its lifetime")] RwLockReadGuard<'a, ()>,
    );

    impl super::SnapshotGuard for CapSnapshotGuard<'_> {}

    fn workspace_lock(root: &std::path::Path) -> Result<Arc<RwLock<()>>, SandboxError> {
        static LOCKS: OnceLock<Mutex<BTreeMap<std::path::PathBuf, Weak<RwLock<()>>>>> =
            OnceLock::new();
        let canonical = std::fs::canonicalize(root)?;
        let mut locks = LOCKS
            .get_or_init(|| Mutex::new(BTreeMap::new()))
            .lock()
            .map_err(|_| SandboxError::Other("workspace lock registry is poisoned".to_owned()))?;
        if let Some(existing) = locks.get(&canonical).and_then(Weak::upgrade) {
            return Ok(existing);
        }
        locks.retain(|_, weak| weak.strong_count() > 0);
        let lock = Arc::new(RwLock::new(()));
        locks.insert(canonical, Arc::downgrade(&lock));
        Ok(lock)
    }

    impl CapFs {
        /// The directory name a sandbox lives under, per host.
        ///
        /// Written once here so a Tauri host, an Android worker and a headless
        /// task cannot each invent their own. The caller supplies the base —
        /// `app_local_data_dir()` on Tauri, the app's files dir on Android —
        /// because resolving it needs a host handle this crate must not depend
        /// on.
        pub const WORKSPACE_DIR: &'static str = "agent_workspace";

        /// Open a sandbox rooted at `path`, creating the directory if missing.
        pub fn open(path: impl AsRef<std::path::Path>) -> Result<Self, SandboxError> {
            let path = path.as_ref();
            std::fs::create_dir_all(path)?;
            let dir = Dir::open_ambient_dir(path, cap_std::ambient_authority())?;
            let transaction = workspace_lock(path)?;
            Ok(Self { dir, transaction })
        }

        /// Open the sandbox inside a host's local data directory.
        ///
        /// `data_dir` is the host's own answer — `app_local_data_dir()?.` on
        /// Tauri — and the sandbox lives at `<data_dir>/agent_workspace`. This
        /// is the constructor a desktop or Android host should call; `open` is
        /// for a caller that already knows the exact path (tests, a CLI).
        pub fn open_in(data_dir: impl AsRef<std::path::Path>) -> Result<Self, SandboxError> {
            Self::open(data_dir.as_ref().join(Self::WORKSPACE_DIR))
        }

        fn io(&self, path: &SandboxPath) -> std::io::Result<cap_std::fs::File> {
            self.dir.open(path.as_relative())
        }

        fn read_transaction(&self) -> Result<RwLockReadGuard<'_, ()>, SandboxError> {
            self.transaction
                .read()
                .map_err(|_| SandboxError::Other("workspace lock is poisoned".to_owned()))
        }

        fn write_transaction(&self) -> Result<RwLockWriteGuard<'_, ()>, SandboxError> {
            self.transaction
                .write()
                .map_err(|_| SandboxError::Other("workspace lock is poisoned".to_owned()))
        }

        fn parent_dir(&self, relative: &str) -> std::io::Result<Dir> {
            match std::path::Path::new(relative).parent() {
                Some(parent) if !parent.as_os_str().is_empty() => self.dir.open_dir(parent),
                _ => self.dir.try_clone(),
            }
        }

        fn file_name(relative: &str) -> Result<&std::ffi::OsStr, SandboxError> {
            std::path::Path::new(relative).file_name().ok_or_else(|| {
                SandboxError::Other(format!("path has no final component: {relative}"))
            })
        }

        #[cfg(target_os = "android")]
        fn android_atomic_write<F>(&self, relative: &str, write: F) -> Result<(), SandboxError>
        where
            F: FnOnce(&mut cap_std::fs::File) -> std::io::Result<()>,
        {
            use std::sync::atomic::{AtomicU64, Ordering};

            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let destination = Self::file_name(relative)?;
            let parent = self.parent_dir(relative)?;
            let existing_permissions = match parent.metadata(destination) {
                Ok(metadata) => Some(metadata.permissions()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => return Err(SandboxError::Io(error)),
            };

            let mut last_error = None;
            for _ in 0..1_000 {
                let sequence = COUNTER.fetch_add(1, Ordering::Relaxed);
                let temp_name = format!(
                    "{}.infinity-tmp-{}-{sequence}",
                    destination.to_string_lossy(),
                    std::process::id()
                );
                let mut options = cap_std::fs::OpenOptions::new();
                options.write(true).create_new(true);
                let mut file = match parent.open_with(&temp_name, &options) {
                    Ok(file) => file,
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                        last_error = Some(error);
                        continue;
                    }
                    Err(error) => return Err(SandboxError::Io(error)),
                };
                let outcome = write(&mut file)
                    .and_then(|()| file.flush())
                    .and_then(|()| {
                        existing_permissions
                            .map_or(Ok(()), |permissions| file.set_permissions(permissions))
                    })
                    .and_then(|()| parent.rename(&temp_name, &parent, destination));
                if let Err(error) = outcome {
                    drop(file);
                    return match parent.remove_file(&temp_name) {
                        Ok(()) => Err(SandboxError::Io(error)),
                        Err(cleanup) => Err(SandboxError::Other(format!(
                            "atomic write of {relative} failed ({error}) and cleanup failed ({cleanup})"
                        ))),
                    };
                }
                return Ok(());
            }
            Err(SandboxError::Io(last_error.unwrap_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    "could not allocate a temporary file name",
                )
            })))
        }
    }

    impl SandboxFs for CapFs {
        fn snapshot_guard(&self) -> Result<Box<dyn super::SnapshotGuard + '_>, SandboxError> {
            Ok(Box::new(CapSnapshotGuard(self.read_transaction()?)))
        }

        fn read(&self, path: &SandboxPath) -> Result<Vec<u8>, SandboxError> {
            let _transaction = self.read_transaction()?;
            let mut file = self.io(path)?;
            let mut buffer = Vec::new();
            file.read_to_end(&mut buffer)?;
            Ok(buffer)
        }

        fn write(&self, path: &SandboxPath, contents: &[u8]) -> Result<(), SandboxError> {
            let _transaction = self.write_transaction()?;
            let relative = path.as_relative();
            if let Some(parent) = std::path::Path::new(&relative).parent()
                && !parent.as_os_str().is_empty()
            {
                self.dir.create_dir_all(parent)?;
            }
            #[cfg(target_os = "android")]
            self.android_atomic_write(&relative, |target| target.write_all(contents))?;
            #[cfg(not(target_os = "android"))]
            {
                let parent = self.parent_dir(&relative)?;
                parent.atomic_write(Self::file_name(&relative)?, contents)?;
            }
            Ok(())
        }

        fn append(&self, path: &SandboxPath, contents: &[u8]) -> Result<(), SandboxError> {
            let _transaction = self.write_transaction()?;
            let relative = path.as_relative();
            if let Some(parent) = std::path::Path::new(&relative).parent()
                && !parent.as_os_str().is_empty()
            {
                self.dir.create_dir_all(parent)?;
            }
            let mut options = cap_std::fs::OpenOptions::new();
            options.write(true).append(true).create(true);
            let mut file = self.dir.open_with(&relative, &options)?;
            file.write_all(contents)?;
            Ok(())
        }

        fn try_create(&self, path: &SandboxPath, contents: &[u8]) -> Result<bool, SandboxError> {
            let _transaction = self.write_transaction()?;
            let relative = path.as_relative();
            if let Some(parent) = std::path::Path::new(&relative).parent()
                && !parent.as_os_str().is_empty()
            {
                self.dir.create_dir_all(parent)?;
            }
            let mut options = cap_std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            let mut file = match self.dir.open_with(&relative, &options) {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    return Ok(false);
                }
                Err(error) => return Err(SandboxError::Io(error)),
            };
            if let Err(write_error) = file.write_all(contents).and_then(|()| file.flush()) {
                drop(file);
                return match self.dir.remove_file(&relative) {
                    Ok(()) => Err(SandboxError::Io(write_error)),
                    Err(cleanup_error) => Err(SandboxError::Other(format!(
                        "exclusive create of {relative} failed ({write_error}) and cleanup failed ({cleanup_error})"
                    ))),
                };
            }
            Ok(true)
        }

        fn try_create_dir(&self, path: &SandboxPath) -> Result<bool, SandboxError> {
            let _transaction = self.write_transaction()?;
            let relative = path.as_relative();
            if let Some(parent) = std::path::Path::new(&relative).parent()
                && !parent.as_os_str().is_empty()
            {
                self.dir.create_dir_all(parent)?;
            }
            match self.dir.create_dir(&relative) {
                Ok(()) => Ok(true),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
                Err(error) => Err(SandboxError::Io(error)),
            }
        }

        fn remove(&self, path: &SandboxPath) -> Result<(), SandboxError> {
            let _transaction = self.write_transaction()?;
            self.dir.remove_file(path.as_relative())?;
            Ok(())
        }

        fn remove_dir_all(&self, path: &SandboxPath) -> Result<(), SandboxError> {
            let _transaction = self.write_transaction()?;
            self.dir.remove_dir_all(path.as_relative())?;
            Ok(())
        }

        fn create_dir_all(&self, path: &SandboxPath) -> Result<(), SandboxError> {
            let _transaction = self.write_transaction()?;
            self.dir.create_dir_all(path.as_relative())?;
            Ok(())
        }

        fn list(&self, path: &SandboxPath) -> Result<Vec<DirEntry>, SandboxError> {
            let _transaction = self.read_transaction()?;
            let mut entries = Vec::new();
            for entry in self.dir.read_dir(path.as_relative())? {
                let entry = entry?;
                let metadata = entry.metadata()?;
                let name = entry.file_name().into_string().map_err(|name| {
                    SandboxError::Other(format!("filesystem entry is not valid UTF-8: {name:?}"))
                })?;
                entries.push(DirEntry {
                    name,
                    is_dir: metadata.is_dir(),
                    size: if metadata.is_dir() { 0 } else { metadata.len() },
                });
            }
            entries.sort_by(|a, b| a.name.cmp(&b.name));
            Ok(entries)
        }

        fn exists(&self, path: &SandboxPath) -> bool {
            let _transaction = self
                .read_transaction()
                .expect("bug: workspace lock poisoned during exists");
            self.dir.metadata(path.as_relative()).is_ok()
        }

        fn is_dir(&self, path: &SandboxPath) -> bool {
            let _transaction = self
                .read_transaction()
                .expect("bug: workspace lock poisoned during is_dir");
            self.dir
                .metadata(path.as_relative())
                .map(|m| m.is_dir())
                .unwrap_or(false)
        }

        fn rename(&self, from: &SandboxPath, to: &SandboxPath) -> Result<(), SandboxError> {
            let _transaction = self.write_transaction()?;
            self.dir
                .rename(from.as_relative(), &self.dir, to.as_relative())?;
            Ok(())
        }

        fn copy(&self, from: &SandboxPath, to: &SandboxPath) -> Result<(), SandboxError> {
            let _transaction = self.write_transaction()?;
            let relative = to.as_relative();
            if let Some(parent) = std::path::Path::new(&relative).parent()
                && !parent.as_os_str().is_empty()
            {
                self.dir.create_dir_all(parent)?;
            }
            #[cfg(target_os = "android")]
            {
                let mut source = self.io(from)?;
                self.android_atomic_write(&relative, |target| {
                    std::io::copy(&mut source, target).map(|_| ())
                })?;
            }
            #[cfg(not(target_os = "android"))]
            {
                let mut source = self.io(from)?;
                let parent = self.parent_dir(&relative)?;
                parent.atomic_replace_with(
                    Self::file_name(&relative)?,
                    |target| -> Result<(), SandboxError> {
                        std::io::copy(&mut source, target)?;
                        Ok(())
                    },
                )?;
            }
            Ok(())
        }

        fn commit(&self, path: &SandboxPath) -> Result<(), SandboxError> {
            let _transaction = self.read_transaction()?;
            let relative = path.as_relative();
            self.io(path)?.sync_all()?;
            #[cfg(unix)]
            {
                let parent = self.parent_dir(&relative)?;
                std::fs::File::from(parent.reopen_as_ownedfd()?).sync_all()?;
            }
            Ok(())
        }
    }
}

#[cfg(test)]
pub(crate) mod tests_support {
    //! One sandbox per test, torn down automatically.
    //!
    //! Shared by every command module so a test cannot accidentally write into
    //! another test's workspace — the defect a single fixed temp path would
    //! cause on a parallel test run.

    use super::{SandboxFs, SandboxPath, resolve};

    /// A fresh sandbox, and the temp dir holding it on native targets.
    /// The caller must keep the second element alive for the duration of the
    /// test; dropping it removes the directory.
    pub fn memory() -> (Box<dyn SandboxFs>, Option<tempfile::TempDir>) {
        #[cfg(target_family = "wasm")]
        {
            (Box::new(super::MemoryFs::new()), None)
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let dir = tempfile::tempdir().expect("tempdir");
            let fs = super::CapFs::open(dir.path()).expect("open sandbox");
            (Box::new(fs), Some(dir))
        }
    }

    /// Resolve a path from the sandbox root.
    pub fn at(path: &str) -> SandboxPath {
        resolve(super::SANDBOX_ROOT, path).expect("resolve")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snapshot_guard_blocks_mutations_until_released() {
        let (fs, _dir) = tests_support::memory();
        let guard = fs.snapshot_guard().expect("bug: take snapshot guard");
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            let fs = fs.as_ref();
            let path = tests_support::at("blocked.txt");
            scope.spawn(move || {
                fs.write(&path, b"written").expect("bug: guarded write");
                sender.send(()).expect("bug: report guarded write");
            });
            std::thread::sleep(std::time::Duration::from_millis(50));
            assert!(
                receiver.try_recv().is_err(),
                "a write completed while a snapshot guard was held"
            );
            drop(guard);
            receiver
                .recv_timeout(std::time::Duration::from_secs(5))
                .expect("bug: guarded write remained blocked");
        });
    }

    #[test]
    fn a_relative_path_resolves_against_the_cwd() {
        let path = resolve("/workspace/notes", "todo.txt").expect("resolve");
        assert_eq!(path.as_virtual(), "/workspace/notes/todo.txt");
    }

    #[test]
    fn an_absolute_path_is_taken_from_the_root() {
        let path = resolve("/workspace/notes", "/workspace/a/b.txt").expect("resolve");
        assert_eq!(path.as_virtual(), "/workspace/a/b.txt");
    }

    #[test]
    fn parent_traversal_out_of_the_root_is_refused() {
        for attempt in ["../x", "/workspace/../etc/passwd", "a/../../b"] {
            let outcome = resolve("/workspace", attempt);
            assert!(
                outcome.is_err(),
                "an escape attempt must be an error, not a silent clamp: {attempt}"
            );
        }
    }

    #[test]
    fn leading_and_trailing_spaces_are_preserved() {
        let (fs, _dir) = tests_support::memory();
        let path = resolve("/workspace", " note .txt ").expect("resolve spaced");
        assert_eq!(path.as_virtual(), "/workspace/ note .txt ");
        fs.write(&path, b"spaced").expect("write spaced");
        assert_eq!(
            fs.read(&path).expect("read spaced"),
            b"spaced",
            "a spaced filename must round trip exactly"
        );
    }

    #[test]
    fn a_windows_path_or_nul_byte_is_refused() {
        for attempt in [r"C:\windows\system32", "notes\0/x"] {
            assert!(resolve("/workspace", attempt).is_err(), "{attempt}");
        }
    }

    #[test]
    fn a_single_dot_inside_the_root_stays_put() {
        let path = resolve("/workspace/a/b", "../c").expect("resolve");
        assert_eq!(path.as_virtual(), "/workspace/a/c");
    }

    #[test]
    fn the_root_itself_is_addressable() {
        assert_eq!(
            resolve("/workspace", ".").expect("resolve").as_relative(),
            "."
        );
        assert_eq!(
            resolve("/workspace", "/workspace")
                .expect("resolve")
                .as_virtual(),
            SANDBOX_ROOT
        );
    }

    #[test]
    fn open_in_places_the_sandbox_under_agent_workspace() {
        let dir = tempfile::tempdir().expect("tempdir");
        let fs = CapFs::open_in(dir.path()).expect("open_in");
        use crate::fs::tests_support::at;
        fs.write(&at("a.txt"), b"x").expect("write");
        assert!(dir.path().join("agent_workspace").join("a.txt").exists());
    }
}
