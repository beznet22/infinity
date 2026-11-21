//! The shell dispatcher.
//!
//! This is what "a shell without a process" means concretely: `shell-words`
//! splits a command line into an argv, and [`commands`] routes `argv[0]` to a
//! Rust function. Nothing spawns a process, so the same code runs in a browser,
//! in a Tauri window and inside an Android `WorkManager` worker with no WebView.
//!
//! Unsupported programs are a **typed error**, never a silent fallback: a caller
//! that asks for `curl` must learn that `curl` does not exist here rather than
//! receive an empty success.

mod commands;
mod parse;

pub use commands::ShellState;
pub use parse::Redirect;

use sandbox_core::error::SandboxError;

use crate::fs::SandboxFs;

/// The outcome of one command in a pipeline.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommandOutput {
    /// Standard output.
    pub stdout: String,
    /// Standard error.
    pub stderr: String,
    /// Exit status; `0` is success.
    pub status: i32,
}

impl CommandOutput {
    /// A successful result carrying `stdout`.
    pub fn ok(stdout: impl Into<String>) -> Self {
        Self {
            stdout: stdout.into(),
            stderr: String::new(),
            status: 0,
        }
    }

    /// A failed result. `status` defaults to `1`.
    pub fn fail(stderr: impl Into<String>) -> Self {
        Self {
            stdout: String::new(),
            stderr: stderr.into(),
            status: 1,
        }
    }

    /// Whether the command exited successfully.
    pub fn success(&self) -> bool {
        self.status == 0
    }
}

/// A dispatcher bound to one filesystem and one virtual working directory.
///
/// `cwd` is virtual (`/workspace/...`) and never touches `std::env` — a
/// process-wide `chdir` would be shared by every concurrent session in the
/// desktop and Android hosts, which is a cross-session data leak.
pub struct Shell<'a> {
    fs: &'a dyn SandboxFs,
    cwd: String,
}

impl<'a> Shell<'a> {
    /// Create a shell at the sandbox root.
    pub fn new(fs: &'a dyn SandboxFs) -> Self {
        Self {
            fs,
            cwd: crate::fs::SANDBOX_ROOT.to_owned(),
        }
    }

    /// Create a shell at an explicit virtual working directory.
    pub fn with_cwd(fs: &'a dyn SandboxFs, cwd: impl Into<String>) -> Self {
        Self {
            fs,
            cwd: cwd.into(),
        }
    }

    /// The current virtual working directory.
    pub fn cwd(&self) -> &str {
        &self.cwd
    }

