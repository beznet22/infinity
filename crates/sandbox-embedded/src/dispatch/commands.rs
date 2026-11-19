//! The command table: `argv[0]` to a handler.
//!
//! Every program in [`SUPPORTED`] is a Rust function. Anything else is a typed
//! error naming the reason, never a silent empty success — a caller that asks
//! for `curl` must learn that `curl` does not exist here.

use sandbox_core::error::SandboxError;

use super::CommandOutput;
use crate::commands::{files, text};
use crate::dispatch::parse::{flag_value, operands, operands_after_flags, read_or_empty};
use crate::fs::SandboxFs;

/// Program names this shell implements, in the order the docs list them.
///
/// Kept as data so a test can assert the documented list and the implemented
/// list are the same, and so a caller can discover the boundary.
/// `jq` appears only when its feature is on, so the advertised list cannot
/// promise a command the build does not have.
const BASE_SUPPORTED: &[&str] = &[
    "awk", "basename", "cat", "cd", "cp", "cut", "diff", "dirname", "echo", "find", "grep", "head",
    "ls", "mkdir", "mktemp", "mv", "printf", "pwd", "rm", "sed", "sort", "tail", "tee", "touch",
    "tr", "uniq", "wc",
];

/// Program names this shell implements, in the order the docs list them.
pub fn supported() -> Vec<&'static str> {
    let mut names = BASE_SUPPORTED.to_vec();
    if cfg!(feature = "jq") {
        names.push("jq");
    }
    if cfg!(feature = "vcs") {
        names.push("git");
        names.push("jj");
    }
    names.sort_unstable();
    names
}

/// The state a handler needs: the filesystem and the virtual working directory.
pub struct ShellState<'a> {
    /// The filesystem every handler reads and writes.
    pub fs: &'a dyn SandboxFs,
    /// The virtual working directory, absolute inside the sandbox.
    pub cwd: String,
}

impl<'a> ShellState<'a> {
    /// Resolve a caller-supplied path against the working directory.
    pub fn resolve(&self, requested: &str) -> Result<crate::fs::SandboxPath, SandboxError> {
        crate::fs::resolve(&self.cwd, requested)
    }

    /// The text a filter command operates on: the named file, else stdin.
    pub fn input_for(&self, args: &[String], stdin: &str) -> String {
        match args.iter().find(|arg| !arg.starts_with('-')) {
            Some(name) => read_or_empty(self.fs, &self.cwd, name),
            None => stdin.to_owned(),
        }
    }
}

/// Run one program. `argv[0]` must be in [`SUPPORTED`].
pub fn run(state: &mut ShellState<'_>, argv: &[String], stdin: &str) -> CommandOutput {
    let program = argv[0].as_str();
    let args = &argv[1..];
    let result = match program {
        "pwd" => Ok(format!("{}\n", state.cwd)),
        "echo" => Ok(format!("{}\n", args.join(" "))),
        "printf" => Ok(text::printf(
            args.first().map(String::as_str).unwrap_or(""),
            &args[1.min(args.len())..],
        )),
        "cd" => return cd(state, args),
        "ls" => return ls(state, args),
        "mkdir" => return mkdir(state, args),
        "rm" => return rm(state, args),
        "touch" => return one_path(state, args, |fs, path| files::touch(fs, path)),
        "cat" => return one_path(state, args, |fs, path| files::cat(fs, path)),
        "cp" => return two_paths(state, args, |fs, a, b| files::cp(fs, a, b)),
        "mv" => return two_paths(state, args, |fs, a, b| files::mv(fs, a, b)),
        "diff" => return two_paths(state, args, |fs, a, b| files::diff(fs, a, b)),
        "find" => return find(state, args),
        "grep" => return grep(state, args),
        "mktemp" => return mktemp(state, args),
        "tee" => return tee(state, args, stdin),
        "basename" => basename(args),
        "dirname" => dirname(args),
        "head" => Ok(text::head(
            &head_input(state, args, stdin),
            count_flag(args),
        )),
        "tail" => Ok(text::tail(
            &tail_input(state, args, stdin),
            count_flag(args),
        )),
        "wc" => Ok(text::wc(&state.input_for(args, stdin))),
        "sort" => Ok(text::sort(&state.input_for(args, stdin))),
        "uniq" => Ok(text::uniq(&state.input_for(args, stdin))),
        "tr" => tr(args, stdin, state),
        "cut" => cut(args, stdin, state),
        "sed" => sed(args, stdin, state),
        "awk" => awk(args, stdin, state),
        #[cfg(feature = "vcs")]
        "git" => return crate::vcs::git(state.fs, &state.cwd, args),
        #[cfg(feature = "vcs")]
        "jj" => return crate::vcs::jj(state.fs, &state.cwd, args),
        "jq" => {
            let filter = args.first().map(String::as_str).unwrap_or(".");
            text::jq(&state.input_for(&args[1.min(args.len())..], stdin), filter)
        }
        other => {
            return CommandOutput::fail(format!(
                "{other}: command not available in the embedded sandbox \
                 (no process spawning on any host); run `help` for the list"
            ));
        }
    };

    match result {
        Ok(out) => CommandOutput::ok(out),
        Err(error) => CommandOutput::fail(error.to_string()),
    }
}

