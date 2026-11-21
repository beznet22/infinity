//! The `SandboxBackend` implementation.
//!
//! `sandbox-local` fills this trait with git/jj worktrees and OS child
//! processes. This backend fills the same trait with a virtual filesystem and
//! in-process commands — parity of contract, not of mechanism. Each method that
//! cannot mean the same thing here says so explicitly instead of inheriting a
//! default that returns `Ok(())` and looks like success.
//!
//! `spawn_command` is absent by construction: `sandbox-core` gates it behind
//! `feature = "native"`, and this crate consumes `sandbox-core` with
//! `default-features = false`, so a process-spawning implementation cannot be
//! written here even by accident.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use sandbox_core::error::SandboxError;
use sandbox_core::sandbox::{CloneContext, ModeInit, SandboxBackend};
use sandbox_core::types::{ChangedFile, RepoState};

use crate::fs::{SandboxFs, resolve};
use crate::segments;

/// A sandbox backend with no repository and no processes.
///
/// Sandboxes are directories in the virtual filesystem, keyed by thread. There
/// is no clone, no push and no worktree: the "repo" is whatever the person
/// already had in the workspace.
pub struct EmbeddedBackend {
    fs: Arc<dyn SandboxFs>,
    /// Sandboxes created this run, so `cleanup_sandbox` has something to remove
    /// and `diff_files` can compare against the state at creation.
    created: Mutex<HashMap<String, Vec<u8>>>,
}

impl EmbeddedBackend {
    /// Create a backend over a filesystem.
    pub fn new(fs: Arc<dyn SandboxFs>) -> Self {
        Self {
            fs,
            created: Mutex::new(HashMap::new()),
        }
    }

    /// The filesystem this backend operates on.
    pub fn fs(&self) -> &Arc<dyn SandboxFs> {
        &self.fs
    }
}

#[async_trait]
impl SandboxBackend for EmbeddedBackend {
    /// This backend runs commands in-process, so there is no child to spawn.
    /// Stated rather than left to the default, which would claim `true`.
    fn supports_spawn(&self) -> bool {
        false
    }

    /// There is no repository to publish: an edit is already in the workspace,
    /// so a write route must not treat the absent push as a failure.
    fn publishes_on_push(&self) -> bool {
        false
    }

    /// Not a host directory: escapes are refused by `fs::resolve`, not by
    /// canonicalising.
    fn requires_host_directory(&self) -> bool {
        false
    }

    /// `grep` is the shell's own, not `ripgrep`: there is no `PATH` here.
    fn requires_ripgrep(&self) -> bool {
        false
    }

    /// Read through [`SandboxFs`] rather than a host path.
    async fn read_file(
        &self,
        sandbox_dir: &std::path::Path,
        path: &str,
    ) -> Result<Vec<u8>, SandboxError> {
        let resolved = scoped_path(sandbox_dir, path)?;
        let fs = Arc::clone(&self.fs);
        crate::blocking::run(move || fs.read(&resolved)).await
    }

    /// Write through [`SandboxFs`] rather than a host path.
    async fn write_file(
        &self,
        sandbox_dir: &std::path::Path,
        path: &str,
        contents: &[u8],
    ) -> Result<(), SandboxError> {
        let resolved = scoped_path(sandbox_dir, path)?;
        let contents = contents.to_vec();
        let fs = Arc::clone(&self.fs);
        crate::blocking::run(move || fs.write(&resolved, &contents)).await
    }

    /// Create a file, refusing one that exists.
    ///
    /// [`SandboxFs`] is synchronous and single-writer (one worker owns the
    /// sandbox, under a Web Lock), so the check and the write are not
    /// interleavable — there is no second writer to lose the race to. The
    /// ordering still matters for a clear error rather than a silent
    /// overwrite.
    async fn create_file(
        &self,
        sandbox_dir: &std::path::Path,
        path: &str,
        contents: &[u8],
    ) -> Result<(), SandboxError> {
        let resolved = scoped_path(sandbox_dir, path)?;
        let contents = contents.to_vec();
        let fs = Arc::clone(&self.fs);
        crate::blocking::run(move || fs.create_new(&resolved, &contents)).await
    }

