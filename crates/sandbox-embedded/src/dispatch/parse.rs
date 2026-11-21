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

/// Split on a separator that is not quoted or backslash-escaped.
pub fn split_top_level(
    input: &str,
    separator: char,
) -> Result<Vec<String>, sandbox_core::error::SandboxError> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && quote != Some('\'') {
            current.push(ch);
            escaped = true;
            continue;
        }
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
                if separator == '&' {
                    if chars.next() != Some('&') {
                        return Err(sandbox_core::error::SandboxError::Other(
                            "shell: single `&` is not supported; use `&&`".to_owned(),
                        ));
                    }
                } else if separator == '|' && chars.peek() == Some(&'|') {
                    return Err(sandbox_core::error::SandboxError::Other(
                        "shell: `||` is not supported".to_owned(),
                    ));
                }
                parts.push(std::mem::take(&mut current));
            }
            None => current.push(ch),
        }
    }
    if escaped {
        return Err(sandbox_core::error::SandboxError::Other(
            "shell: trailing backslash".to_owned(),
        ));
    }
    if quote.is_some() {
        return Err(sandbox_core::error::SandboxError::Other(
            "shell: unterminated quote".to_owned(),
        ));
    }
    parts.push(current);
    Ok(parts)
}

/// Pull a trailing `>` or `>>` target off a stage.
///
/// Quoted or escaped `>` characters are data. A malformed, multi-word, or
/// escaping target is a typed error rather than an ordinary argument.
pub fn extract_redirect(
    cwd: &str,
    stage: &str,
) -> Result<(String, Redirect), sandbox_core::error::SandboxError> {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let bytes: Vec<(usize, char)> = stage.char_indices().collect();
    let mut found = None;
    for (index, (offset, ch)) in bytes.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if *ch == '\\' && quote != Some('\'') {
            escaped = true;
            continue;
        }
        match quote {
            Some(open) if *ch == open => quote = None,
            Some(_) => {}
            None if *ch == '\'' || *ch == '"' => quote = Some(*ch),
            None if *ch == '>' => {
                let append = bytes.get(index + 1).is_some_and(|(_, next)| *next == '>');
                found = Some((*offset, ch.len_utf8(), append));
                break;
            }
            None => {}
        }
    }

    let Some((operator_offset, operator_len, append)) = found else {
        return Ok((stage.to_owned(), Redirect::None));
    };
    let command = stage[..operator_offset].trim().to_owned();
    let target_start = operator_offset + operator_len + usize::from(append);
    let target = &stage[target_start..];
    if target.trim().is_empty() {
        return Err(sandbox_core::error::SandboxError::Other(
            "shell: redirect is missing a target".to_owned(),
        ));
    }
    let words = shell_words::split(target).map_err(|error| {
        sandbox_core::error::SandboxError::Other(format!(
            "shell: cannot parse redirect target: {error}"
        ))
    })?;
    let [target] = words.as_slice() else {
        return Err(sandbox_core::error::SandboxError::Other(
            "shell: redirect target must be exactly one word".to_owned(),
        ));
    };
    let path = resolve(cwd, target)?;
    Ok((
        command,
        if append {
            Redirect::Append(path)
        } else {
            Redirect::Truncate(path)
        },
    ))
}

/// One option a command accepts.
#[derive(Debug, Clone, Copy)]
pub struct OptionSpec {
    pub name: &'static str,
    pub takes_value: bool,
}

/// Options and operands after command-specific parsing.
#[derive(Debug, Default)]
pub struct ParsedArgs {
    flags: std::collections::BTreeSet<&'static str>,
    values: std::collections::BTreeMap<&'static str, String>,
    pub operands: Vec<String>,
}

impl ParsedArgs {
    pub fn flag(&self, name: &str) -> bool {
        self.flags.contains(name)
    }

    pub fn value(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(String::as_str)
    }
}

/// Parse options once, consuming their values instead of treating them as operands.
pub fn parse_args(
    command: &str,
    args: &[String],
    specs: &[OptionSpec],
) -> Result<ParsedArgs, sandbox_core::error::SandboxError> {
    let mut parsed = ParsedArgs::default();
    let mut index = 0;
    let mut literal = false;
    while index < args.len() {
        let arg = &args[index];
        if literal {
            parsed.operands.push(arg.clone());
            index += 1;
            continue;
        }
        if arg == "--" {
            literal = true;
            index += 1;
            continue;
        }
        if arg == "-" || !arg.starts_with('-') {
            parsed.operands.push(arg.clone());
            index += 1;
            continue;
        }
        let (name, attached) = arg
            .split_once('=')
            .map_or((arg.as_str(), None), |(name, value)| (name, Some(value)));
        let spec = specs.iter().find(|spec| spec.name == name).ok_or_else(|| {
            sandbox_core::error::SandboxError::Other(format!(
                "{command}: unsupported option {name}"
            ))
        })?;
        if spec.takes_value {
            let value = match attached {
                Some(value) => value.to_owned(),
                None => {
                    index += 1;
                    args.get(index).cloned().ok_or_else(|| {
                        sandbox_core::error::SandboxError::Other(format!(
                            "{command}: option {name} requires a value"
                        ))
                    })?
                }
            };
            parsed.values.insert(spec.name, value);
        } else if attached.is_some() {
            return Err(sandbox_core::error::SandboxError::Other(format!(
                "{command}: option {name} does not take a value"
            )));
        } else {
            parsed.flags.insert(spec.name);
        }
        index += 1;
    }
    Ok(parsed)
}