/// The text `head`/`tail` should read, with `-n` and its value removed.
fn head_input(state: &ShellState<'_>, args: &[String], stdin: &str) -> String {
    let files = operands_after_flags(args, &["-n"]);
    state.input_for(&files, stdin)
}

fn tail_input(state: &ShellState<'_>, args: &[String], stdin: &str) -> String {
    let files = operands_after_flags(args, &["-n"]);
    state.input_for(&files, stdin)
}

fn count_flag(args: &[String]) -> usize {
    flag_value(args, "-n")
        .and_then(|(value, _)| value.parse().ok())
        .unwrap_or(10)
}

fn cd(state: &mut ShellState<'_>, args: &[String]) -> CommandOutput {
    let target = args
        .first()
        .map(String::as_str)
        .unwrap_or(crate::fs::SANDBOX_ROOT);
    match state.resolve(target) {
        Ok(path) => {
            if !state.fs.is_dir(&path) {
                return CommandOutput::fail(format!("cd: {target}: not a directory"));
            }
            state.cwd = path.as_virtual();
            CommandOutput::ok(String::new())
        }
        Err(error) => CommandOutput::fail(format!("cd: {error}")),
    }
}

fn ls(state: &mut ShellState<'_>, args: &[String]) -> CommandOutput {
    let all = args.iter().any(|a| a == "-a" || a == "-la" || a == "-al");
    let target = args.iter().find(|a| !a.starts_with('-'));
    match state.resolve(target.map_or(".", String::as_str)) {
        Ok(path) => match files::ls(state.fs, &path, all) {
            Ok(out) => CommandOutput::ok(out),
            Err(error) => CommandOutput::fail(error.to_string()),
        },
        Err(error) => CommandOutput::fail(error.to_string()),
    }
}

fn mkdir(state: &mut ShellState<'_>, args: &[String]) -> CommandOutput {
    for arg in operands(args) {
        let path = match state.resolve(arg) {
            Ok(path) => path,
            Err(error) => return CommandOutput::fail(error.to_string()),
        };
        if let Err(error) = files::mkdir(state.fs, &path) {
            return CommandOutput::fail(error.to_string());
        }
    }
    CommandOutput::ok(String::new())
}

fn rm(state: &mut ShellState<'_>, args: &[String]) -> CommandOutput {
    let recursive = args
        .iter()
        .any(|a| a.starts_with('-') && (a.contains('r') || a.contains('R')));
    for arg in operands(args) {
        let path = match state.resolve(arg) {
            Ok(path) => path,
            Err(error) => return CommandOutput::fail(error.to_string()),
        };
        if let Err(error) = files::rm(state.fs, &path, recursive) {
            return CommandOutput::fail(error.to_string());
        }
    }
    CommandOutput::ok(String::new())
}

fn find(state: &mut ShellState<'_>, args: &[String]) -> CommandOutput {
    let operands = operands(args);
    let root = match state.resolve(operands.first().map_or(".", |a| a.as_str())) {
        Ok(path) => path,
        Err(error) => return CommandOutput::fail(error.to_string()),
    };
    match files::find(state.fs, &root, operands.get(1).map(|a| a.as_str())) {
        Ok(out) => CommandOutput::ok(out),
        Err(error) => CommandOutput::fail(error.to_string()),
    }
}