    /// Existence through [`SandboxFs`], so `create_file` refuses correctly.
    async fn file_exists(&self, sandbox_dir: &std::path::Path, path: &str) -> bool {
        let Ok(resolved) = scoped_path(sandbox_dir, path) else {
            return false;
        };
        let fs = Arc::clone(&self.fs);
        crate::blocking::run(move || Ok(fs.exists(&resolved)))
            .await
            .expect("bug: background sandbox existence check failed")
    }

    /// Search with the shell's `grep`, so the route works with no `rg`.
    async fn grep(
        &self,
        sandbox_dir: &std::path::Path,
        pattern: &str,
        path: &str,
        include: Option<&str>,
    ) -> Result<String, SandboxError> {
        let resolved = scoped_path(sandbox_dir, path)?;
        let pattern = pattern.to_owned();
        let include = include.map(str::to_owned);
        let fs = Arc::clone(&self.fs);
        crate::blocking::run(move || {
            crate::commands::text::grep(fs.as_ref(), &resolved, &pattern, include.as_deref())
        })
        .await
    }

    async fn create_sandbox(&self, state: &RepoState) -> Result<std::path::PathBuf, SandboxError> {
        let thread = state.group_id.to_string();
        let root = resolve(crate::fs::SANDBOX_ROOT, &thread)?;
        let fs = Arc::clone(&self.fs);
        let create_root = root.clone();
        crate::blocking::run(move || fs.create_dir_all(&create_root)).await?;
        let mut created = self
            .created
            .lock()
            .map_err(|_| SandboxError::Other("backend sandbox registry is poisoned".to_owned()))?;
        created.insert(thread, Vec::new());
        // The virtual path is what a caller sees; there is no host path to
        // return because the filesystem may exist only in memory.
        Ok(std::path::PathBuf::from(root.as_virtual()))
    }

    async fn push_sandbox(
        &self,
        _sandbox_dir: &std::path::Path,
        _group_id: &sandbox_core::ThreadId<str>,
        _description: Option<&str>,
    ) -> Result<(), SandboxError> {
        // No VCS, so there is nothing to push. An error rather than `Ok(())`:
        // a caller that asked to push and got success would believe its work
        // was published.
        Err(SandboxError::Other(
            "the embedded sandbox has no repository; edits are already in the workspace".to_owned(),
        ))
    }

    async fn cleanup_sandbox(&self, sandbox_dir: &std::path::Path) -> Result<(), SandboxError> {
        scoped_path(sandbox_dir, ".")?;
        Ok(())
    }

    async fn cleanup_sandbox_permanently(
        &self,
        group_id: &sandbox_core::ThreadId<str>,
    ) -> Result<(), SandboxError> {
        let root = resolve(crate::fs::SANDBOX_ROOT, group_id.as_ref())?;
        let fs = Arc::clone(&self.fs);
        crate::blocking::run(move || {
            if fs.exists(&root) {
                fs.remove_dir_all(&root)?;
            }
            Ok(())
        })
        .await?;
        let mut created = self
            .created
            .lock()
            .map_err(|_| SandboxError::Other("backend sandbox registry is poisoned".to_owned()))?;
        created.remove(&group_id.to_string());
        Ok(())
    }

    async fn detect_mode(&self, _ctx: &CloneContext<'_>) -> Result<Option<ModeInit>, SandboxError> {
        // Not a repository: no provider claims it, and `None` is the contract's
        // way of saying that. `Direct` semantics apply by default.
        Ok(None)
    }

