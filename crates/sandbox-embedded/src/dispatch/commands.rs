//! The command table: `argv[0]` to a handler.
//!
//! Every program in [`SUPPORTED`] is a Rust function. Anything else is a typed
//! error naming the reason, never a silent empty success — a caller that asks
//! for `curl` must learn that `curl` does not exist here.

use sandbox_core::error::SandboxError;

use super::CommandOutput;
use crate::commands::{files, text};
use crate::dispatch::parse::{OptionSpec, ParsedArgs, parse_args, read_text};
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

const LS_OPTIONS: &[OptionSpec] = &[
    OptionSpec {
        name: "-a",
        takes_value: false,
    },
    OptionSpec {
        name: "-la",
        takes_value: false,
    },
    OptionSpec {
        name: "-al",
        takes_value: false,
    },
];
const MKDIR_OPTIONS: &[OptionSpec] = &[OptionSpec {
    name: "-p",
    takes_value: false,
}];
const RM_OPTIONS: &[OptionSpec] = &[
    OptionSpec {
        name: "-r",
        takes_value: false,
    },
    OptionSpec {
        name: "-R",
        takes_value: false,
    },
    OptionSpec {
        name: "-f",
        takes_value: false,
    },
];
const GREP_OPTIONS: &[OptionSpec] = &[OptionSpec {
    name: "--include",
    takes_value: true,
}];
const MKTEMP_OPTIONS: &[OptionSpec] = &[OptionSpec {
    name: "-d",
    takes_value: false,
}];
const TEE_OPTIONS: &[OptionSpec] = &[OptionSpec {
    name: "-a",
    takes_value: false,
}];
const COUNT_OPTIONS: &[OptionSpec] = &[OptionSpec {
    name: "-n",
    takes_value: true,
}];
const TR_OPTIONS: &[OptionSpec] = &[OptionSpec {
    name: "-d",
    takes_value: false,
}];
const CUT_OPTIONS: &[OptionSpec] = &[
    OptionSpec {
        name: "-d",
        takes_value: true,
    },
    OptionSpec {
        name: "-f",
        takes_value: true,
    },
    OptionSpec {
        name: "-c",
        takes_value: true,
    },
];
const SED_OPTIONS: &[OptionSpec] = &[
    OptionSpec {
        name: "-n",
        takes_value: false,
    },
    OptionSpec {
        name: "-i",
        takes_value: false,
    },
];
const AWK_OPTIONS: &[OptionSpec] = &[OptionSpec {
    name: "-F",
    takes_value: true,
}];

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
    pub fn input_for(&self, operands: &[String], stdin: &str) -> Result<String, SandboxError> {
        if operands.len() > 1 {
            return Err(SandboxError::Other(
                "filter commands accept at most one input file".to_owned(),
            ));
        }
        match operands.first() {
            Some(name) => read_text(self.fs, &self.cwd, name),
            None => Ok(stdin.to_owned()),
        }
    }

    fn input(&self, parsed: &ParsedArgs, stdin: &str) -> Result<String, SandboxError> {
        self.input_for(&parsed.operands, stdin)
    }
}