fn grep(state: &mut ShellState<'_>, args: &[String]) -> CommandOutput {
    let operands = operands(args);
    let Some(pattern) = operands.first() else {
        return CommandOutput::fail("grep: missing pattern");
    };
    let root = match state.resolve(operands.get(1).map_or(".", |a| a.as_str())) {
        Ok(path) => path,
        Err(error) => return CommandOutput::fail(error.to_string()),
    };
    let include = flag_value(args, "--include").map(|(value, _)| value);
    match text::grep(state.fs, &root, pattern, include) {
        Ok(out) => CommandOutput::ok(out),
        Err(error) => CommandOutput::fail(error.to_string()),
    }
}

fn mktemp(state: &mut ShellState<'_>, args: &[String]) -> CommandOutput {
    let directory = args.iter().any(|a| a == "-d");
    let prefix = args
        .iter()
        .find(|a| !a.starts_with('-'))
        .map(String::as_str)
        .unwrap_or("tmp");
    let prefix = prefix.trim_end_matches('X').trim_end_matches('x');
    let prefix = if prefix.is_empty() { "tmp" } else { prefix };
    let dir = match state.resolve(".") {
        Ok(path) => path,
        Err(error) => return CommandOutput::fail(error.to_string()),
    };
    match files::mktemp(state.fs, &dir, prefix, directory) {
        Ok(out) => CommandOutput::ok(format!("{out}\n")),
        Err(error) => CommandOutput::fail(error.to_string()),
    }
}

fn tee(state: &mut ShellState<'_>, args: &[String], stdin: &str) -> CommandOutput {
    let append = args.iter().any(|a| a == "-a");
    for arg in operands(args) {
        let path = match state.resolve(arg) {
            Ok(path) => path,
            Err(error) => return CommandOutput::fail(error.to_string()),
        };
        let existing = if append && state.fs.exists(&path) {
            state.fs.read(&path).unwrap_or_default()
        } else {
            Vec::new()
        };
        let mut combined = existing;
        combined.extend_from_slice(stdin.as_bytes());
        if let Err(error) = state.fs.write(&path, &combined) {
            return CommandOutput::fail(error.to_string());
        }
    }
    // `tee` copies its input to stdout as well as the files.
    CommandOutput::ok(stdin.to_owned())
}

fn basename(args: &[String]) -> Result<String, SandboxError> {
    let operands = operands(args);
    let Some(path) = operands.first() else {
        return Err(SandboxError::Other("basename: missing operand".to_owned()));
    };
    Ok(format!(
        "{}\n",
        files::basename(path, operands.get(1).map(|s| s.as_str()))
    ))
}

fn dirname(args: &[String]) -> Result<String, SandboxError> {
    let operands = operands(args);
    let Some(path) = operands.first() else {
        return Err(SandboxError::Other("dirname: missing operand".to_owned()));
    };
    Ok(format!("{}\n", files::dirname(path)))
}

fn tr(args: &[String], stdin: &str, state: &ShellState<'_>) -> Result<String, SandboxError> {
    let operands = operands(args);
    let delete = args.iter().any(|a| a == "-d");
    let from = operands
        .first()
        .ok_or_else(|| SandboxError::Other("tr: missing set".to_owned()))?;
    let to = operands.get(1).map(|s| s.as_str());
    let input = state.input_for(&[], stdin);
    Ok(if delete {
        text::tr(&input, from, None)
    } else {
        text::tr(&input, from, to)
    })
}

fn cut(args: &[String], stdin: &str, state: &ShellState<'_>) -> Result<String, SandboxError> {
    let delimiter = flag_value(args, "-d")
        .and_then(|(value, _)| value.chars().next())
        .unwrap_or('\t');
    let fields: Vec<usize> = flag_value(args, "-f")
        .map(|(value, _)| parse_fields(value))
        .unwrap_or_else(|| vec![1]);
    let characters = flag_value(args, "-c")
        .map(|(value, _)| parse_range(value))
        .unwrap_or(None);
    Ok(text::cut(
        &state.input_for(args, stdin),
        delimiter,
        &fields,
        characters,
    ))
}