    /// The programs this shell implements, for a caller that needs to state
    /// the boundary — a help screen, or a test asserting the docs are true.
    pub fn supported() -> Vec<&'static str> {
        commands::supported()
    }

    /// Run one command line, honouring `|`, `&&`, `;`, `>` and `>>`.
    ///
    /// Segments are tried in order and the last non-empty output wins: a
    /// command line produces one result, not a transcript of every stage.
    pub fn run(&mut self, line: &str) -> CommandOutput {
        let line = line.trim();
        if line.is_empty() {
            return CommandOutput::ok(String::new());
        }
        let mut last = CommandOutput::ok(String::new());
        let segments = match parse::split_top_level(line, ';') {
            Ok(segments) => segments,
            Err(error) => return CommandOutput::fail(error.to_string()),
        };
        for segment in segments {
            let segment = segment.trim();
            if segment.is_empty() {
                continue;
            }
            last = self.run_and_chain(segment);
            if !last.success() {
                return last;
            }
        }
        last
    }

    /// Run `a && b` chains, stopping at the first failure.
    fn run_and_chain(&mut self, segment: &str) -> CommandOutput {
        let mut last = CommandOutput::ok(String::new());
        let parts = match parse::split_top_level(segment, '&') {
            Ok(parts) => parts,
            Err(error) => return CommandOutput::fail(error.to_string()),
        };
        for part in parts {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            last = self.run_pipeline(part);
            if !last.success() {
                return last;
            }
        }
        last
    }

    /// Run `a | b`, feeding each stage's stdout to the next as its input.
    fn run_pipeline(&mut self, segment: &str) -> CommandOutput {
        let stages = match parse::split_top_level(segment, '|') {
            Ok(stages) => stages,
            Err(error) => return CommandOutput::fail(error.to_string()),
        };
        let stages: Vec<&str> = stages
            .iter()
            .map(|stage| stage.trim())
            .filter(|stage| !stage.is_empty())
            .collect();
        let mut stdin = String::new();
        let mut last = CommandOutput::ok(String::new());
        for (index, stage) in stages.iter().enumerate() {
            last = self.run_stage(stage, &stdin);
            if !last.success() {
                return last;
            }
            if index + 1 < stages.len() {
                stdin = std::mem::take(&mut last.stdout);
            }
        }
        last
    }

    /// Parse one stage: redirect, argv, dispatch.
    fn run_stage(&mut self, stage: &str, stdin: &str) -> CommandOutput {
        let (command, redirect) = match parse::extract_redirect(&self.cwd, stage) {
            Ok(parsed) => parsed,
            Err(error) => return CommandOutput::fail(error.to_string()),
        };
        let argv = match shell_words::split(&command) {
            Ok(argv) => argv,
            Err(error) => {
                return CommandOutput::fail(format!("cannot parse command: {error}"));
            }
        };
        if argv.is_empty() {
            return CommandOutput::ok(String::new());
        }

        let mut state = ShellState {
            fs: self.fs,
            cwd: self.cwd.clone(),
        };
        let mut output = commands::run(&mut state, &argv, stdin);
        // `cd` mutates the working directory, so the state is read back.
        self.cwd = state.cwd;

        if output.stdout.len().saturating_add(output.stderr.len())
            > crate::limits::MAX_COMMAND_OUTPUT_BYTES
        {
            return CommandOutput::fail(format!(
                "command output exceeds {} bytes",
                crate::limits::MAX_COMMAND_OUTPUT_BYTES
            ));
        }
        output = self.apply_redirect(redirect, output);
        output
    }

    /// Send a command's output to a file, as `>` or `>>` asks.
    fn apply_redirect(&self, redirect: Redirect, mut output: CommandOutput) -> CommandOutput {
        let outcome = match redirect {
            Redirect::None => return output,
            Redirect::Truncate(path) => self.fs.write(&path, output.stdout.as_bytes()),
            Redirect::Append(path) => self.fs.append(&path, output.stdout.as_bytes()),
        };
        if let Err(error) = outcome {
            return CommandOutput::fail(format!("cannot write redirect target: {error}"));
        }
        output.stdout.clear();
        output
    }

    /// Resolve a caller-supplied path against the working directory.
    pub fn resolve(&self, requested: &str) -> Result<crate::fs::SandboxPath, SandboxError> {
        crate::fs::resolve(&self.cwd, requested)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::tests_support::{at, memory};

    #[test]
    fn a_shell_program_that_does_not_exist_is_a_typed_error() {
        let (fs, _dir) = memory();
        let mut shell = Shell::new(fs.as_ref());
        // `git` is deliberately absent from this list: it exists now, as an
        // in-process object store rather than a child process. These are the
        // programs a sandbox genuinely cannot have.
        for program in ["curl", "bash", "sh", "python", "node", "wget", "docker"] {
            let output = shell.run(&format!("{program} --version"));
            assert!(!output.success(), "{program} must not succeed");
            assert!(
                output.stderr.contains("no process spawning"),
                "{program}: {}",
                output.stderr
            );
        }
    }

    #[test]
    fn echo_and_redirect_write_a_file() {
        let (fs, _dir) = memory();
        let mut shell = Shell::new(fs.as_ref());
        let output = shell.run("echo hello > notes.txt");
        assert!(output.success(), "{}", output.stderr);
        assert_eq!(
            String::from_utf8_lossy(&fs.read(&at("notes.txt")).expect("read")),
            "hello\n"
        );
    }

    #[test]
    fn append_keeps_the_existing_content() {
        let (fs, _dir) = memory();
        let mut shell = Shell::new(fs.as_ref());
        shell.run("echo one > log.txt");
        shell.run("echo two >> log.txt");
        assert_eq!(
            String::from_utf8_lossy(&fs.read(&at("log.txt")).expect("read")),
            "one\ntwo\n"
        );
    }

    #[test]
    fn missing_filter_inputs_are_errors_not_empty_success() {
        let (fs, _dir) = memory();
        let mut shell = Shell::new(fs.as_ref());
        for line in [
            "head -n 1 missing.txt",
            "tail -n 1 missing.txt",
            "wc missing.txt",
            "sort missing.txt",
            "uniq missing.txt",
            "cut -d , -f 1 missing.csv",
            "sed s/a/b/ missing.txt",
            "awk '{print}' missing.txt",
            "grep needle missing.txt",
        ] {
            let output = shell.run(line);
            assert!(!output.success(), "{line} unexpectedly succeeded");
            assert!(
                output.stderr.contains("missing"),
                "{line} did not report the missing path: {}",
                output.stderr
            );
        }
        #[cfg(feature = "jq")]
        {
            let output = shell.run("jq . missing.json");
            assert!(!output.success(), "jq missing file unexpectedly succeeded");
        }
    }

    #[test]
    fn option_values_are_consumed_and_stdout_is_exact() {
        let (fs, _dir) = memory();
        fs.write(&at("fields.csv"), b"a,b\nc,d\n")
            .expect("bug: write fields");
        fs.write(&at("docs/hit.md"), b"needle\n")
            .expect("bug: write md");
        fs.write(&at("docs/skip.txt"), b"needle\n")
            .expect("bug: write txt");
        let mut shell = Shell::new(fs.as_ref());
        let output = shell.run("cut -d , -f 2 fields.csv");
        assert!(output.success(), "{}", output.stderr);
        assert_eq!(output.stdout, "b\nd\n");
        let output = shell.run("awk -F , '{print $1}' fields.csv");
        assert!(output.success(), "{}", output.stderr);
        assert_eq!(output.stdout, "a\nc\n");
        let output = shell.run("grep --include .md needle docs");
        assert!(output.success(), "{}", output.stderr);
        assert!(output.stdout.contains("hit.md"), "{}", output.stdout);
        assert!(!output.stdout.contains("skip.txt"), "{}", output.stdout);
        let output = shell.run("head -n 1 fields.csv");
        assert_eq!(output.stdout, "a,b\n");
    }

    #[test]
    fn invalid_option_values_are_refused() {
        let (fs, _dir) = memory();
        fs.write(&at("data"), b"a\n").expect("bug: write data");
        let mut shell = Shell::new(fs.as_ref());
        for line in [
            "head -n nope data",
            "cut -f nope data",
            "cut -c 0-2 data",
            "cut -d too-long -f 1 data",
            "awk -F too-long '{print}' data",
            "grep --include",
            "cat -z data",
        ] {
            let output = shell.run(line);
            assert!(!output.success(), "{line} unexpectedly succeeded");
            assert!(!output.stderr.is_empty(), "{line} had no error message");
        }
    }

    #[test]
    fn append_preserves_arbitrary_bytes() {
        let (fs, _dir) = memory();
        fs.write(&at("binary.dat"), &[0xff, b'\n'])
            .expect("bug: write binary prefix");
        let mut shell = Shell::new(fs.as_ref());
        let output = shell.run("echo tail >> binary.dat");
        assert!(output.success(), "{}", output.stderr);
        assert_eq!(
            fs.read(&at("binary.dat")).expect("bug: read appended file"),
            [0xff, b'\n', b't', b'a', b'i', b'l', b'\n']
        );
        let output = shell.run("printf tee | tee -a binary.dat | tee -a binary.dat");
        assert!(output.success(), "{}", output.stderr);
        let bytes = fs.read(&at("binary.dat")).expect("bug: read tee output");
        assert_eq!(&bytes[..2], &[0xff, b'\n']);
        assert!(bytes.ends_with(b"teetee"), "{bytes:?}");
    }

    #[test]
    fn append_to_a_directory_is_an_error_without_side_effects() {
        let (fs, _dir) = memory();
        fs.create_dir_all(&at("dir")).expect("bug: mkdir");
        let mut shell = Shell::new(fs.as_ref());
        let output = shell.run("echo data >> dir");
        assert!(!output.success());
        assert!(fs.is_dir(&at("dir")));
    }

    #[test]
    fn command_input_output_and_walk_limits_are_enforced() {
        let (fs, _dir) = memory();
        fs.write(
            &at("large.txt"),
            &vec![b'x'; crate::limits::MAX_TEXT_INPUT_BYTES + 1],
        )
        .expect("bug: write oversized input");
        let mut shell = Shell::new(fs.as_ref());
        let output = shell.run("cat large.txt");
        assert!(!output.success());
        assert!(output.stderr.contains("exceeds"), "{}", output.stderr);

        let command = format!(
            "printf {}",
            "y".repeat(crate::limits::MAX_COMMAND_OUTPUT_BYTES + 1)
        );
        let output = shell.run(&command);
        assert!(!output.success());
        assert!(
            output.stderr.contains("output exceeds"),
            "{}",
            output.stderr
        );

        let deep = (0..=crate::limits::MAX_WALK_DEPTH)
            .map(|index| format!("d{index}"))
            .collect::<Vec<_>>()
            .join("/");
        fs.create_dir_all(&at(&deep))
            .expect("bug: create deep tree");
        let output = shell.run("find .");
        assert!(!output.success());
        assert!(output.stderr.contains("depth"), "{}", output.stderr);
    }

    #[test]
    fn a_pipeline_feeds_one_stage_into_the_next() {
        let (fs, _dir) = memory();
        fs.write(&at("data.txt"), b"apple\nbanana\napricot\n")
            .expect("write");
        let mut shell = Shell::new(fs.as_ref());
        let output = shell.run("grep ap data.txt | head -n 1");
        assert!(output.success(), "{}", output.stderr);
        assert!(output.stdout.contains("apple"), "{}", output.stdout);
        assert!(!output.stdout.contains("apricot"), "{}", output.stdout);
    }

    #[test]
    fn cd_changes_resolution_without_touching_the_process() {
        let (fs, _dir) = memory();
        fs.write(&at("notes/a.txt"), b"x").expect("write");
        let mut shell = Shell::new(fs.as_ref());
        assert!(shell.run("cd notes").success());
        assert_eq!(shell.cwd(), "/workspace/notes");
        assert!(shell.run("cat a.txt").success());
        let before = std::env::current_dir().expect("cwd");
        assert_ne!(before.to_string_lossy(), "/workspace/notes");
    }

    #[test]
    fn a_quoted_semicolon_does_not_split_the_command() {
        let (fs, _dir) = memory();
        let mut shell = Shell::new(fs.as_ref());
        let output = shell.run("echo 'a;b'");
        assert!(output.stdout.contains("a;b"), "{}", output.stdout);
    }

    #[cfg(feature = "jq")]
    #[test]
    fn jq_filters_json() {
        let (fs, _dir) = memory();
        fs.write(&at("d.json"), br#"{"a":1,"b":2}"#).expect("write");
        let mut shell = Shell::new(fs.as_ref());
        let output = shell.run("cat d.json | jq .a");
        assert!(output.success(), "{}", output.stderr);
        assert_eq!(output.stdout.trim(), "1");
    }

    /// A build without `jq` must say so rather than silently printing nothing.
    #[cfg(not(feature = "jq"))]
    #[test]
    fn jq_is_a_stated_error_when_the_feature_is_off() {
        let (fs, _dir) = memory();
        let mut shell = Shell::new(fs.as_ref());
        let output = shell.run("echo '{}' | jq .");
        assert!(!output.success());
        assert!(
            output.stderr.contains("`jq` feature is off"),
            "{}",
            output.stderr
        );
    }
}