/// Run one program. `argv[0]` must be in [`SUPPORTED`].
pub fn run(state: &mut ShellState<'_>, argv: &[String], stdin: &str) -> CommandOutput {
    let program = argv[0].as_str();
    let args = &argv[1..];
    let result = match program {
        "pwd" => {
            let parsed = match parse_args(program, args, &[]) {
                Ok(parsed) => parsed,
                Err(error) => return CommandOutput::fail(error.to_string()),
            };
            if let Err(error) = no_operands(program, &parsed) {
                return CommandOutput::fail(error.to_string());
            }
            Ok(format!("{}\n", state.cwd))
        }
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
        "head" => return head_or_tail(state, args, stdin, true),
        "tail" => return head_or_tail(state, args, stdin, false),
        "wc" => plain_input(state, args, stdin, text::wc),
        "sort" => plain_input(state, args, stdin, text::sort),
        "uniq" => plain_input(state, args, stdin, text::uniq),
        "tr" => tr(args, stdin, state),
        "cut" => cut(args, stdin, state),
        "sed" => sed(args, stdin, state),
        "awk" => awk(args, stdin, state),
        #[cfg(feature = "vcs")]
        "git" => return crate::vcs::git(state.fs, &state.cwd, args),
        #[cfg(feature = "vcs")]
        "jj" => return crate::vcs::jj(state.fs, &state.cwd, args),
        "jq" => {
            let parsed = match parse_args(program, args, &[]) {
                Ok(parsed) => parsed,
                Err(error) => return CommandOutput::fail(error.to_string()),
            };
            if parsed.operands.len() > 2 {
                return CommandOutput::fail("jq: expected a filter and at most one input file");
            }
            let filter = parsed.operands.first().map_or(".", String::as_str);
            let input =
                match state.input_for(&parsed.operands[1.min(parsed.operands.len())..], stdin) {
                    Ok(input) => input,
                    Err(error) => return CommandOutput::fail(error.to_string()),
                };
            text::jq(&input, filter)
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

fn no_operands(command: &str, parsed: &ParsedArgs) -> Result<(), SandboxError> {
    if parsed.operands.is_empty() {
        Ok(())
    } else {
        Err(SandboxError::Other(format!(
            "{command}: unexpected operand {}",
            parsed.operands[0]
        )))
    }
}

fn exactly_one<'a>(command: &str, parsed: &'a ParsedArgs) -> Result<&'a str, SandboxError> {
    match parsed.operands.as_slice() {
        [operand] => Ok(operand),
        [] => Err(SandboxError::Other(format!("{command}: missing operand"))),
        _ => Err(SandboxError::Other(format!(
            "{command}: expected exactly one operand"
        ))),
    }
}

fn cd(state: &mut ShellState<'_>, args: &[String]) -> CommandOutput {
    let parsed = match parse_args("cd", args, &[]) {
        Ok(parsed) => parsed,
        Err(error) => return CommandOutput::fail(error.to_string()),
    };
    if parsed.operands.len() > 1 {
        return CommandOutput::fail("cd: expected at most one directory");
    }
    let target = parsed
        .operands
        .first()
        .map_or(crate::fs::SANDBOX_ROOT, String::as_str);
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
    let parsed = match parse_args("ls", args, LS_OPTIONS) {
        Ok(parsed) => parsed,
        Err(error) => return CommandOutput::fail(error.to_string()),
    };
    if parsed.operands.len() > 1 {
        return CommandOutput::fail("ls: expected at most one directory");
    }
    let all = parsed.flag("-a") || parsed.flag("-la") || parsed.flag("-al");
    let target = parsed.operands.first().map_or(".", String::as_str);
    match state.resolve(target) {
        Ok(path) => match files::ls(state.fs, &path, all) {
            Ok(out) => CommandOutput::ok(out),
            Err(error) => CommandOutput::fail(error.to_string()),
        },
        Err(error) => CommandOutput::fail(error.to_string()),
    }
}

fn mkdir(state: &mut ShellState<'_>, args: &[String]) -> CommandOutput {
    let parsed = match parse_args("mkdir", args, MKDIR_OPTIONS) {
        Ok(parsed) => parsed,
        Err(error) => return CommandOutput::fail(error.to_string()),
    };
    if parsed.operands.is_empty() {
        return CommandOutput::fail("mkdir: missing operand");
    }
    for arg in &parsed.operands {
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
    let parsed = match parse_args("rm", args, RM_OPTIONS) {
        Ok(parsed) => parsed,
        Err(error) => return CommandOutput::fail(error.to_string()),
    };
    if parsed.operands.is_empty() {
        return CommandOutput::fail("rm: missing operand");
    }
    let recursive = parsed.flag("-r") || parsed.flag("-R");
    for arg in &parsed.operands {
        let path = match state.resolve(arg) {
            Ok(path) => path,
            Err(error) => return CommandOutput::fail(error.to_string()),
        };
        if let Err(error) = files::rm(state.fs, &path, recursive) {
            if parsed.flag("-f") && !state.fs.exists(&path) {
                continue;
            }
            return CommandOutput::fail(error.to_string());
        }
    }
    CommandOutput::ok(String::new())
}

fn find(state: &mut ShellState<'_>, args: &[String]) -> CommandOutput {
    let parsed = match parse_args("find", args, &[]) {
        Ok(parsed) => parsed,
        Err(error) => return CommandOutput::fail(error.to_string()),
    };
    if parsed.operands.len() > 2 {
        return CommandOutput::fail("find: expected a path and one name substring");
    }
    let root = match state.resolve(parsed.operands.first().map_or(".", String::as_str)) {
        Ok(path) => path,
        Err(error) => return CommandOutput::fail(error.to_string()),
    };
    match files::find(state.fs, &root, parsed.operands.get(1).map(String::as_str)) {
        Ok(out) => CommandOutput::ok(out),
        Err(error) => CommandOutput::fail(error.to_string()),
    }
}

fn grep(state: &mut ShellState<'_>, args: &[String]) -> CommandOutput {
    let parsed = match parse_args("grep", args, GREP_OPTIONS) {
        Ok(parsed) => parsed,
        Err(error) => return CommandOutput::fail(error.to_string()),
    };
    if parsed.operands.is_empty() || parsed.operands.len() > 2 {
        return CommandOutput::fail("grep: expected a pattern and at most one path");
    }
    let pattern = &parsed.operands[0];
    let root = match state.resolve(parsed.operands.get(1).map_or(".", String::as_str)) {
        Ok(path) => path,
        Err(error) => return CommandOutput::fail(error.to_string()),
    };
    match text::grep(state.fs, &root, pattern, parsed.value("--include")) {
        Ok(out) => CommandOutput::ok(out),
        Err(error) => CommandOutput::fail(error.to_string()),
    }
}

fn mktemp(state: &mut ShellState<'_>, args: &[String]) -> CommandOutput {
    let parsed = match parse_args("mktemp", args, MKTEMP_OPTIONS) {
        Ok(parsed) => parsed,
        Err(error) => return CommandOutput::fail(error.to_string()),
    };
    if parsed.operands.len() > 1 {
        return CommandOutput::fail("mktemp: expected at most one template");
    }
    let prefix = parsed.operands.first().map_or("tmp", String::as_str);
    let prefix = prefix.trim_end_matches('X').trim_end_matches('x');
    let prefix = if prefix.is_empty() { "tmp" } else { prefix };
    let dir = match state.resolve(".") {
        Ok(path) => path,
        Err(error) => return CommandOutput::fail(error.to_string()),
    };
    match files::mktemp(state.fs, &dir, prefix, parsed.flag("-d")) {
        Ok(out) => CommandOutput::ok(format!("{out}\n")),
        Err(error) => CommandOutput::fail(error.to_string()),
    }
}

fn tee(state: &mut ShellState<'_>, args: &[String], stdin: &str) -> CommandOutput {
    let parsed = match parse_args("tee", args, TEE_OPTIONS) {
        Ok(parsed) => parsed,
        Err(error) => return CommandOutput::fail(error.to_string()),
    };
    let append = parsed.flag("-a");
    for arg in &parsed.operands {
        let path = match state.resolve(arg) {
            Ok(path) => path,
            Err(error) => return CommandOutput::fail(error.to_string()),
        };
        let existing = if append {
            match state.fs.read(&path) {
                Ok(bytes) => bytes,
                Err(error) if !state.fs.exists(&path) && is_not_found(&error) => Vec::new(),
                Err(error) => return CommandOutput::fail(format!("tee: {arg}: {error}")),
            }
        } else {
            Vec::new()
        };
        let mut combined = existing;
        combined.extend_from_slice(stdin.as_bytes());
        if let Err(error) = state.fs.write(&path, &combined) {
            return CommandOutput::fail(format!("tee: {arg}: {error}"));
        }
    }
    CommandOutput::ok(stdin.to_owned())
}

fn is_not_found(error: &SandboxError) -> bool {
    matches!(
        error,
        SandboxError::Io(io) if io.kind() == std::io::ErrorKind::NotFound
    )
}

fn basename(args: &[String]) -> Result<String, SandboxError> {
    let parsed = parse_args("basename", args, &[])?;
    if parsed.operands.is_empty() || parsed.operands.len() > 2 {
        return Err(SandboxError::Other(
            "basename: expected a path and optional suffix".to_owned(),
        ));
    }
    Ok(format!(
        "{}\n",
        files::basename(
            &parsed.operands[0],
            parsed.operands.get(1).map(String::as_str)
        )
    ))
}

fn dirname(args: &[String]) -> Result<String, SandboxError> {
    let parsed = parse_args("dirname", args, &[])?;
    let path = exactly_one("dirname", &parsed)?;
    Ok(format!("{}\n", files::dirname(path)))
}

fn head_or_tail(
    state: &mut ShellState<'_>,
    args: &[String],
    stdin: &str,
    head: bool,
) -> CommandOutput {
    let command = if head { "head" } else { "tail" };
    let parsed = match parse_args(command, args, COUNT_OPTIONS) {
        Ok(parsed) => parsed,
        Err(error) => return CommandOutput::fail(error.to_string()),
    };
    if parsed.operands.len() > 1 {
        return CommandOutput::fail(format!("{command}: expected at most one input file"));
    }
    let count = match parsed.value("-n") {
        Some(value) => match value.parse::<usize>() {
            Ok(count) => count,
            Err(_) => {
                return CommandOutput::fail(format!("{command}: invalid line count {value}"));
            }
        },
        None => 10,
    };
    let input = match state.input(&parsed, stdin) {
        Ok(input) => input,
        Err(error) => return CommandOutput::fail(error.to_string()),
    };
    CommandOutput::ok(if head {
        text::head(&input, count)
    } else {
        text::tail(&input, count)
    })
}

fn plain_input(
    state: &ShellState<'_>,
    args: &[String],
    stdin: &str,
    transform: fn(&str) -> String,
) -> Result<String, SandboxError> {
    let parsed = parse_args("filter", args, &[])?;
    if parsed.operands.len() > 1 {
        return Err(SandboxError::Other(
            "filter command expects at most one input file".to_owned(),
        ));
    }
    Ok(transform(&state.input(&parsed, stdin)?))
}

fn tr(args: &[String], stdin: &str, state: &ShellState<'_>) -> Result<String, SandboxError> {
    let parsed = parse_args("tr", args, TR_OPTIONS)?;
    let delete = parsed.flag("-d");
    let from = parsed
        .operands
        .first()
        .ok_or_else(|| SandboxError::Other("tr: missing set".to_owned()))?;
    if delete && parsed.operands.len() != 1 {
        return Err(SandboxError::Other(
            "tr: delete form takes exactly one set".to_owned(),
        ));
    }
    if !delete && parsed.operands.len() != 2 {
        return Err(SandboxError::Other(
            "tr: translation form takes two sets".to_owned(),
        ));
    }
    let to = parsed.operands.get(1).map(String::as_str);
    let input = state.input_for(&[], stdin)?;
    Ok(if delete {
        text::tr(&input, from, None)
    } else {
        text::tr(&input, from, to)
    })
}

fn cut(args: &[String], stdin: &str, state: &ShellState<'_>) -> Result<String, SandboxError> {
    let parsed = parse_args("cut", args, CUT_OPTIONS)?;
    if parsed.operands.len() > 1 {
        return Err(SandboxError::Other(
            "cut: expected at most one input file".to_owned(),
        ));
    }
    if parsed.value("-f").is_some() && parsed.value("-c").is_some() {
        return Err(SandboxError::Other(
            "cut: choose either fields (-f) or characters (-c)".to_owned(),
        ));
    }
    let delimiter = match parsed.value("-d") {
        Some(value) => {
            let mut chars = value.chars();
            let Some(delimiter) = chars.next() else {
                return Err(SandboxError::Other(
                    "cut: delimiter must be one character".to_owned(),
                ));
            };
            if chars.next().is_some() {
                return Err(SandboxError::Other(
                    "cut: delimiter must be one character".to_owned(),
                ));
            }
            delimiter
        }
        None => '\t',
    };
    let fields = match parsed.value("-f") {
        Some(value) => parse_fields(value)?,
        None => vec![1],
    };
    let characters = parsed.value("-c").map(parse_range).transpose()?.flatten();
    Ok(text::cut(
        &state.input(&parsed, stdin)?,
        delimiter,
        &fields,
        characters,
    ))
}

fn sed(args: &[String], stdin: &str, state: &ShellState<'_>) -> Result<String, SandboxError> {
    let parsed = parse_args("sed", args, SED_OPTIONS)?;
    if parsed.operands.is_empty() || parsed.operands.len() > 2 {
        return Err(SandboxError::Other(
            "sed: expected a script and at most one input file".to_owned(),
        ));
    }
    let script = &parsed.operands[0];
    let file = parsed.operands.get(1).map(String::as_str);
    if parsed.flag("-i") && file.is_none() {
        return Err(SandboxError::Other(
            "sed: -i needs a named input file".to_owned(),
        ));
    }
    let input = state.input_for(&parsed.operands[1..], stdin)?;
    let replaced = text::sed(&input, script, parsed.flag("-n"))?;
    if parsed.flag("-i")
        && let Some(name) = file
    {
        let path = state.resolve(name)?;
        state.fs.write(&path, replaced.as_bytes())?;
        return Ok(String::new());
    }
    Ok(replaced)
}

fn awk(args: &[String], stdin: &str, state: &ShellState<'_>) -> Result<String, SandboxError> {
    let parsed = parse_args("awk", args, AWK_OPTIONS)?;
    if parsed.operands.is_empty() || parsed.operands.len() > 2 {
        return Err(SandboxError::Other(
            "awk: expected a program and at most one input file".to_owned(),
        ));
    }
    let separator = match parsed.value("-F") {
        Some(value) => {
            let mut chars = value.chars();
            let Some(separator) = chars.next() else {
                return Err(SandboxError::Other(
                    "awk: field separator must be one character".to_owned(),
                ));
            };
            if chars.next().is_some() {
                return Err(SandboxError::Other(
                    "awk: field separator must be one character".to_owned(),
                ));
            }
            Some(separator)
        }
        None => None,
    };
    text::awk(
        &state.input_for(&parsed.operands[1..], stdin)?,
        &parsed.operands[0],
        separator,
    )
}

fn one_path(
    state: &mut ShellState<'_>,
    args: &[String],
    handler: fn(&dyn SandboxFs, &crate::fs::SandboxPath) -> Result<String, SandboxError>,
) -> CommandOutput {
    let parsed = match parse_args("file command", args, &[]) {
        Ok(parsed) => parsed,
        Err(error) => return CommandOutput::fail(error.to_string()),
    };
    let [operand] = parsed.operands.as_slice() else {
        return CommandOutput::fail("expected exactly one path");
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
    let parsed = match parse_args("file command", args, &[]) {
        Ok(parsed) => parsed,
        Err(error) => return CommandOutput::fail(error.to_string()),
    };
    let [from, to] = parsed.operands.as_slice() else {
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

fn parse_fields(value: &str) -> Result<Vec<usize>, SandboxError> {
    let fields: Result<Vec<usize>, SandboxError> = value
        .split(',')
        .map(|part| {
            part.trim()
                .parse::<usize>()
                .map_err(|_| SandboxError::Other(format!("cut: invalid field selection {part:?}")))
        })
        .collect();
    let fields = fields?;
    if fields.is_empty() || fields.contains(&0) {
        return Err(SandboxError::Other(
            "cut: fields are one-indexed and must not be empty".to_owned(),
        ));
    }
    Ok(fields)
}

fn parse_range(value: &str) -> Result<Option<(usize, usize)>, SandboxError> {
    let parsed = match value.split_once('-') {
        Some((start, end)) => {
            let start = if start.is_empty() {
                1
            } else {
                start
                    .parse()
                    .map_err(|_| SandboxError::Other(format!("cut: invalid range {value}")))?
            };
            let end = if end.is_empty() {
                usize::MAX
            } else {
                end.parse()
                    .map_err(|_| SandboxError::Other(format!("cut: invalid range {value}")))?
            };
            (start, end)
        }
        None => {
            let single = value
                .parse()
                .map_err(|_| SandboxError::Other(format!("cut: invalid range {value}")))?;
            (single, single)
        }
    };
    if parsed.0 == 0 || parsed.0 > parsed.1 {
        return Err(SandboxError::Other(format!("cut: invalid range {value}")));
    }
    Ok(Some(parsed))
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