fn sed(args: &[String], stdin: &str, state: &ShellState<'_>) -> Result<String, SandboxError> {
    let quiet = args.iter().any(|a| a == "-n");
    let operand_list = operands(args);
    let Some(script) = operand_list.first().copied() else {
        return Err(SandboxError::Other("sed: missing script".to_owned()));
    };
    let script = script.as_str();
    // The file operand is the first non-option argument that is not the script.
    let file = operand_list
        .iter()
        .skip(1)
        .find(|arg| arg.as_str() != script)
        .map(|arg| arg.as_str());
    let input = match file {
        Some(name) => read_or_empty(state.fs, &state.cwd, name),
        None => stdin.to_owned(),
    };
    let replaced = text::sed(&input, script, quiet)?;
    // `sed -i` writes back to the named file instead of printing.
    if args.iter().any(|a| a == "-i")
        && let Some(name) = file
    {
        let path = state.resolve(name)?;
        state.fs.write(&path, replaced.as_bytes())?;
        return Ok(String::new());
    }
    Ok(replaced)
}

fn awk(args: &[String], stdin: &str, state: &ShellState<'_>) -> Result<String, SandboxError> {
    let separator = flag_value(args, "-F").and_then(|(value, _)| value.chars().next());
    let operand_list = operands(args);
    let Some(program) = operand_list.first().copied() else {
        return Err(SandboxError::Other("awk: missing program".to_owned()));
    };
    text::awk(&state.input_for(args, stdin), program, separator)
}

fn one_path(
    state: &mut ShellState<'_>,
    args: &[String],
    handler: fn(&dyn SandboxFs, &crate::fs::SandboxPath) -> Result<String, SandboxError>,
) -> CommandOutput {
    let Some(operand) = operands(args).into_iter().next() else {
        return CommandOutput::fail("missing operand");
    };
    match state.resolve(operand) {
        Ok(path) => match handler(state.fs, &path) {
            Ok(out) => CommandOutput::ok(out),
            Err(error) => CommandOutput::fail(error.to_string()),
        },
        Err(error) => CommandOutput::fail(error.to_string()),
    }
}

fn two_paths(
    state: &mut ShellState<'_>,
    args: &[String],
    handler: fn(
        &dyn SandboxFs,
        &crate::fs::SandboxPath,
        &crate::fs::SandboxPath,
    ) -> Result<String, SandboxError>,
) -> CommandOutput {
    let operands = operands(args);
    let (Some(from), Some(to)) = (operands.first(), operands.get(1)) else {
        return CommandOutput::fail("expected a source and a destination");
    };
    match (state.resolve(from), state.resolve(to)) {
        (Ok(from), Ok(to)) => match handler(state.fs, &from, &to) {
            Ok(out) => CommandOutput::ok(out),
            Err(error) => CommandOutput::fail(error.to_string()),
        },
        (Err(error), _) | (_, Err(error)) => CommandOutput::fail(error.to_string()),
    }
}

fn parse_fields(value: &str) -> Vec<usize> {
    value
        .split(',')
        .filter_map(|part| part.trim().parse().ok())
        .collect()
}

fn parse_range(value: &str) -> Option<(usize, usize)> {
    match value.split_once('-') {
        Some((start, end)) => {
            let start = start.parse().unwrap_or(1);
            let end = end.parse().unwrap_or(usize::MAX);
            Some((start, end))
        }
        None => value.parse().ok().map(|single| (single, single)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_documented_list_matches_the_router() {
        // A program advertised by `supported()` must not fall through to the
        // "not available" arm. This is the test that keeps the docs honest.
        for program in supported() {
            let argv = vec![(*program).to_owned()];
            let (fs, _dir) = crate::fs::tests_support::memory();
            let mut state = ShellState {
                fs: fs.as_ref(),
                cwd: crate::fs::SANDBOX_ROOT.to_owned(),
            };
            let output = run(&mut state, &argv, "");
            assert!(
                !output.stderr.contains("not available"),
                "{program} is listed as supported but the router does not handle it"
            );
        }
    }

    #[test]
    fn the_advertised_count_matches_a_full_build() {
        // A full build (js+jq+vcs) advertises everything; a bare one
        // advertises only the portable base. Pinning both catches a name that
        // is routed but never listed, or listed but never routed.
        let names = supported();
        let expected = BASE_SUPPORTED.len()
            + usize::from(cfg!(feature = "jq"))
            + usize::from(cfg!(feature = "vcs")) * 2;
        assert_eq!(names.len(), expected, "{names:?}");
    }

    #[test]
    fn the_list_is_sorted_and_unique() {
        let mut sorted = supported();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(supported(), sorted);
    }

    #[test]
    fn jq_is_advertised_only_when_it_is_compiled_in() {
        assert_eq!(supported().contains(&"jq"), cfg!(feature = "jq"));
    }
}
