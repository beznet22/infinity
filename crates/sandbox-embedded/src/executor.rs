//! The `SandboxExecutor` implementation.
//!
//! This is the trait `infinity-host`'s `HostCtx` is parameterised over, and the
//! one the fork's Android archetype demonstrates with
//! `ProcessSandboxExecutor`. The point of implementing it here is that a host
//! can swap the process executor for this one and keep every call site.
//!
//! The trait's `Send + Sync` bounds are cfg-split by `sandbox-core`: native gets
//! them, wasm does not (its futures are `!Send`). The `cfg_attr` on the
//! `async_trait` attribute is what satisfies both.

use std::sync::Arc;

use async_trait::async_trait;
use sandbox_core::error::SandboxError;
use sandbox_core::executor::{ExecOutput, ExecRequest, SandboxExecutor};

use crate::dispatch::Shell;
use crate::fs::{SandboxFs, resolve};

/// A sandbox executor backed by the embedded shell.
pub struct EmbeddedExecutor {
    fs: Arc<dyn SandboxFs>,
    cwd: String,
}

impl EmbeddedExecutor {
    /// Create an executor over a filesystem, rooted at its sandbox root.
    pub fn new(fs: Arc<dyn SandboxFs>) -> Self {
        Self::with_cwd(fs, crate::fs::SANDBOX_ROOT)
    }

    /// Create an executor rooted at a scoped workspace directory.
    pub fn with_cwd(fs: Arc<dyn SandboxFs>, cwd: impl Into<String>) -> Self {
        Self {
            fs,
            cwd: cwd.into(),
        }
    }