/// Read a sandbox file as text. Missing or unreadable files remain errors.
pub fn read_text(
    fs: &dyn crate::fs::SandboxFs,
    cwd: &str,
    name: &str,
) -> Result<String, sandbox_core::error::SandboxError> {
    let path = resolve(cwd, name)?;
    let bytes = fs
        .read(&path)
        .map_err(|error| sandbox_core::error::SandboxError::Other(format!("{name}: {error}")))?;
    if bytes.len() > crate::limits::MAX_TEXT_INPUT_BYTES {
        return Err(sandbox_core::error::SandboxError::Other(format!(
            "{name}: input exceeds {} bytes",
            crate::limits::MAX_TEXT_INPUT_BYTES
        )));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pipe_outside_quotes_splits_stages() {
        assert_eq!(
            split_top_level("a | b | c", '|').expect("split"),
            vec!["a ", " b ", " c"]
        );
    }

    #[test]
    fn a_pipe_inside_quotes_does_not_split() {
        assert_eq!(
            split_top_level("echo 'a|b'", '|').expect("split"),
            vec!["echo 'a|b'"]
        );
    }

    #[test]
    fn escaped_operators_are_data_and_single_ampersand_is_refused() {
        assert_eq!(
            split_top_level(r"echo a\|b", '|').expect("escaped pipe"),
            vec![r"echo a\|b"]
        );
        assert_eq!(
            split_top_level(r#"echo "a\|b""#, '|').expect("quoted pipe"),
            vec![r#"echo "a\|b""#]
        );
        assert!(split_top_level("a & b", '&').is_err());
        assert!(split_top_level("a || b", '|').is_err());
        assert!(split_top_level("echo 'unterminated", '|').is_err());
    }

    #[test]
    fn a_double_ampersand_is_one_split() {
        assert_eq!(
            split_top_level("a && b", '&').expect("split"),
            vec!["a ", " b"]
        );
    }

    #[test]
    fn a_redirect_target_is_pulled_off_and_resolved() {
        let (command, redirect) =
            extract_redirect("/workspace", "echo hi > notes.txt").expect("redirect");
        assert_eq!(command, "echo hi");
        match redirect {
            Redirect::Truncate(path) => assert_eq!(path.as_virtual(), "/workspace/notes.txt"),
            other => panic!("expected Truncate, got {other:?}"),
        }
    }

    #[test]
    fn an_append_redirect_is_distinguished_from_truncate() {
        let (_, redirect) = extract_redirect("/workspace", "echo hi >> log.txt").expect("redirect");
        assert!(matches!(redirect, Redirect::Append(_)), "{redirect:?}");
    }

    #[test]
    fn a_quoted_greater_than_is_not_a_redirect() {
        let (command, redirect) = extract_redirect("/workspace", "echo 'a > b'").expect("redirect");
        assert_eq!(command, "echo 'a > b'");
        assert_eq!(redirect, Redirect::None);
        let (command, redirect) = extract_redirect("/workspace", r"echo a\>b").expect("redirect");
        assert_eq!(command, r"echo a\>b");
        assert_eq!(redirect, Redirect::None);
    }

    #[test]
    fn malformed_and_escaping_redirects_are_errors() {
        assert!(extract_redirect("/workspace", "echo hi > ../outside.txt").is_err());
        assert!(extract_redirect("/workspace", "echo hi >").is_err());
        assert!(extract_redirect("/workspace", "echo hi > one two").is_err());
        let (command, redirect) =
            extract_redirect("/workspace", "echo hi > 'two words.txt'").expect("redirect");
        assert_eq!(command, "echo hi");
        match redirect {
            Redirect::Truncate(path) => {
                assert_eq!(path.as_virtual(), "/workspace/two words.txt");
            }
            other => panic!("expected Truncate, got {other:?}"),
        }
    }

    #[test]
    fn options_consume_their_values_once() {
        let args: Vec<String> = ["-n", "5", "file.txt"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let parsed = parse_args(
            "head",
            &args,
            &[OptionSpec {
                name: "-n",
                takes_value: true,
            }],
        )
        .expect("bug: parse head arguments");
        assert_eq!(parsed.value("-n"), Some("5"));
        assert_eq!(parsed.operands, ["file.txt"]);
    }

    #[test]
    fn option_values_that_start_with_a_hyphen_are_values() {
        let args: Vec<String> = ["-d", "-", "file.txt"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let parsed = parse_args(
            "cut",
            &args,
            &[OptionSpec {
                name: "-d",
                takes_value: true,
            }],
        )
        .expect("bug: parse cut arguments");
        assert_eq!(parsed.value("-d"), Some("-"));
        assert_eq!(parsed.operands, ["file.txt"]);
    }

    #[test]
    fn unknown_options_are_refused() {
        let args = vec!["--nope".to_owned()];
        assert!(parse_args("head", &args, &[]).is_err());
    }
}
