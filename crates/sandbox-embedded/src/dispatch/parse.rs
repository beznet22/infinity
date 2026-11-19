//! Shell parsing: splitting a command line into stages and redirects.
//!
//! Separated from [`crate::dispatch`] because "where does `|` end" and "what is
//! a redirect target" are independent of which commands exist. All of it is
//! quote-aware: a `|` inside `'...'` is data, not a pipe.

use crate::fs::{SandboxPath, resolve};

/// Where a command's output goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Redirect {
    /// Print to the caller.
    None,
    /// Replace the file's contents.
    Truncate(SandboxPath),
    /// Append to the file.
    Append(SandboxPath),
}

/// Split on a separator that is not inside single or double quotes.
pub fn split_top_level(input: &str, separator: char) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        match quote {
            Some(open) if ch == open => {
                quote = None;
                current.push(ch);
            }
            Some(_) => current.push(ch),
            None if ch == '\'' || ch == '"' => {
                quote = Some(ch);
                current.push(ch);
            }
            None if ch == separator => {
                // `&&` is two separators; consume the pair so it is one split.
                if separator == '&' && chars.peek() == Some(&'&') {
                    chars.next();
                }
                parts.push(current.clone());
                current.clear();
            }
            None => current.push(ch),
        }
    }
    parts.push(current);
    parts
}

/// Pull a trailing `>` or `>>` target off a stage.
///
/// Returns the command with the redirect removed. A target that cannot be
/// resolved inside the sandbox is left in the command text, so it fails as an
/// ordinary argument error rather than being silently dropped.
pub fn extract_redirect(cwd: &str, stage: &str) -> (String, Redirect) {
    let mut quote: Option<char> = None;
    let bytes: Vec<(usize, char)> = stage.char_indices().collect();
    let mut index = None;
    let mut append = false;
    for (position, (offset, ch)) in bytes.iter().enumerate() {
        match quote {
            Some(open) if *ch == open => quote = None,
            Some(_) => {}
            None if *ch == '\'' || *ch == '"' => quote = Some(*ch),
            None if *ch == '>' => {
                // The first unquoted `>` starts the redirect; `>>` is one
                // operator, not two, so stop looking once it is found.
                index = Some((position, *offset));
                append = bytes
                    .get(position + 1)
                    .is_some_and(|(_, next)| *next == '>');
                break;
            }
            None => {}
        }
    }

    let Some((position, offset)) = index else {
        return (stage.to_owned(), Redirect::None);
    };
    let skip = if append { 2 } else { 1 };
    let command = stage[..offset].trim().to_owned();
    let target: String = bytes[position + skip..]
        .iter()
        .map(|(_, ch)| *ch)
        .collect::<String>()
        .trim()
        .to_owned();

    if target.is_empty() {
        return (command, Redirect::None);
    }
    match resolve(cwd, &target) {
        Ok(path) if append => (command, Redirect::Append(path)),
        Ok(path) => (command, Redirect::Truncate(path)),
        Err(_) => (stage.to_owned(), Redirect::None),
    }
}

/// Everything in `args` that is not an option, in order.
pub fn operands(args: &[String]) -> Vec<&String> {
    args.iter().filter(|arg| !arg.starts_with('-')).collect()
}

/// Operands once flag values are removed, so `head -n 5 file.txt` yields only
/// `file.txt` and `5` is not mistaken for a filename.
pub fn operands_after_flags(args: &[String], flags_with_values: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if flags_with_values.contains(&arg.as_str()) {
            // Skip the flag and its value.
            index += 2;
            continue;
        }
        if !arg.starts_with('-') {
            out.push(arg.clone());
        }
        index += 1;
    }
    out
}

/// The value of a flag that takes one, as in `-n 5` or `-d ,`.
///
/// Returns the value and the number of extra tokens it consumed, so a caller
/// can advance past it and not mistake `5` for a filename.
pub fn flag_value<'a>(args: &'a [String], flag: &str) -> Option<(&'a str, usize)> {
    let position = args.iter().position(|arg| arg == flag)?;
    let value = args.get(position + 1)?;
    Some((value.as_str(), 2))
}

/// Read a sandbox file as text, or empty when it is missing.
pub fn read_or_empty(fs: &dyn crate::fs::SandboxFs, cwd: &str, name: &str) -> String {
    resolve(cwd, name)
        .and_then(|path| fs.read(&path))
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pipe_outside_quotes_splits_stages() {
        assert_eq!(split_top_level("a | b | c", '|'), vec!["a ", " b ", " c"]);
    }

    #[test]
    fn a_pipe_inside_quotes_does_not_split() {
        assert_eq!(split_top_level("echo 'a|b'", '|'), vec!["echo 'a|b'"]);
    }

    #[test]
    fn a_double_ampersand_is_one_split() {
        assert_eq!(split_top_level("a && b", '&'), vec!["a ", " b"]);
    }

    #[test]
    fn a_redirect_target_is_pulled_off_and_resolved() {
        let (command, redirect) = extract_redirect("/workspace", "echo hi > notes.txt");
        assert_eq!(command, "echo hi");
        match redirect {
            Redirect::Truncate(path) => assert_eq!(path.as_virtual(), "/workspace/notes.txt"),
            other => panic!("expected Truncate, got {other:?}"),
        }
    }

    #[test]
    fn an_append_redirect_is_distinguished_from_truncate() {
        let (_, redirect) = extract_redirect("/workspace", "echo hi >> log.txt");
        assert!(matches!(redirect, Redirect::Append(_)), "{redirect:?}");
    }

    #[test]
    fn a_quoted_greater_than_is_not_a_redirect() {
        let (command, redirect) = extract_redirect("/workspace", "echo 'a > b'");
        assert_eq!(command, "echo 'a > b'");
        assert_eq!(redirect, Redirect::None);
    }

    #[test]
    fn a_redirect_that_escapes_the_sandbox_is_left_as_an_argument() {
        let (_, redirect) = extract_redirect("/workspace", "echo hi > ../outside.txt");
        assert_eq!(redirect, Redirect::None);
    }

    #[test]
    fn operands_drop_options_and_flag_value_finds_numbers() {
        let args: Vec<String> = ["-n", "5", "file.txt"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(operands(&args), vec!["5", "file.txt"]);
        assert_eq!(flag_value(&args, "-n").map(|(v, _)| v), Some("5"));
    }
}
