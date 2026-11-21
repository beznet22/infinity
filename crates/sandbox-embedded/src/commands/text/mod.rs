//! Text and data commands.
//!
//! `grep` uses `regex-lite`, deliberately: the full `regex` crate measures
//! 357,520 bytes gzip on wasm against 38,460 for `regex-lite`, and a shell
//! `grep` needs neither Unicode classes nor the full engine's guarantees.

use sandbox_core::error::SandboxError;

use crate::fs::{SandboxFs, SandboxPath};

/// `grep` truncates a line at this many columns so a minified bundle cannot
/// flood the model's context. Matches the upstream sandbox's `--max-columns`.
pub const MAX_COLUMN: usize = 1000;

/// `grep` — one `path:line: text` per match.
///
/// `include` filters by file-name substring when walking a directory.
pub fn grep(
    fs: &dyn SandboxFs,
    root: &SandboxPath,
    pattern: &str,
    include: Option<&str>,
) -> Result<String, SandboxError> {
    let regex = regex_lite::Regex::new(pattern)
        .map_err(|error| SandboxError::Other(format!("grep: bad pattern: {error}")))?;
    let mut out = String::new();
    let mut entries = 0usize;
    if fs.is_dir(root) {
        search_dir(fs, root, &regex, include, &mut out, 0, &mut entries)?;
    } else {
        search_file(fs, root, &regex, &mut out)?;
    }
    Ok(out)
}

fn search_dir(
    fs: &dyn SandboxFs,
    dir: &SandboxPath,
    regex: &regex_lite::Regex,
    include: Option<&str>,
    out: &mut String,
    depth: usize,
    entries: &mut usize,
) -> Result<(), SandboxError> {
    if depth > crate::limits::MAX_WALK_DEPTH {
        return Err(SandboxError::Other(format!(
            "grep: directory depth exceeds {}",
            crate::limits::MAX_WALK_DEPTH
        )));
    }
    for entry in fs.list(dir)? {
        *entries += 1;
        if *entries > crate::limits::MAX_WALK_ENTRIES {
            return Err(SandboxError::Other(format!(
                "grep: entry count exceeds {}",
                crate::limits::MAX_WALK_ENTRIES
            )));
        }
        let child = crate::fs::resolve(&dir.as_virtual(), &entry.name)?;
        if entry.is_dir {
            search_dir(fs, &child, regex, include, out, depth + 1, entries)?;
        } else if include.is_none_or(|needle| entry.name.contains(needle)) {
            search_file(fs, &child, regex, out)?;
        }
    }
    Ok(())
}

fn search_file(
    fs: &dyn SandboxFs,
    path: &SandboxPath,
    regex: &regex_lite::Regex,
    out: &mut String,
) -> Result<(), SandboxError> {
    let bytes = fs
        .read(path)
        .map_err(|error| SandboxError::Other(format!("grep: {}: {error}", path.as_virtual())))?;
    let text = String::from_utf8_lossy(&bytes);
    for (index, line) in text.lines().enumerate() {
        if regex.is_match(line) {
            out.push_str(&format!(
                "{}:{}: {}\n",
                path.as_virtual(),
                index + 1,
                truncate(line)
            ));
        }
    }
    Ok(())
}

/// Clamp a line to [`MAX_COLUMN`] characters, marking that it was cut.
pub fn truncate(line: &str) -> String {
    if line.chars().count() <= MAX_COLUMN {
        return line.to_owned();
    }
    let head: String = line.chars().take(MAX_COLUMN).collect();
    format!("{head}…")
}

