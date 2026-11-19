use std::path::{Path, PathBuf};

use async_trait::async_trait;
use rap_protocol::ThreadId;

use crate::error::SandboxError;
use crate::types::{ChangedFile, RepoState, SandboxMode};

/// A spawned command with its child process handle.
///
/// Native only: `tokio::process::Child` does not exist on
/// `wasm32-unknown-unknown` (see the `native` feature).
#[cfg(feature = "native")]
pub struct SpawnedCommand {
    pub child: tokio::process::Child,
}

/// Context passed to backends and [`ModeProvider`]s during `clone_repo` so
/// they can set up the repository and build a [`RepoState`].
pub struct CloneContext<'a> {
    /// The group_id (thread id) initializing the repo.
    pub group_id: &'a ThreadId<str>,
    /// The path (or remote URI) as originally requested by the caller,
    /// before any backend resolution. Providers that use their own root
    /// markers should walk up from here (and return the root they find via
    /// [`ModeInit::repo_root`]).
    pub requested_path: &'a str,
    /// The bookmark name for this sandbox (`sandbox-<group_id>`).
    pub bookmark: &'a str,
    /// Base bookmark to resolve against (e.g. `sandbox-<id>`) when the caller
    /// passed a `base_thread_id`; `None` means base off the current tip.
    pub base_bookmark: Option<&'a str>,
}

/// Result of a [`ModeProvider`] claiming a repo during `clone_repo`.
pub struct ModeInit {
    /// The mode to store in the repo's [`RepoState`].
    pub mode: SandboxMode,
    /// The repository root as resolved by the provider (canonicalized).
    /// The server stores this as the repo's `remote_uri` instead of the
    /// backend's jj/git-based resolution, and notes the detected root in the
    /// response if the requested path was nested inside it.
    pub repo_root: PathBuf,
    /// Human-facing message returned from `clone_repo`.
    pub message: String,
    /// If `true`, the server eagerly calls `create_sandbox` right after
    /// `clone_repo` (e.g. to front-load expensive setup).
    pub precreate: bool,
}

/// Extension point for sandbox modes.
///
/// Providers are registered on a backend (see the local backend's
/// `with_provider`) and are consulted for all mode-specific behavior. The
/// built-in Jujutsu and Git modes are themselves implemented as providers
/// registered by default, so external providers are fully symmetric with
/// them. The core server treats every non-[`SandboxMode::Direct`] mode as
/// opaque and delegates here, so mode-specific concepts never leak into the
/// core crate.
#[async_trait]
pub trait ModeProvider: Send + Sync {
    /// Whether this provider handles the given mode. Used to route all
    /// per-sandbox operations to the right provider.
    fn handles(&self, mode: &SandboxMode) -> bool;

    /// Inspect the repo during `clone_repo`; return `Some(..)` to claim it,
    /// or `None` to let later-registered providers try. Providers are
    /// consulted in registration order (externally-registered providers
    /// first, then jj, then git).
    ///
    /// `repo_path` is the repository as set up by the backend (the resolved
    /// local root, or a local mirror of a remote); the originally requested
    /// path is available as [`CloneContext::requested_path`].
    async fn detect(
        &self,
        repo_path: &Path,
        ctx: &CloneContext<'_>,
    ) -> Result<Option<ModeInit>, SandboxError>;

    /// Create (or otherwise materialize) the sandbox working directory for a
    /// [`RepoState`] in this provider's mode.
    async fn create_sandbox(&self, state: &RepoState) -> Result<PathBuf, SandboxError>;

    /// Refresh a cached sandbox directory before it is reused (e.g. `jj
    /// workspace update-stale`).
    async fn refresh_sandbox(
        &self,
        _sandbox_dir: &Path,
        _state: &RepoState,
    ) -> Result<(), SandboxError> {
        Ok(())
    }

    /// Record a change description on the sandbox before an operation runs
    /// (e.g. `jj describe`). Providers that apply descriptions at push time
    /// can keep the default no-op.
    async fn describe(
        &self,
        _sandbox_dir: &Path,
        _state: &RepoState,
        _description: &str,
    ) -> Result<(), SandboxError> {
        Ok(())
    }

    /// Detect whether the sandbox's target (e.g. its bookmark) was moved
    /// externally since the last push. Returns a human-facing warning to
    /// prepend to the tool result, or `None`.
    async fn detect_external_change(
        &self,
        _sandbox_dir: &Path,
        _state: &RepoState,
    ) -> Option<String> {
        None
    }

    /// Push the sandbox working copy back to its source.
    async fn push_sandbox(
        &self,
        sandbox_dir: &Path,
        state: &RepoState,
        description: Option<&str>,
    ) -> Result<(), SandboxError>;