    /// Run a command line in a fresh shell.
    pub fn shell(&self) -> Shell<'_> {
        Shell::with_cwd(self.fs.as_ref(), self.cwd.clone())
    }

    /// The filesystem this executor operates on.
    pub fn fs(&self) -> &Arc<dyn SandboxFs> {
        &self.fs
    }

    /// Read a file as display segments, so a host can attach them to a tool
    /// result.
    ///
    /// `DisplaySegment::{Image, Diff}` are what a person sees; a tool that
    /// returns only `Text` is a tool that renders a diff as flat text. This is
    /// the producer half of that path — the host calls it when it builds its
    /// `ToolOutput`, and a renderer on the other side is what makes it visible.
    pub fn read_segments(
        &self,
        path: &str,
    ) -> Result<Vec<rap_protocol::DisplaySegment>, SandboxError> {
        let resolved = resolve(&self.cwd, path)?;
        crate::segments::render_file(self.fs.as_ref(), &resolved)
    }

    /// The diff a file write would produce, or `None` when nothing changed.
    ///
    /// This is the edit path: read before, write, and hand the caller a
    /// `DisplaySegment::Diff` rather than making it construct one.
    pub fn write_segments(
        &self,
        path: &str,
        contents: &[u8],
    ) -> Result<Vec<rap_protocol::DisplaySegment>, SandboxError> {
        let resolved = resolve(&self.cwd, path)?;
        let before = match self.fs.read(&resolved) {
            Ok(bytes) => Some(bytes),
            Err(SandboxError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        self.fs.write(&resolved, contents)?;
        if before
            .as_deref()
            .is_some_and(|bytes| std::str::from_utf8(bytes).is_err())
            || std::str::from_utf8(contents).is_err()
        {
            return Ok(crate::segments::read_segments(
                &resolved.as_virtual(),
                contents,
            ));
        }
        let before = String::from_utf8_lossy(before.as_deref().unwrap_or_default()).into_owned();
        let after = String::from_utf8_lossy(contents).into_owned();

        Ok(
            match crate::segments::diff(&resolved.as_virtual(), &before, &after) {
                Some(segment) => vec![segment],
                None => vec![rap_protocol::DisplaySegment::Text("No change.".to_owned())],
            },
        )
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl SandboxExecutor for EmbeddedExecutor {
    async fn run(&self, request: ExecRequest) -> Result<ExecOutput, SandboxError> {
        if request.argv.is_empty() {
            return Err(SandboxError::CommandError(
                "empty argv: no program to run".to_owned(),
            ));
        }
        if request.argv[0].is_empty() {
            return Err(SandboxError::CommandError(
                "empty program name in argv".to_owned(),
            ));
        }
        if request.argv.iter().any(|word| word.contains('\0')) {
            return Err(SandboxError::CommandError(
                "argv must not contain NUL bytes".to_owned(),
            ));
        }
        if request.stdin.is_some() {
            return Err(SandboxError::CommandError(
                "the embedded sandbox has no stdin stream; pass a file instead".to_owned(),
            ));
        }
        if !request.env.is_empty() {
            return Err(SandboxError::CommandError(
                "the embedded sandbox has no environment variables".to_owned(),
            ));
        }

        let start = match request.cwd.as_deref() {
            Some(dir) => resolve(&self.cwd, dir)?,
            None => resolve(&self.cwd, ".")?,
        };
        if !self.fs.is_dir(&start) {
            return Err(SandboxError::CommandError(format!(
                "working directory is not a directory: {}",
                start.as_virtual()
            )));
        }

        // `ExecRequest::argv` is already split ("no shell wrapping"), so the
        // line is rebuilt with POSIX quoting to survive `shell-words` parsing
        // unchanged.
        let line = request
            .argv
            .iter()
            .map(|word| shell_words::quote(word).into_owned())
            .collect::<Vec<_>>()
            .join(" ");

        let fs = Arc::clone(&self.fs);
        let cwd = start.as_virtual();
        let output = crate::blocking::run(move || {
            let mut shell = Shell::with_cwd(fs.as_ref(), cwd);
            Ok(shell.run(&line))
        })
        .await?;

        Ok(ExecOutput {
            status: output.status,
            stdout: output.stdout.into_bytes(),
            stderr: output.stderr.into_bytes(),
        })
    }

    async fn read_file(&self, path: &str) -> Result<Vec<u8>, SandboxError> {
        let resolved = resolve(&self.cwd, path)?;
        let fs = Arc::clone(&self.fs);
        crate::blocking::run(move || fs.read(&resolved)).await
    }

    async fn write_file(&self, path: &str, contents: &[u8]) -> Result<(), SandboxError> {
        let resolved = resolve(&self.cwd, path)?;
        let contents = contents.to_vec();
        let fs = Arc::clone(&self.fs);
        crate::blocking::run(move || fs.write(&resolved, &contents)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::tests_support::memory;

    /// The `TempDir` must outlive the executor: dropping it removes the directory
    /// the sandbox is rooted in.
    fn executor() -> (EmbeddedExecutor, Option<tempfile::TempDir>) {
        let (fs, dir) = memory();
        (EmbeddedExecutor::new(Arc::from(fs)), dir)
    }

    #[tokio::test]
    async fn runs_a_command_through_the_trait() {
        let (executor, _dir) = executor();
        let output = executor
            .run(ExecRequest::new(["echo", "hello", "world"]))
            .await
            .expect("run");
        assert!(output.success());
        assert_eq!(output.stdout_text().trim(), "hello world");
    }

    #[tokio::test]
    async fn an_argv_word_with_spaces_survives_the_round_trip() {
        let (executor, _dir) = executor();
        let output = executor
            .run(ExecRequest::new(["echo", "two words"]))
            .await
            .expect("run");
        assert_eq!(output.stdout_text().trim(), "two words");
    }

    #[tokio::test]
    async fn writes_and_reads_through_the_trait() {
        let (executor, _dir) = executor();
        executor
            .write_file("a/b.txt", b"payload")
            .await
            .expect("write");
        assert_eq!(
            executor.read_file("a/b.txt").await.expect("read"),
            b"payload"
        );
    }

    #[tokio::test]
    async fn an_unavailable_program_is_a_non_zero_status() {
        let (executor, _dir) = executor();
        let output = executor
            .run(ExecRequest::new(["curl", "https://example.com"]))
            .await
            .expect("the call completes");
        assert!(!output.success());
        assert!(output.stderr_text().contains("no process spawning"));
    }

    #[tokio::test]
    async fn stdin_is_refused_rather_than_silently_ignored() {
        let (executor, _dir) = executor();
        let error = executor
            .run(ExecRequest::new(["cat"]).with_stdin("input"))
            .await;
        assert!(error.is_err(), "stdin must not be silently dropped");
    }

    #[tokio::test]
    async fn rejected_requests_have_no_side_effects() {
        let (executor, _dir) = executor();
        let stdin = executor
            .run(ExecRequest::new(["touch", "stdin-side-effect"]).with_stdin("input"))
            .await;
        assert!(matches!(stdin, Err(SandboxError::CommandError(_))));
        assert!(
            !executor
                .fs()
                .exists(&crate::fs::tests_support::at("stdin-side-effect"))
        );

        let env = executor
            .run(ExecRequest::new(["touch", "env-side-effect"]).with_env("KEY", "VALUE"))
            .await;
        assert!(matches!(env, Err(SandboxError::CommandError(_))));
        assert!(
            !executor
                .fs()
                .exists(&crate::fs::tests_support::at("env-side-effect"))
        );

        let cwd = executor
            .run(ExecRequest::new(["touch", "cwd-side-effect"]).with_cwd("missing"))
            .await;
        assert!(matches!(cwd, Err(SandboxError::CommandError(_))));
        assert!(
            !executor
                .fs()
                .exists(&crate::fs::tests_support::at("cwd-side-effect"))
        );
    }

    #[test]
    fn binary_writes_are_summaries_and_directory_writes_fail() {
        let (executor, _dir) = executor();
        let segments = executor
            .write_segments("data.bin", &[0xff, 0x00, 0xfe])
            .expect("bug: binary write failed");
        assert!(matches!(
            &segments[0],
            rap_protocol::DisplaySegment::Text(text)
                if text == "<3 bytes of binary data>"
        ));
        assert_eq!(
            executor
                .fs()
                .read(&crate::fs::tests_support::at("data.bin"))
                .expect("bug: read"),
            [0xff, 0x00, 0xfe]
        );

        executor
            .fs()
            .create_dir_all(&crate::fs::tests_support::at("dir"))
            .expect("bug: mkdir");
        assert!(executor.write_segments("dir", b"nope").is_err());
        assert!(executor.fs().is_dir(&crate::fs::tests_support::at("dir")));
    }

    #[tokio::test]
    async fn a_path_outside_the_sandbox_is_an_error() {
        let (executor, _dir) = executor();
        assert!(executor.read_file("../../etc/passwd").await.is_err());
    }

    #[test]
    fn reading_a_file_yields_a_text_segment() {
        let (executor, _dir) = executor();
        executor
            .fs()
            .write(&crate::fs::tests_support::at("a.md"), b"# hi")
            .ok();
        let segments = executor.read_segments("a.md").expect("segments");
        assert!(
            matches!(&segments[0], rap_protocol::DisplaySegment::Text(t) if t == "# hi"),
            "{segments:?}"
        );
    }

    #[test]
    fn reading_an_image_yields_an_image_segment_not_text() {
        let (executor, _dir) = executor();
        let png = [0x89u8, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0];
        executor
            .fs()
            .write(&crate::fs::tests_support::at("mislabeled.txt"), &png)
            .ok();
        let segments = executor.read_segments("mislabeled.txt").expect("segments");
        match &segments[0] {
            rap_protocol::DisplaySegment::Image(image) => {
                assert_eq!(image.media_type, "image/png");
            }
            other => panic!("expected Image, got {other:?}"),
        }
    }

    #[test]
    fn writing_a_file_yields_a_diff_segment() {
        let (executor, _dir) = executor();
        let segments = executor
            .write_segments("notes.md", b"one\nTWO\n")
            .expect("segments");
        match &segments[0] {
            rap_protocol::DisplaySegment::Diff(content) => {
                assert!(content.patch.contains("+TWO"), "{}", content.patch);
            }
            other => panic!("expected Diff, got {other:?}"),
        }
    }

    #[test]
    fn writing_identical_content_produces_no_diff() {
        let (executor, _dir) = executor();
        executor
            .fs()
            .write(&crate::fs::tests_support::at("same.md"), b"unchanged\n")
            .ok();
        let segments = executor
            .write_segments("same.md", b"unchanged\n")
            .expect("segments");
        assert!(
            matches!(&segments[0], rap_protocol::DisplaySegment::Text(t) if t.contains("No change")),
            "{segments:?}"
        );
    }
}