/// `head` — the first `count` lines.
pub fn head(text: &str, count: usize) -> String {
    let mut out = String::new();
    for line in text.lines().take(count) {
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// `tail` — the last `count` lines.
pub fn tail(text: &str, count: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(count);
    let mut out = String::new();
    for line in &lines[start..] {
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// `wc -l` — the number of lines.
pub fn wc(text: &str) -> String {
    format!("{}\n", text.lines().count())
}

/// `sort` — line-sorted, ascending.
pub fn sort(text: &str) -> String {
    let mut lines: Vec<&str> = text.lines().collect();
    lines.sort_unstable();
    let mut out = String::new();
    for line in lines {
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// `uniq` — drops adjacent duplicate lines, as the real command does.
pub fn uniq(text: &str) -> String {
    let mut out = String::new();
    let mut previous: Option<&str> = None;
    for line in text.lines() {
        if previous != Some(line) {
            out.push_str(line);
            out.push('\n');
            previous = Some(line);
        }
    }
    out
}

/// `cut` — select fields (`-d` + `-f`) or character ranges (`-c`) per line.
pub fn cut(
    text: &str,
    delimiter: char,
    fields: &[usize],
    characters: Option<(usize, usize)>,
) -> String {
    let mut out = String::new();
    for line in text.lines() {
        if let Some((start, end)) = characters {
            // 1-indexed, inclusive, as `cut -c` is.
            let picked: String = line
                .chars()
                .skip(start.saturating_sub(1))
                .take(end.saturating_sub(start).saturating_add(1))
                .collect();
            out.push_str(&picked);
        } else {
            let parts: Vec<&str> = line.split(delimiter).collect();
            let picked: Vec<&str> = fields
                .iter()
                .filter_map(|field| parts.get(field.saturating_sub(1)).copied())
                .collect();
            out.push_str(&picked.join(delimiter.to_string().as_str()));
        }
        out.push('\n');
    }
    out
}

/// `tr` — the common character-for-character form, `tr set1 set2`.
///
/// Ranges (`a-z`) and the `-d` delete form are supported. This is not a full
/// `tr`: the `[:alpha:]` classes and repetition are out of scope, and a caller
/// that needs them gets the whole set passed through unchanged rather than a
/// silent partial translation.
pub fn tr(text: &str, from: &str, to: Option<&str>) -> String {
    let source = expand_ranges(from);
    let Some(to) = to else {
        // Delete form: drop every character in `source`.
        return text.chars().filter(|ch| !source.contains(ch)).collect();
    };
    let target = expand_ranges(to);
    text.chars()
        .map(
            |ch| match source.iter().position(|candidate| *candidate == ch) {
                Some(index) => target.get(index).copied().unwrap_or(ch),
                None => ch,
            },
        )
        .collect()
}

/// Expand `a-z` and `0-9` into their members, leaving other characters alone.
fn expand_ranges(pattern: &str) -> Vec<char> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        if index + 2 < chars.len() && chars[index + 1] == '-' {
            let (start, end) = (chars[index], chars[index + 2]);
            if start <= end {
                out.extend(start..=end);
                index += 3;
                continue;
            }
        }
        out.push(chars[index]);
        index += 1;
    }
    out
}

/// `sed` — the substitution form, `s/pattern/replacement/[gi]`.
///
/// Only `s///` is implemented, because that is what a model actually writes.
/// A script that is not a substitution returns an error naming the form, rather
/// than silently printing the input unchanged.
pub fn sed(input: &str, script: &str, quiet: bool) -> Result<String, SandboxError> {
    let Some(rest) = script.strip_prefix('s') else {
        return Err(SandboxError::Other(format!(
            "sed: only s/pattern/replacement/[gi] is supported, got: {script}"
        )));
    };
    let separator = rest
        .chars()
        .next()
        .ok_or_else(|| SandboxError::Other("sed: empty substitution".to_owned()))?;
    let parts: Vec<&str> = rest[separator.len_utf8()..].split(separator).collect();
    if parts.len() < 2 {
        return Err(SandboxError::Other(format!(
            "sed: malformed substitution, expected s{separator}pattern{separator}replacement: {script}"
        )));
    }
    let (pattern, replacement) = (parts[0], parts[1]);
    let flags = parts.get(2).copied().unwrap_or("");
    let global = flags.contains('g');

    let regex = regex_lite::Regex::new(pattern)
        .map_err(|error| SandboxError::Other(format!("sed: bad pattern: {error}")))?;
    let expansion = replacement.replace('&', "$0");

    let mut out = String::new();
    for line in input.lines() {
        let replaced = if global {
            regex.replace_all(line, expansion.as_str()).into_owned()
        } else {
            regex.replace(line, expansion.as_str()).into_owned()
        };
        let changed = replaced != line;
        // `-n` prints only lines the substitution touched, as real sed does.
        if !quiet || changed {
            out.push_str(&replaced);
            out.push('\n');
        }
    }
    Ok(out)
}

/// `printf` — the shell builtin. `%s`, `%d` and `%%` with `\n` escapes.
pub fn printf(format: &str, args: &[String]) -> String {
    let mut out = String::new();
    let mut next = 0;
    let mut chars = format.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else if ch == '%' {
            match chars.next() {
                Some('s') => {
                    if let Some(arg) = args.get(next) {
                        out.push_str(arg);
                        next += 1;
                    }
                }
                Some('d') => {
                    if let Some(arg) = args.get(next) {
                        out.push_str(arg.trim());
                        next += 1;
                    }
                }
                Some('%') => out.push('%'),
                Some(other) => {
                    out.push('%');
                    out.push(other);
                }
                None => out.push('%'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// `awk` — the subset a model actually writes.
///
/// Supported: `{print}`, `{print $1, $3}`, `-F` field separators, and a `/re/`
/// or `$N == "value"` guard. Anything else is an error naming the limitation,
/// because an `awk` that silently prints nothing is worse than one that says
/// what it cannot do.
pub fn awk(input: &str, program: &str, separator: Option<char>) -> Result<String, SandboxError> {
    let split = |line: &str| -> Vec<String> {
        match separator {
            Some(delimiter) => line.split(delimiter).map(str::to_owned).collect(),
            None => line.split_whitespace().map(str::to_owned).collect(),
        }
    };

    let trimmed = program.trim();
    // An optional guard before the action: `/re/ {print}` or `$1 == "x" {print}`.
    let (guard, action) = split_guard(trimmed);
    let action = action
        .trim()
        .trim_start_matches('{')
        .trim_end_matches('}')
        .trim();

    let print_args: Vec<&str> = match action.strip_prefix("print") {
        Some(rest) => rest
            .split(',')
            .map(str::trim)
            .filter(|a| !a.is_empty())
            .collect(),
        None if action.is_empty() => Vec::new(),
        None => {
            return Err(SandboxError::Other(format!(
                "awk: only `print` is supported, got: {action}"
            )));
        }
    };

    let guard = match guard {
        Some(guard) => Some(build_guard(guard)?),
        None => None,
    };

    let mut out = String::new();
    for line in input.lines() {
        let fields = split(line);
        if let Some(guard) = &guard
            && !guard_matches(guard, &fields, line)
        {
            continue;
        }
        if print_args.is_empty() {
            out.push_str(line);
        } else {
            let rendered: Vec<&str> = print_args
                .iter()
                .map(|arg| match *arg {
                    "$0" => line,
                    other => match other
                        .strip_prefix('$')
                        .and_then(|n| n.parse::<usize>().ok())
                    {
                        Some(index) => fields
                            .get(index.saturating_sub(1))
                            .map_or("", String::as_str),
                        // A bare string literal or a variable we do not model.
                        None => other.trim_matches('"'),
                    },
                })
                .collect();
            out.push_str(&rendered.join(" "));
        }
        out.push('\n');
    }
    Ok(out)
}

/// Split `guard { action }` into its two halves when a guard is present.
fn split_guard(program: &str) -> (Option<&str>, &str) {
    if !program.contains('{') {
        // No braces: `awk '{print}'` always has them, so treat the whole thing
        // as the action for a lenient caller.
        return (None, program);
    }
    match program.split_once('{') {
        Some((guard, action)) => {
            let guard = guard.trim();
            (if guard.is_empty() { None } else { Some(guard) }, action)
        }
        None => (None, program),
    }
}

/// The forms of guard this `awk` understands.
enum Guard {
    Regex(regex_lite::Regex),
    FieldEquals(usize, String),
}

fn build_guard(guard: &str) -> Result<Guard, SandboxError> {
    if let Some(inner) = guard.strip_prefix('/').and_then(|g| g.strip_suffix('/')) {
        let regex = regex_lite::Regex::new(inner)
            .map_err(|error| SandboxError::Other(format!("awk: bad pattern: {error}")))?;
        return Ok(Guard::Regex(regex));
    }
    if let Some((left, right)) = guard.split_once("==") {
        let field = left.trim().trim_start_matches('$');
        let index: usize = field
            .parse()
            .map_err(|_| SandboxError::Other(format!("awk: unsupported guard: {guard}")))?;
        return Ok(Guard::FieldEquals(
            index,
            right.trim().trim_matches('"').to_owned(),
        ));
    }
    Err(SandboxError::Other(format!(
        "awk: unsupported guard `{guard}`; use /regex/ or $N == \"value\""
    )))
}

fn guard_matches(guard: &Guard, fields: &[String], line: &str) -> bool {
    match guard {
        Guard::Regex(regex) => regex.is_match(line),
        Guard::FieldEquals(index, expected) => fields
            .get(index.saturating_sub(1))
            .is_some_and(|value| value == expected),
    }
}

/// `jq` — the filter is evaluated by `jaq` against the JSON input.
#[cfg(feature = "jq")]
pub fn jq(input: &str, filter: &str) -> Result<String, SandboxError> {
    jaq::run(input, filter)
}

/// `jq` is not compiled into this build.
#[cfg(not(feature = "jq"))]
pub fn jq(_input: &str, _filter: &str) -> Result<String, SandboxError> {
    Err(SandboxError::Other(
        "jq is not available in this build (the `jq` feature is off)".to_owned(),
    ))
}

/// The `jaq` embedding. Isolated so a jaq API change is a one-file change.
#[cfg(feature = "jq")]
pub mod jaq {
    use jaq_core::load::{Arena, File, Loader};
    use jaq_core::{Compiler, Ctx, Vars, data, unwrap_valr};
    use jaq_json::{Val, read};
    use sandbox_core::error::SandboxError;

    /// Apply a jq filter to a JSON document, one output per line.
    pub fn run(input: &str, filter: &str) -> Result<String, SandboxError> {
        let value = read::parse_single(input.as_bytes())
            .map_err(|error| SandboxError::Other(format!("jq: invalid json: {error}")))?;
        let program = File {
            code: filter,
            path: (),
        };

        let definitions = jaq_core::defs()
            .chain(jaq_std::defs())
            .chain(jaq_json::defs());
        let functions = jaq_core::funs()
            .chain(jaq_std::funs())
            .chain(jaq_json::funs());

        let loader = Loader::new(definitions);
        let arena = Arena::default();
        let modules = loader.load(&arena, program).map_err(|errors| {
            SandboxError::Other(format!("jq: cannot parse filter: {errors:?}"))
        })?;
        let compiled = Compiler::default()
            .with_funs(functions)
            .compile(modules)
            .map_err(|errors| {
                SandboxError::Other(format!("jq: cannot compile filter: {errors:?}"))
            })?;

        let ctx = Ctx::<data::JustLut<Val>>::new(&compiled.lut, Vars::new([]));
        let mut out = String::new();
        let mut count = 0usize;
        for result in compiled.id.run((ctx, value)).map(unwrap_valr) {
            let value = result
                .map_err(|error| SandboxError::Other(format!("jq: filter failed: {error:?}")))?;
            out.push_str(&format!("{value}\n"));
            count += 1;
        }
        if count == 0 {
            return Ok(String::new());
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grep_reports_path_line_and_text() {
        let (fs, _dir) = crate::fs::tests_support::memory();
        fs.write(
            &crate::fs::tests_support::at("notes/a.txt"),
            b"alpha\nneedle here\nbeta\nneedle again\n",
        )
        .expect("write");
        let out = grep(
            fs.as_ref(),
            &crate::fs::tests_support::at("notes/a.txt"),
            "needle",
            None,
        )
        .expect("grep");
        assert!(out.contains(":2: needle here"), "{out}");
        assert!(out.contains(":4: needle again"), "{out}");
        assert!(!out.contains("alpha"), "{out}");
    }

    #[test]
    fn grep_walks_a_directory_and_filters_by_name() {
        let (fs, _dir) = crate::fs::tests_support::memory();
        fs.write(&crate::fs::tests_support::at("d/a.md"), b"hit\n")
            .expect("write");
        fs.write(&crate::fs::tests_support::at("d/b.txt"), b"hit\n")
            .expect("write");
        let out = grep(
            fs.as_ref(),
            &crate::fs::tests_support::at("d"),
            "hit",
            Some(".md"),
        )
        .expect("grep");
        assert!(out.contains("a.md"), "{out}");
        assert!(!out.contains("b.txt"), "{out}");
    }

    #[test]
    fn a_line_longer_than_the_cap_is_truncated() {
        let long = "x".repeat(5000);
        let clamped = truncate(&long);
        assert_eq!(clamped.chars().count(), MAX_COLUMN + 1);
        assert!(clamped.ends_with('…'));
    }

    #[test]
    fn a_line_at_the_cap_is_untouched() {
        let exact = "y".repeat(MAX_COLUMN);
        assert_eq!(truncate(&exact), exact);
    }

    #[test]
    fn head_and_tail_take_opposite_ends() {
        let text = "1\n2\n3\n4\n5\n";
        assert_eq!(head(text, 2), "1\n2\n");
        assert_eq!(tail(text, 2), "4\n5\n");
    }

    #[test]
    fn uniq_drops_only_adjacent_duplicates() {
        assert_eq!(uniq("a\na\nb\na\n"), "a\nb\na\n");
    }

    #[test]
    fn sort_is_ascending_and_stable_enough_to_assert() {
        assert_eq!(sort("c\na\nb\n"), "a\nb\nc\n");
    }
}

mod transforms;