    /// Squash the changes from `from_bookmark` into the sandbox, including
    /// any push needed to make the result visible at the sandbox's bookmark.
    async fn squash(
        &self,
        sandbox_dir: &Path,
        state: &RepoState,
        from_bookmark: &str,
    ) -> Result<(), SandboxError>;

    /// Compute the set of changed files for the diff view.
    async fn diff_files(
        &self,
        sandbox_dir: &Path,
        state: &RepoState,
    ) -> Result<Vec<ChangedFile>, SandboxError>;

    /// Permanently clean up the sandbox.
    async fn cleanup(&self, sandbox_dir: &Path, state: &RepoState) -> Result<(), SandboxError>;

    /// Extra writable paths to grant when spawning commands in this sandbox.
    fn extra_writable_paths(&self, _sandbox_dir: &Path) -> Vec<PathBuf> {
        Vec::new()
    }

    /// Best-effort SYNCHRONOUS cleanup, used from `Drop` where no async runtime
    /// is available.
    fn cleanup_blocking(&self, _sandbox_dir: &Path, _state: &RepoState) {}
}

/// Trait for the sandbox backend.
/// Handles creating sandboxes (temp dirs managed by the mode's
/// [`ModeProvider`], e.g. jj workspaces or git worktrees) and managing the
/// remote (local path vs s3).
#[async_trait]
pub trait SandboxBackend: Send + Sync {
    /// Spin up a sandbox temp dir with a jj clone pointing at the remote,
    /// checked out to the given working copy commit.
    async fn create_sandbox(&self, state: &RepoState) -> Result<PathBuf, SandboxError>;

    /// Spawn a command inside the sandbox directory, returning the child process.
    /// stdout and stderr MUST be piped so the caller can stream output.
    ///
    /// `argv` is the raw argument vector: `argv[0]` is the program name and
    /// `argv[1..]` are its arguments.  No shell wrapping is performed.
    ///
    /// `extra_writable` grants write access to additional paths beyond the
    /// sandbox directory (e.g. the original repo for `git push`).
    ///
    /// `sandbox_writable` controls whether the sandbox directory itself is
    /// writable. Set to `false` for Direct mode where no file writes are allowed.
    ///
    /// Native only: browser sandboxes execute commands through their own
    /// executor rather than an OS child process (see the `native` feature).
    ///
    /// Defaults to an error. A backend that cannot spawn processes — a
    /// browser sandbox, or an embedded one that runs commands in-process —
    /// reports that through [`Self::supports_spawn`] and leaves this
    /// unimplemented, rather than being forced to write a method that cannot
    /// work. Cargo feature unification means `native` can be switched on by a
    /// sibling crate in the same workspace, so "does not implement this" must
    /// be a valid state even when the feature is enabled.
    #[cfg(feature = "native")]
    async fn spawn_command(
        &self,
        _sandbox_dir: &Path,
        _argv: &[&str],
        _extra_writable: &[&Path],
        _sandbox_writable: bool,
    ) -> Result<SpawnedCommand, SandboxError> {
        Err(SandboxError::Other(
            "this backend cannot spawn processes".to_owned(),
        ))
    }

    /// Whether [`Self::spawn_command`] can succeed.
    ///
    /// Callers must consult this before invoking a tool that needs a child
    /// process, so the absence of a capability is a stated fact rather than a
    /// failure discovered mid-command. A backend that returns `false` must not
    /// be behind an `execute_command` route.
    ///
    /// Not feature-gated: a caller has to be able to ask the question on every
    /// target, and gating it would put this behind a `cfg` whose meaning
    /// differs between the defining crate and a dependent one.
    fn supports_spawn(&self) -> bool {
        true
    }

    /// Whether [`Self::push_sandbox`] can publish anything.
    ///
    /// A backend with no repository — one operating directly on the workspace
    /// — returns `false`, and a write route then skips the push instead of
    /// failing a successful edit on a step with nothing to do.
    fn publishes_on_push(&self) -> bool {
        true
    }

    /// Push the updated working copy from the sandbox back to the remote.
    /// `description` is an optional commit message; when `None` the backend
    /// uses a default like `sandbox-{group_id}`.
    async fn push_sandbox(
        &self,
        sandbox_dir: &Path,
        group_id: &ThreadId<str>,
        description: Option<&str>,
    ) -> Result<(), SandboxError>;

    /// Clean up the sandbox temp dir.
    async fn cleanup_sandbox(&self, sandbox_dir: &Path) -> Result<(), SandboxError>;