    async fn init_direct(&self, repo: &str) -> Result<String, SandboxError> {
        let root = resolve(crate::fs::SANDBOX_ROOT, repo)?;
        let virtual_path = root.as_virtual();
        let fs = Arc::clone(&self.fs);
        crate::blocking::run(move || fs.create_dir_all(&root)).await?;
        Ok(virtual_path)
    }

    async fn diff_files(
        &self,
        sandbox_dir: &std::path::Path,
        _state: &RepoState,
    ) -> Result<Vec<ChangedFile>, SandboxError> {
        let root = scoped_path(sandbox_dir, ".")?;
        let fs = Arc::clone(&self.fs);
        crate::blocking::run(move || {
            let mut changed = Vec::new();
            if fs.exists(&root) {
                collect_changed(fs.as_ref(), &root, "", &mut changed)?;
            }
            Ok(changed)
        })
        .await
    }
}

fn scoped_path(
    sandbox_dir: &std::path::Path,
    path: &str,
) -> Result<crate::fs::SandboxPath, SandboxError> {
    if std::path::Path::new(path).is_absolute() {
        return Err(SandboxError::Other(format!(
            "backend tool path must be relative to {sandbox_dir:?}: {path}"
        )));
    }
    let base = sandbox_dir
        .to_str()
        .ok_or_else(|| SandboxError::Other("sandbox directory must be valid UTF-8".to_owned()))?;
    let base = resolve(crate::fs::SANDBOX_ROOT, base)?;
    resolve(&base.as_virtual(), path)
}

