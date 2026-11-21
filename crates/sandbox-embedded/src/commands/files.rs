//! File and tree commands.
//!
//! Every command takes an already-resolved [`SandboxPath`] set and returns text
//! for stdout. Nothing here spawns a process; the "programs" are Rust functions
//! operating on [`SandboxFs`].

use sandbox_core::error::SandboxError;

use crate::fs::{SandboxFs, SandboxPath};

/// `ls` — one entry per line, directories suffixed with `/`.
pub fn ls(fs: &dyn SandboxFs, target: &SandboxPath, all: bool) -> Result<String, SandboxError> {
    if !fs.exists(target) {
        return Err(SandboxError::Other(format!("ls: {target}: no such file")));
    }
    if !fs.is_dir(target) {
        return Ok(format!("{}\n", target.file_name()));
    }
    let mut out = String::new();
    for entry in fs.list(target)? {
        if !all && entry.name.starts_with('.') {
            continue;
        }
        let suffix = if entry.is_dir { "/" } else { "" };
        out.push_str(&format!("{}{}\n", entry.name, suffix));
    }
    Ok(out)
}

/// `cat` — file contents verbatim.
pub fn cat(fs: &dyn SandboxFs, target: &SandboxPath) -> Result<String, SandboxError> {
    let bytes = fs.read(target)?;
    if bytes.len() > crate::limits::MAX_TEXT_INPUT_BYTES {
        return Err(SandboxError::Other(format!(
            "cat: {target}: input exceeds {} bytes",
            crate::limits::MAX_TEXT_INPUT_BYTES
        )));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// `mkdir` — create the directory and its parents.
pub fn mkdir(fs: &dyn SandboxFs, target: &SandboxPath) -> Result<String, SandboxError> {
    fs.create_dir_all(target)?;
    Ok(String::new())
}

/// `rm` — a file, or a directory when `recursive`.
pub fn rm(
    fs: &dyn SandboxFs,
    target: &SandboxPath,
    recursive: bool,
) -> Result<String, SandboxError> {
    if !fs.exists(target) {
        return Err(SandboxError::Other(format!("rm: {target}: no such file")));
    }
    if fs.is_dir(target) {
        if !recursive {
            return Err(SandboxError::Other(format!(
                "rm: {target}: is a directory (use rm -r)"
            )));
        }
        fs.remove_dir_all(target)?;
    } else {
        fs.remove(target)?;
    }
    Ok(String::new())
}

/// `cp` — copy a file.
pub fn cp(
    fs: &dyn SandboxFs,
    from: &SandboxPath,
    to: &SandboxPath,
) -> Result<String, SandboxError> {
    if !fs.exists(from) {
        return Err(SandboxError::Other(format!("cp: {from}: no such file")));
    }
    if fs.is_dir(from) {
        return Err(SandboxError::Other(format!(
            "cp: {from}: is a directory (not supported)"
        )));
    }
    fs.copy(from, to)?;
    Ok(String::new())
}

/// `mv` — rename or move a file.
pub fn mv(
    fs: &dyn SandboxFs,
    from: &SandboxPath,
    to: &SandboxPath,
) -> Result<String, SandboxError> {
    if !fs.exists(from) {
        return Err(SandboxError::Other(format!("mv: {from}: no such file")));
    }
    fs.rename(from, to)?;
    Ok(String::new())
}

/// `touch` — create an empty file, or leave an existing one untouched.
pub fn touch(fs: &dyn SandboxFs, target: &SandboxPath) -> Result<String, SandboxError> {
    if !fs.exists(target) {
        fs.write(target, b"")?;
    }
    Ok(String::new())
}

/// `basename` — the final component, optionally stripping a suffix.
pub fn basename(path: &str, suffix: Option<&str>) -> String {
    let trimmed = path.trim_end_matches('/');
    let name = trimmed.rsplit('/').next().unwrap_or(trimmed);
    match suffix {
        Some(suffix) if name.ends_with(suffix) && name.len() > suffix.len() => {
            name[..name.len() - suffix.len()].to_owned()
        }
        _ => name.to_owned(),
    }
}

/// `dirname` — everything before the final component, or `.` at the root.
pub fn dirname(path: &str) -> String {
    match path.trim_end_matches('/').rsplit_once('/') {
        Some(("", _)) => "/".to_owned(),
        Some((parent, _)) => parent.to_owned(),
        None => ".".to_owned(),
    }
}

/// `mktemp` — create a unique file or directory and print its path.
///
/// Uniqueness comes from a counter rather than randomness, so a test can
/// predict it and two calls in one session cannot collide.
pub fn mktemp(
    fs: &dyn SandboxFs,
    dir: &SandboxPath,
    prefix: &str,
    directory: bool,
) -> Result<String, SandboxError> {
    for attempt in 0..10_000u32 {
        let name = format!("{prefix}{attempt:04}");
        let candidate = crate::fs::resolve(&dir.as_virtual(), &name)?;
        if fs.exists(&candidate) {
            continue;
        }
        if directory {
            fs.create_dir_all(&candidate)?;
        } else {
            fs.write(&candidate, b"")?;
        }
        return Ok(candidate.as_virtual());
    }
    Err(SandboxError::Other(
        "mktemp: could not find a free name".to_owned(),
    ))
}

/// `diff` — a unified diff between two files.
pub fn diff(
    fs: &dyn SandboxFs,
    from: &SandboxPath,
    to: &SandboxPath,
) -> Result<String, SandboxError> {
    let left = String::from_utf8_lossy(&fs.read(from)?).into_owned();
    let right = String::from_utf8_lossy(&fs.read(to)?).into_owned();
    Ok(unified(&from.as_virtual(), &left, &to.as_virtual(), &right))
}

/// A unified diff with three lines of context, or empty when identical.
pub fn unified(from_path: &str, from: &str, to_path: &str, to: &str) -> String {
    if from == to {
        return String::new();
    }
    similar::TextDiff::from_lines(from, to)
        .unified_diff()
        .context_radius(3)
        .header(from_path, to_path)
        .to_string()
}

/// `find` — walk downward, printing one path per line.
///
/// `pattern` is a plain substring match on the entry name, not a glob: a glob
/// engine is another dependency and another dialect to get wrong. Callers who
/// need patterns get `grep`.
pub fn find(
    fs: &dyn SandboxFs,
    root: &SandboxPath,
    pattern: Option<&str>,
) -> Result<String, SandboxError> {
    if !fs.exists(root) {
        return Err(SandboxError::Other(format!("find: {root}: no such file")));
    }
    let mut out = String::new();
    let mut entries = 0usize;
    walk(fs, root, pattern, &mut out, 0, &mut entries)?;
    Ok(out)
}

fn walk(
    fs: &dyn SandboxFs,
    dir: &SandboxPath,
    pattern: Option<&str>,
    out: &mut String,
    depth: usize,
    entries: &mut usize,
) -> Result<(), SandboxError> {
    if depth > crate::limits::MAX_WALK_DEPTH {
        return Err(SandboxError::Other(format!(
            "find: directory depth exceeds {}",
            crate::limits::MAX_WALK_DEPTH
        )));
    }
    let matches = |name: &str| pattern.is_none_or(|needle| name.contains(needle));
    if matches(dir.file_name()) {
        out.push_str(&format!("{}\n", dir.as_virtual()));
    }
    if !fs.is_dir(dir) {
        return Ok(());
    }
    for entry in fs.list(dir)? {
        *entries += 1;
        if *entries > crate::limits::MAX_WALK_ENTRIES {
            return Err(SandboxError::Other(format!(
                "find: entry count exceeds {}",
                crate::limits::MAX_WALK_ENTRIES
            )));
        }
        let child = crate::fs::resolve(&dir.as_virtual(), &entry.name)?;
        if entry.is_dir {
            walk(fs, &child, pattern, out, depth + 1, entries)?;
        } else if matches(&entry.name) {
            out.push_str(&format!("{}\n", child.as_virtual()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::tests_support::{at, memory};

    #[test]
    fn writes_then_reads_the_same_bytes() {
        let (fs, _dir) = memory();
        fs.write(&at("notes/a.txt"), b"hello").expect("write");
        assert_eq!(cat(fs.as_ref(), &at("notes/a.txt")).expect("cat"), "hello");
    }

    #[test]
    fn ls_lists_a_directory_sorted_with_dir_suffix() {
        let (fs, _dir) = memory();
        fs.write(&at("d/b.txt"), b"b").expect("write");
        fs.write(&at("d/a.txt"), b"a").expect("write");
        fs.create_dir_all(&at("d/sub")).expect("mkdir");
        let listing = ls(fs.as_ref(), &at("d"), false).expect("ls");
        assert_eq!(listing, "a.txt\nb.txt\nsub/\n");
    }

    #[test]
    fn rm_needs_recursion_for_a_directory() {
        let (fs, _dir) = memory();
        fs.create_dir_all(&at("d")).expect("mkdir");
        assert!(rm(fs.as_ref(), &at("d"), false).is_err());
        rm(fs.as_ref(), &at("d"), true).expect("recursive rm");
        assert!(!fs.exists(&at("d")));
    }

    #[test]
    fn cp_then_mv_leaves_one_file() {
        let (fs, _dir) = memory();
        fs.write(&at("a.txt"), b"payload").expect("write");
        cp(fs.as_ref(), &at("a.txt"), &at("b.txt")).expect("cp");
        mv(fs.as_ref(), &at("b.txt"), &at("c.txt")).expect("mv");
        assert!(fs.exists(&at("a.txt")));
        assert!(fs.exists(&at("c.txt")));
        assert!(!fs.exists(&at("b.txt")));
    }

    #[test]
    fn find_walks_downward_and_filters_by_name() {
        let (fs, _dir) = memory();
        fs.write(&at("root/keep.md"), b"x").expect("write");
        fs.write(&at("root/skip.txt"), b"x").expect("write");
        fs.write(&at("root/deep/keep2.md"), b"x").expect("write");
        let found = find(fs.as_ref(), &at("root"), Some(".md")).expect("find");
        assert!(found.contains("keep.md"), "{found}");
        assert!(found.contains("keep2.md"), "{found}");
        assert!(!found.contains("skip.txt"), "{found}");
    }

    #[test]
    fn basename_takes_the_final_component_and_strips_a_suffix() {
        assert_eq!(basename("/a/b/c.txt", None), "c.txt");
        assert_eq!(basename("/a/b/c.txt", Some(".txt")), "c");
        assert_eq!(basename("c", None), "c");
    }

    #[test]
    fn dirname_returns_the_parent_or_a_dot_at_the_root() {
        assert_eq!(dirname("/a/b/c.txt"), "/a/b");
        assert_eq!(dirname("c.txt"), ".");
        assert_eq!(dirname("/c.txt"), "/");
    }

    #[test]
    fn mktemp_creates_a_new_file_each_time() {
        let (fs, _dir) = memory();
        let root = at(".");
        let first = mktemp(fs.as_ref(), &root, "tmp", false).expect("mktemp");
        let second = mktemp(fs.as_ref(), &root, "tmp", false).expect("mktemp");
        assert_ne!(first, second, "two calls must not collide");
        assert!(fs.exists(&at("tmp0000")), "{first}");
    }

    #[test]
    fn mktemp_with_a_directory_flag_makes_a_directory() {
        let (fs, _dir) = memory();
        let path = mktemp(fs.as_ref(), &at("."), "d", true).expect("mktemp");
        assert!(fs.is_dir(&at("d0000")), "{path}");
    }

    #[test]
    fn diff_between_two_files_shows_both_sides() {
        let (fs, _dir) = memory();
        fs.write(&at("a.txt"), b"one\ntwo\n").expect("write");
        fs.write(&at("b.txt"), b"one\nTWO\n").expect("write");
        let out = diff(fs.as_ref(), &at("a.txt"), &at("b.txt")).expect("diff");
        assert!(out.contains("-two"), "{out}");
        assert!(out.contains("+TWO"), "{out}");
    }

    #[test]
    fn an_identical_pair_produces_no_diff() {
        assert_eq!(unified("a", "same\n", "b", "same\n"), "");
    }
}