    /// Read a file from inside a sandbox, for the RAP `read_file` tool.
    ///
    /// Defaults to `tokio::fs`, which is what a backend with a real host
    /// directory uses. A backend whose filesystem is not a host directory — a
    /// memory filesystem in a browser, or a capability-scoped one — overrides
    /// this so the tool works without one.
    ///
    /// Without the seam, the RAP file tools were a function of *having a host
    /// path* rather than of the backend, so a backend could implement every
    /// method faithfully and still fail `read_file`.
    #[cfg(feature = "native")]
    async fn read_file(&self, sandbox_dir: &Path, path: &str) -> Result<Vec<u8>, SandboxError> {
        tokio::fs::read(sandbox_dir.join(path))
            .await
            .map_err(SandboxError::Io)
    }

    /// Required when `native` is off: a portable backend supplies its own.
    #[cfg(not(feature = "native"))]
    async fn read_file(&self, _sandbox_dir: &Path, _path: &str) -> Result<Vec<u8>, SandboxError> {
        Err(SandboxError::Other(
            "this backend must implement read_file".to_owned(),
        ))
    }

    /// Write a file inside a sandbox, for `create_file` and `edit_file`.
    /// See [`Self::read_file`] for why this is a method rather than an inline
    /// `tokio::fs` call.
    #[cfg(feature = "native")]
    async fn write_file(
        &self,
        sandbox_dir: &Path,
        path: &str,
        contents: &[u8],
    ) -> Result<(), SandboxError> {
        let target = sandbox_dir.join(path);
        if let Some(parent) = target.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(SandboxError::Io)?;
        }
        tokio::fs::write(&target, contents)
            .await
            .map_err(SandboxError::Io)
    }

    /// Required when `native` is off, for the same reason as `read_file`.
    #[cfg(not(feature = "native"))]
    async fn write_file(
        &self,
        _sandbox_dir: &Path,
        _path: &str,
        _contents: &[u8],
    ) -> Result<(), SandboxError> {
        Err(SandboxError::Other(
            "this backend must implement write_file".to_owned(),
        ))
    }

    /// Whether the sandbox is a real host directory.
    ///
    /// The write routes canonicalise a path to catch a symlink that escapes the
    /// sandbox. A backend whose filesystem is not a host directory has nothing
    /// to canonicalise — it refuses escapes in its own resolver — so this says
    /// so rather than leaving the guard to fail with `ENOENT`.
    fn requires_host_directory(&self) -> bool {
        true
    }

    /// Whether this backend's `grep` shells out to `ripgrep`.
    ///
    /// `false` when [`Self::grep`] is overridden — a route then must not
    /// refuse to run because `rg` is absent from a machine that was never
    /// going to use it.
    fn requires_ripgrep(&self) -> bool {
        true
    }

    /// Create a file, failing if it already exists, atomically.
    ///
    /// This is the `O_CREAT | O_EXCL` guarantee: the existence test and the
    /// creation are one operation, so two concurrent creates cannot both win,
    /// and a symlink planted between them is not followed. An
    /// `exists()`-then-`write()` pair is a TOCTOU race (CWE-367).
    ///
    /// `path` is the *already validated* sandbox-relative path, not the raw
    /// argument, so the file that was checked is the file that is created.
    #[cfg(feature = "native")]
    async fn create_file(
        &self,
        sandbox_dir: &Path,
        path: &str,
        contents: &[u8],
    ) -> Result<(), SandboxError> {
        use tokio::io::AsyncWriteExt as _;

        let target = sandbox_dir.join(path);
        if let Some(parent) = target.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(SandboxError::Io)?;
        }

        // `create_new` is `O_CREAT|O_EXCL`: it fails if the final component
        // exists in any form, including a dangling symlink, without following
        // it. That is why this is not an `exists()` check.
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
            .await
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::AlreadyExists {
                    SandboxError::Other(format!(
                        "file already exists: {path}. Use edit_file to modify existing files."
                    ))
                } else {
                    SandboxError::Io(error)
                }
            })?;
        file.write_all(contents).await.map_err(SandboxError::Io)?;
        file.flush().await.map_err(SandboxError::Io)
    }

    /// Required when `native` is off; see [`Self::read_file`].
    #[cfg(not(feature = "native"))]
    async fn create_file(
        &self,
        _sandbox_dir: &Path,
        _path: &str,
        _contents: &[u8],
    ) -> Result<(), SandboxError> {
        Err(SandboxError::Other(
            "this backend must implement create_file".to_owned(),
        ))
    }

    /// Whether a file exists inside a sandbox.
    #[cfg(feature = "native")]
    async fn file_exists(&self, sandbox_dir: &Path, path: &str) -> bool {
        tokio::fs::metadata(sandbox_dir.join(path)).await.is_ok()
    }

    #[cfg(not(feature = "native"))]
    async fn file_exists(&self, _sandbox_dir: &Path, _path: &str) -> bool {
        false
    }

    /// Search a sandbox, returning `path:line: text` per match.
    ///
    /// Defaults to `ripgrep` on `PATH`, which a host-directory backend can
    /// rely on. A backend that cannot spawn a process overrides this rather
    /// than shipping a `grep` that always fails.
    #[cfg(feature = "native")]
    async fn grep(
        &self,
        sandbox_dir: &Path,
        pattern: &str,
        path: &str,
        include: Option<&str>,
    ) -> Result<String, SandboxError> {
        let target = sandbox_dir.join(path);
        let mut command = tokio::process::Command::new("rg");
        command
            .arg("--line-number")
            .arg("--no-heading")
            .arg("--max-columns")
            .arg("1000")
            .arg(pattern)
            .arg(&target);
        if let Some(include) = include {
            command.arg("--glob").arg(format!("*{include}*"));
        }
        let output = command.output().await.map_err(SandboxError::Io)?;
        // Exit code 1 from `rg` means "no matches", not a failure.
        if output.status.code() == Some(1) {
            return Ok(String::new());
        }
        if !output.status.success() {
            return Err(SandboxError::CommandError(
                String::from_utf8_lossy(&output.stderr).into_owned(),
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// Required when `native` is off, for the same reason as `read_file`.
    #[cfg(not(feature = "native"))]
    async fn grep(
        &self,
        _sandbox_dir: &Path,
        _pattern: &str,
        _path: &str,
        _include: Option<&str>,
    ) -> Result<String, SandboxError> {
        Err(SandboxError::Other(
            "this backend must implement grep".to_owned(),
        ))
    }

    /// Permanently clean up a sandbox associated with the given group_id.
    ///
    /// Called when a thread is closed — the sandbox is no longer needed.
    /// On the local backend this runs `jj workspace forget` and deletes the
    /// cached directory. On the remote backend this is a no-op since sandboxes
    /// are ephemeral temp dirs cleaned up after each invocation.
    async fn cleanup_sandbox_permanently(
        &self,
        _group_id: &ThreadId<str>,
    ) -> Result<(), SandboxError> {
        Ok(())
    }

    /// Called on `clone_repo`: the single entry point for repository setup
    /// and mode detection.
    ///
    /// The backend first sets up the repository from
    /// [`CloneContext::requested_path`] (e.g. the local backend resolves and
    /// canonicalizes the repo root; the remote backend mirrors the git URL
    /// onto shared storage), then consults its [`ModeProvider`]s in order and
    /// returns the first claim. [`ModeInit::repo_root`] becomes the repo's
    /// `remote_uri`. Returns `Ok(None)` when no provider claims the repo.
    async fn detect_mode(&self, ctx: &CloneContext<'_>) -> Result<Option<ModeInit>, SandboxError>;

    /// Called on `open_sandbox_direct`: resolve the repository root for
    /// Direct mode, which operates on the original directory and bypasses
    /// mode providers. Returns the root to store as the repo's `remote_uri`.
    async fn init_direct(&self, _repo: &str) -> Result<String, SandboxError> {
        Err(SandboxError::Other(
            "Direct mode is not supported by this backend".to_owned(),
        ))
    }

    /// Record a change description on the sandbox before an operation runs.
    async fn describe_sandbox(
        &self,
        _sandbox_dir: &Path,
        _state: &RepoState,
        _description: &str,
    ) -> Result<(), SandboxError> {
        Ok(())
    }

    /// Detect whether the sandbox's target was moved externally since the
    /// last push. Returns a human-facing warning, or `None`.
    async fn detect_external_change(
        &self,
        _sandbox_dir: &Path,
        _state: &RepoState,
    ) -> Option<String> {
        None
    }

    /// Squash `from_bookmark` into the sandbox via the mode's provider.
    async fn squash_sandbox(
        &self,
        _sandbox_dir: &Path,
        _state: &RepoState,
        _from_bookmark: &str,
    ) -> Result<(), SandboxError> {
        Err(SandboxError::Other(
            "squash is not supported by this backend".to_owned(),
        ))
    }

    /// Compute changed files for the sandbox diff via the mode's provider.
    async fn diff_files(
        &self,
        _sandbox_dir: &Path,
        _state: &RepoState,
    ) -> Result<Vec<ChangedFile>, SandboxError> {
        Ok(Vec::new())
    }
}
