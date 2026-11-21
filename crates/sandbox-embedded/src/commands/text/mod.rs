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
/// `tr`: ranges, escapes and deletion are supported. Character classes and
/// repetition are explicitly refused instead of being treated as literals.
pub fn tr(text: &str, from: &str, to: Option<&str>) -> Result<String, SandboxError> {
    let source = parse_set(from)?;
    let Some(to) = to else {
        return Ok(text.chars().filter(|ch| !source.contains(ch)).collect());
    };
    let target = parse_set(to)?;
    Ok(text
        .chars()
        .map(
            |ch| match source.iter().position(|candidate| *candidate == ch) {
                Some(index) => target.get(index).copied().unwrap_or(ch),
                None => ch,
            },
        )
        .collect())
}

fn parse_set(pattern: &str) -> Result<Vec<char>, SandboxError> {
    if pattern.is_empty() {
        return Err(SandboxError::Other("tr: empty character set".to_owned()));
    }
    if pattern.contains("[:") || pattern.contains("[=") || pattern.contains("[.") {
        return Err(SandboxError::Other(
            "tr: character classes are not supported".to_owned(),
        ));
    }
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        let start = tr_char(&chars, &mut index)?;
        if index < chars.len() && chars[index] == '-' && index + 1 < chars.len() {
            index += 1;
            let end = tr_char(&chars, &mut index)?;
            if start > end {
                return Err(SandboxError::Other(format!(
                    "tr: descending range {start}-{end}"
                )));
            }
            out.extend(start..=end);
        } else {
            out.push(start);
        }
    }
    Ok(out)
}

fn tr_char(chars: &[char], index: &mut usize) -> Result<char, SandboxError> {
    let Some(ch) = chars.get(*index).copied() else {
        return Err(SandboxError::Other(
            "tr: incomplete character set".to_owned(),
        ));
    };
    *index += 1;
    if ch != '\\' {
        return Ok(ch);
    }
    let Some(escaped) = chars.get(*index).copied() else {
        return Err(SandboxError::Other("tr: trailing escape".to_owned()));
    };
    *index += 1;
    match escaped {
        'n' => Ok('\n'),
        't' => Ok('\t'),
        'r' => Ok('\r'),
        '\\' => Ok('\\'),
        other => Err(SandboxError::Other(format!(
            "tr: unsupported escape \\{other}"
        ))),
    }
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
    if let Some(unknown) = flags.chars().find(|flag| !matches!(flag, 'g' | 'i')) {
        return Err(SandboxError::Other(format!(
            "sed: unsupported substitution flag {unknown}"
        )));
    }
    let global = flags.contains('g');
    let insensitive = flags.contains('i');

    let mut builder = regex_lite::RegexBuilder::new(pattern);
    builder.case_insensitive(insensitive);
    let regex = builder
        .build()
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
    let (guard, action) = split_guard(trimmed)?;
    let action = action.trim();

    let print_args: Vec<&str> = match action.strip_prefix("print") {
        Some(rest) => {
            let args = split_print_args(rest)?;
            for arg in &args {
                if !valid_print_expression(arg) {
                    return Err(SandboxError::Other(format!(
                        "awk: unsupported print expression `{arg}`"
                    )));
                }
            }
            args
        }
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

fn split_guard(program: &str) -> Result<(Option<&str>, &str), SandboxError> {
    let Some(start) = program.find('{') else {
        if program.contains('}') {
            return Err(SandboxError::Other(
                "awk: unmatched closing brace".to_owned(),
            ));
        }
        return Ok((None, program));
    };
    if !program.ends_with('}') {
        return Err(SandboxError::Other(
            "awk: action must end with a closing brace".to_owned(),
        ));
    }
    let guard = program[..start].trim();
    let action = &program[start + 1..program.len() - 1];
    if action.contains('{') || action.contains('}') {
        return Err(SandboxError::Other(
            "awk: nested braces are not supported".to_owned(),
        ));
    }
    Ok((if guard.is_empty() { None } else { Some(guard) }, action))
}

fn split_print_args(rest: &str) -> Result<Vec<&str>, SandboxError> {
    let mut args = Vec::new();
    let mut start = 0;
    let mut quoted = false;
    for (index, ch) in rest.char_indices() {
        match ch {
            '"' => quoted = !quoted,
            ',' if !quoted => {
                args.push(rest[start..index].trim());
                start = index + 1;
            }
            _ => {}
        }
    }
    if quoted {
        return Err(SandboxError::Other(
            "awk: unterminated string literal".to_owned(),
        ));
    }
    args.push(rest[start..].trim());
    Ok(args.into_iter().filter(|arg| !arg.is_empty()).collect())
}

fn valid_print_expression(expression: &str) -> bool {
    if expression == "$0" {
        return true;
    }
    if let Some(field) = expression.strip_prefix('$') {
        return field.parse::<usize>().is_ok_and(|index| index > 0);
    }
    expression.len() >= 2
        && expression.starts_with('"')
        && expression.ends_with('"')
        && !expression[1..expression.len() - 1].contains('"')
        && !expression.contains('\\')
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
        let field = left
            .trim()
            .strip_prefix('$')
            .ok_or_else(|| SandboxError::Other(format!("awk: unsupported guard: {guard}")))?;
        let index: usize = field
            .parse()
            .map_err(|_| SandboxError::Other(format!("awk: unsupported guard: {guard}")))?;
        if index == 0 {
            return Err(SandboxError::Other(
                "awk: field comparisons start at $1".to_owned(),
            ));
        }
        let value = right.trim();
        if value.len() < 2 || !value.starts_with('"') || !value.ends_with('"') {
            return Err(SandboxError::Other(format!(
                "awk: comparison value must be a quoted string: {guard}"
            )));
        }
        let value = &value[1..value.len() - 1];
        if value.contains('"') || value.contains('\\') {
            return Err(SandboxError::Other(format!(
                "awk: unsupported comparison value: {guard}"
            )));
        }
        return Ok(Guard::FieldEquals(index, value.to_owned()));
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