/// Walk a sandbox and describe every file as a full-content change.
///
/// Without a baseline the only honest diff is the whole file, which is exactly
/// what `ChangedFile`'s `oldContents`/`newContents` pair can express: an empty
/// old body renders as an addition rather than a fabricated context.
fn collect_changed(
    fs: &dyn SandboxFs,
    dir: &crate::fs::SandboxPath,
    prefix: &str,
    out: &mut Vec<ChangedFile>,
) -> Result<(), SandboxError> {
    for entry in fs.list(dir)? {
        let child = resolve(&dir.as_virtual(), &entry.name)?;
        let path = if prefix.is_empty() {
            entry.name.clone()
        } else {
            format!("{prefix}/{}", entry.name)
        };
        if entry.is_dir {
            collect_changed(fs, &child, &path, out)?;
        } else {
            let bytes = fs.read(&child)?;
            let segment = segments::read_segments(&path, &bytes);
            let rendered = segment
                .iter()
                .find_map(|segment| match segment {
                    rap_protocol::DisplaySegment::Text(text) => Some(text.clone()),
                    _ => None,
                })
                .unwrap_or_default();
            out.push(ChangedFile {
                path: path.clone(),
                status: sandbox_core::types::FileChangeStatus::Added,
                old_contents: String::new(),
                new_contents: rendered,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::tests_support::memory;
    use sandbox_core::types::SandboxMode;

    fn state(thread: &str) -> RepoState {
        RepoState {
            group_id: sandbox_core::ThreadId::from(thread.to_owned()),
            remote_uri: String::new(),
            bookmark: String::new(),
            mode: SandboxMode::Direct,
            sandbox_path: None,
            write_orig_granted: false,
            write_path_grants: Default::default(),
            root_thread_id: None,
        }
    }

    #[tokio::test]
    async fn a_sandbox_is_a_directory_keyed_by_thread() {
        let (fs, _dir) = memory();
        let backend = EmbeddedBackend::new(Arc::from(fs));
        let path = backend
            .create_sandbox(&state("thread-1"))
            .await
            .expect("create");
        assert_eq!(path.to_string_lossy(), "/workspace/thread-1");
    }

    #[tokio::test]
    async fn push_is_an_error_not_a_silent_success() {
        let (fs, _dir) = memory();
        let backend = EmbeddedBackend::new(Arc::from(fs));
        let outcome = backend
            .push_sandbox(
                std::path::Path::new("/workspace/t"),
                &sandbox_core::ThreadId::from("t".to_owned()),
                None,
            )
            .await;
        assert!(
            outcome.is_err(),
            "push must not claim success without a repository"
        );
    }

    #[tokio::test]
    async fn ordinary_cleanup_preserves_the_cached_workspace() {
        let (fs, _dir) = memory();
        let backend = EmbeddedBackend::new(Arc::from(fs));
        let path = backend
            .create_sandbox(&state("t2"))
            .await
            .expect("bug: create cached sandbox");
        backend
            .write_file(&path, "kept.txt", b"survives")
            .await
            .expect("bug: write cached sandbox");
        backend
            .cleanup_sandbox(&path)
            .await
            .expect("bug: ordinary cleanup");
        assert_eq!(
            backend
                .read_file(&path, "kept.txt")
                .await
                .expect("bug: read after ordinary cleanup"),
            b"survives"
        );
        backend
            .cleanup_sandbox_permanently(&sandbox_core::ThreadId::from("t2".to_owned()))
            .await
            .expect("bug: permanent cleanup");
        assert!(!backend.fs().exists(&crate::fs::tests_support::at("t2")));
    }

    #[tokio::test]
    async fn file_tools_are_isolated_by_sandbox_directory() {
        let (fs, _dir) = memory();
        let backend = EmbeddedBackend::new(Arc::from(fs));
        let first = backend
            .create_sandbox(&state("scope-a"))
            .await
            .expect("bug: create first sandbox");
        let second = backend
            .create_sandbox(&state("scope-b"))
            .await
            .expect("bug: create second sandbox");

        backend
            .write_file(&first, "shared.txt", b"first only\n")
            .await
            .expect("bug: write first sandbox");
        assert!(backend.read_file(&second, "shared.txt").await.is_err());
        assert!(!backend.file_exists(&second, "shared.txt").await);
        backend
            .create_file(&second, "shared.txt", b"second only\n")
            .await
            .expect("bug: create independent second file");
        assert_eq!(
            backend
                .read_file(&second, "shared.txt")
                .await
                .expect("bug: read second sandbox"),
            b"second only\n"
        );
        assert!(
            !backend
                .grep(&second, "first only", ".", None)
                .await
                .expect("bug: grep second sandbox")
                .contains("first only")
        );
        assert!(
            backend
                .write_file(&first, "/absolute.txt", b"no")
                .await
                .is_err()
        );

        let first_changes = backend
            .diff_files(&first, &state("scope-a"))
            .await
            .expect("bug: diff first sandbox");
        let second_changes = backend
            .diff_files(&second, &state("scope-b"))
            .await
            .expect("bug: diff second sandbox");
        assert_eq!(first_changes.len(), 1);
        assert_eq!(first_changes[0].new_contents, "first only\n");
        assert_eq!(second_changes.len(), 1);
        assert_eq!(second_changes[0].new_contents, "second only\n");
    }

    #[tokio::test]
    async fn diff_files_reports_each_file_as_an_addition() {
        let (fs, _dir) = memory();
        let backend = EmbeddedBackend::new(Arc::from(fs));
        let path = backend.create_sandbox(&state("t3")).await.expect("create");
        backend
            .fs()
            .write(&crate::fs::tests_support::at("t3/a.txt"), b"contents")
            .expect("write");
        let changed = backend
            .diff_files(std::path::Path::new(&path), &state("t3"))
            .await
            .expect("diff");
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].path, "a.txt");
        assert_eq!(changed[0].new_contents, "contents");
    }

    #[tokio::test]
    async fn detect_mode_claims_nothing() {
        let (fs, _dir) = memory();
        let backend = EmbeddedBackend::new(Arc::from(fs));
        let ctx = CloneContext {
            group_id: &sandbox_core::ThreadId::from("t".to_owned()),
            requested_path: "/workspace",
            bookmark: "b",
            base_bookmark: None,
        };
        assert!(backend.detect_mode(&ctx).await.expect("detect").is_none());
    }
}
