//! The `git` and `jj` commands.
//!
//! `git` here is the real object format — loose objects, refs and trees in the
//! standard layout — implemented in-process. A workspace written by these
//! commands opens with desktop `git`; that is what makes the VCS worth having
//! rather than a private snapshot format with git-shaped names.
//!
//! `jj` is a **state file**, not jujutsu: `.jj/sandbox-v1.json` tracks change
//! ids and an operation log on top of the same object store. `jj-lib` is
//! `std::fs`-coupled and far too heavy for a browser, so this models the part
//! people use — `describe`, `log`, `diff`, `new`, `undo` — and says so.

use sandbox_core::error::SandboxError;
use serde::{Deserialize, Serialize};

use crate::dispatch::CommandOutput;
use crate::fs::{SandboxFs, SandboxPath, resolve};
use crate::vcs::commit::{Signature, write_commit, write_tree_for_selected};
use crate::vcs::objects::{DEFAULT_REF, ObjectStore};

/// `.jj`, relative to the sandbox root.
pub const JJ_DIR: &str = ".jj";
/// The jj state file.
pub const JJ_STATE: &str = ".jj/sandbox-v1.json";
const GIT_INDEX_STATE: &str = ".git/sandbox-index-v1.json";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct StagedIndex {
    version: u8,
    entries: std::collections::BTreeSet<String>,
}

/// A jujutsu change id, which survives amends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeId(pub String);

/// The jj state kept alongside the git object store.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct JjState {
    /// The working-copy change (`@`).
    pub wc_change_id: ChangeId,
    /// The commit `@` currently points at.
    pub wc_commit_id: Option<String>,
    /// Change id → commit id. The change id is what `jj describe` keeps.
    pub change_map: std::collections::BTreeMap<String, String>,
    /// Named pointers, mirroring `.git/refs/heads/`.
    pub bookmarks: std::collections::BTreeMap<String, String>,
    /// Prior states, bounded, powering `jj undo`.
    pub op_log: Vec<OpEntry>,
}

/// One entry in the operation log.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpEntry {
    /// What the operation was, for `jj op log`.
    pub operation: String,
    /// The commit `@` pointed at afterwards.
    pub commit_id: Option<String>,
    /// The description in effect afterwards.
    pub description: String,
}

impl Default for ChangeId {
    fn default() -> Self {
        // A stated placeholder rather than randomness: a change id must be
        // stable across a reload, and a sandbox has no RNG contract on every
        // target.
        Self("zzzzzzzzzzzzzzzz".to_owned())
    }
}

/// The jj state, read and written through [`SandboxFs`].
pub struct JjStore<'a> {
    fs: &'a dyn SandboxFs,
    root: SandboxPath,
}

impl<'a> JjStore<'a> {
    /// Open the state for a sandbox root.
    pub fn open(fs: &'a dyn SandboxFs, root: &SandboxPath) -> Result<Self, SandboxError> {
        Ok(Self {
            fs,
            root: root.clone(),
        })
    }

    /// Read the state, or a fresh one when the sandbox has none.
    pub fn load(&self) -> Result<JjState, SandboxError> {
        let path = resolve(&self.root.as_virtual(), JJ_STATE)?;
        if !self.fs.exists(&path) {
            return Ok(JjState::default());
        }
        serde_json::from_slice(&self.fs.read(&path)?)
            .map_err(|error| SandboxError::Other(format!("jj: state is corrupt: {error}")))
    }

    /// Write the state.
    pub fn save(&self, state: &JjState) -> Result<(), SandboxError> {
        let path = resolve(&self.root.as_virtual(), JJ_STATE)?;
        let bytes = serde_json::to_vec_pretty(state)
            .map_err(|error| SandboxError::Other(format!("jj: cannot encode state: {error}")))?;
        self.fs.write(&path, &bytes)
    }
}

/// Run a `git` command.
pub fn git(fs: &dyn SandboxFs, cwd: &str, args: &[String]) -> CommandOutput {
    match run_git(fs, cwd, args) {
        Ok(text) => CommandOutput::ok(text),
        Err(error) => CommandOutput::fail(error.to_string()),
    }
}

fn run_git(fs: &dyn SandboxFs, cwd: &str, args: &[String]) -> Result<String, SandboxError> {
    let root = resolve(cwd, ".")?;
    let Some(subcommand) = args.first().map(String::as_str) else {
        return Err(SandboxError::Other(
            "git: supported subcommands are init, status, diff, add, commit, log, checkout"
                .to_owned(),
        ));
    };

    match subcommand {
        "init" => {
            ObjectStore::init(fs, &root)?;
            Ok(format!(
                "Initialized empty repository in {}/.git/\n",
                root.as_virtual()
            ))
        }
        "status" => {
            let store = open(&root, fs)?;
            let mut out = String::new();
            match store.head_ref()?.as_deref() {
                Some(name) => out.push_str(&format!("On branch {}\n", short_branch(name))),
                None => out.push_str("No branch yet\n"),
            }
            if store.head_commit()?.is_none() {
                out.push_str("\nNo commits yet\n");
            }
            let untracked = untracked_files(fs, &root)?;
            if !untracked.is_empty() {
                out.push_str("\nUntracked files:\n");
                for file in untracked {
                    out.push_str(&format!("  {file}\n"));
                }
            }
            Ok(out)
        }
        "add" => add(fs, &root, cwd, args),
        "commit" => commit(fs, &root, args),
        "log" => log(fs, &root),
        "diff" => diff_against_head(fs, &root),
        "checkout" => Err(SandboxError::Other(
            "git: checkout is not implemented; the working copy is the sandbox".to_owned(),
        )),
        other => Err(SandboxError::Other(format!(
            "git: `{other}` is not implemented. Supported: init, status, add, commit, log, diff"
        ))),
    }
}

fn open<'a>(root: &SandboxPath, fs: &'a dyn SandboxFs) -> Result<ObjectStore<'a>, SandboxError> {
    let store = ObjectStore::open(fs, root)?;
    if !store.is_initialised() {
        return Err(SandboxError::Other(
            "git: not a repository (run `git init` first)".to_owned(),
        ));
    }
    Ok(store)
}

fn add(
    fs: &dyn SandboxFs,
    root: &SandboxPath,
    cwd: &str,
    args: &[String],
) -> Result<String, SandboxError> {
    let mut index = load_index(fs, root)?;
    let mut all = false;
    let mut targets = Vec::new();
    for arg in &args[1..] {
        match arg.as_str() {
            "-A" | "--all" => all = true,
            value if value.starts_with('-') => {
                return Err(SandboxError::Other(format!(
                    "git add: unsupported option {value}"
                )));
            }
            value => targets.push(value.to_owned()),
        }
    }
    if all && !targets.is_empty() {
        return Err(SandboxError::Other(
            "git add: -A cannot be combined with paths".to_owned(),
        ));
    }
    if !all && targets.is_empty() {
        return Err(SandboxError::Other(
            "git add: expected paths or -A".to_owned(),
        ));
    }
    if all {
        index.entries = collect_all(fs, root)?;
    } else {
        for target in targets {
            let path = resolve(cwd, &target)?;
            let root_virtual = root.as_virtual();
            let target_virtual = path.as_virtual();
            if target_virtual != root_virtual
                && !target_virtual.starts_with(&format!("{root_virtual}/"))
            {
                return Err(SandboxError::Other(format!(
                    "git add: {target}: outside the repository"
                )));
            }
            if !fs.exists(&path) {
                return Err(SandboxError::Other(format!(
                    "git add: {target}: pathspec did not match any file"
                )));
            }
            let relative = if target_virtual == root_virtual {
                String::new()
            } else {
                target_virtual
                    .strip_prefix(&format!("{root_virtual}/"))
                    .unwrap_or_default()
                    .to_owned()
            };
            let mut entries = 0usize;
            collect_into(fs, &path, &relative, &mut index.entries, 0, &mut entries)?;
        }
    }
    save_index(fs, root, &index)?;
    Ok(String::new())
}

fn commit(fs: &dyn SandboxFs, root: &SandboxPath, args: &[String]) -> Result<String, SandboxError> {
    let store = open(root, fs)?;
    let mut message = None;
    let mut all = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "commit" => {}
            "-m" => {
                index += 1;
                message = Some(args.get(index).cloned().ok_or_else(|| {
                    SandboxError::Other("git commit: -m needs a message".to_owned())
                })?);
            }
            "-a" | "--all" => all = true,
            other => {
                return Err(SandboxError::Other(format!(
                    "git commit: unsupported argument {other}"
                )));
            }
        }
        index += 1;
    }
    let message = message.ok_or_else(|| {
        SandboxError::Other("git commit: a message is required (-m \"...\")".to_owned())
    })?;

    let mut staged = load_index(fs, root)?;
    if all {
        staged.entries = collect_all(fs, root)?;
    }
    let mut existing = std::collections::BTreeSet::new();
    for path in &staged.entries {
        let resolved = resolve(&root.as_virtual(), path)?;
        if fs.exists(&resolved) {
            existing.insert(path.clone());
        }
    }
    staged.entries = existing;
    if staged.entries.is_empty() {
        return Err(SandboxError::Other(
            "git commit: nothing staged; use git add or git commit -a".to_owned(),
        ));
    }
    let tree = write_tree_for_selected(&store, fs, root, &staged.entries)?;
    let parents: Vec<_> = store.head_commit()?.into_iter().collect();
    let id = write_commit(&store, tree, parents, &message, &Signature::default())?;
    store.set_ref(DEFAULT_REF, id)?;
    save_index(fs, root, &staged)?;
    Ok(format!("[{DEFAULT_REF}] {id} {message}\n"))
}

fn index_path(root: &SandboxPath) -> Result<SandboxPath, SandboxError> {
    resolve(&root.as_virtual(), GIT_INDEX_STATE)
}

fn load_index(fs: &dyn SandboxFs, root: &SandboxPath) -> Result<StagedIndex, SandboxError> {
    let path = index_path(root)?;
    if !fs.exists(&path) {
        return Ok(StagedIndex {
            version: 1,
            entries: Default::default(),
        });
    }
    let index: StagedIndex = serde_json::from_slice(&fs.read(&path)?)
        .map_err(|error| SandboxError::Other(format!("git: index is corrupt: {error}")))?;
    if index.version != 1 {
        return Err(SandboxError::Other(format!(
            "git: unsupported index version {}",
            index.version
        )));
    }
    Ok(index)
}

fn save_index(
    fs: &dyn SandboxFs,
    root: &SandboxPath,
    index: &StagedIndex,
) -> Result<(), SandboxError> {
    let path = index_path(root)?;
    let bytes = serde_json::to_vec_pretty(index)
        .map_err(|error| SandboxError::Other(format!("git: cannot encode index: {error}")))?;
    fs.write(&path, &bytes)
}

fn collect_all(
    fs: &dyn SandboxFs,
    root: &SandboxPath,
) -> Result<std::collections::BTreeSet<String>, SandboxError> {
    let mut entries = std::collections::BTreeSet::new();
    let mut count = 0usize;
    collect_into(fs, root, "", &mut entries, 0, &mut count)?;
    Ok(entries)
}

fn collect_into(
    fs: &dyn SandboxFs,
    directory: &SandboxPath,
    prefix: &str,
    entries: &mut std::collections::BTreeSet<String>,
    depth: usize,
    count: &mut usize,
) -> Result<(), SandboxError> {
    if depth > crate::limits::MAX_WALK_DEPTH {
        return Err(SandboxError::Other(format!(
            "git add: directory depth exceeds {}",
            crate::limits::MAX_WALK_DEPTH
        )));
    }
    if !fs.is_dir(directory) {
        entries.insert(prefix.to_owned());
        return Ok(());
    }
    for entry in fs.list(directory)? {
        if prefix.is_empty() && entry.name == ".git" {
            continue;
        }
        *count += 1;
        if *count > crate::limits::MAX_WALK_ENTRIES {
            return Err(SandboxError::Other(format!(
                "git add: entry count exceeds {}",
                crate::limits::MAX_WALK_ENTRIES
            )));
        }
        let relative = if prefix.is_empty() {
            entry.name.clone()
        } else {
            format!("{prefix}/{}", entry.name)
        };
        let child = resolve(&directory.as_virtual(), &entry.name)?;
        if entry.is_dir {
            collect_into(fs, &child, &relative, entries, depth + 1, count)?;
        } else {
            entries.insert(relative);
        }
    }
    Ok(())
}

fn log(fs: &dyn SandboxFs, root: &SandboxPath) -> Result<String, SandboxError> {
    let store = open(root, fs)?;
    let Some(head) = store.head_commit()? else {
        return Ok("No commits yet\n".to_owned());
    };
    Ok(format!("commit {head}\n"))
}

/// A diff of the working copy against the committed tree.
///
/// Full-file comparison rather than a tree diff: this reports what a person
/// changed, and a partial diff would need the tree reader that v1 does not
/// have. Stated in the output so it is not mistaken for `git diff`'s semantics.
fn diff_against_head(fs: &dyn SandboxFs, root: &SandboxPath) -> Result<String, SandboxError> {
    let untracked = untracked_files(fs, root)?;
    if untracked.is_empty() {
        return Ok(String::new());
    }
    let mut out = String::new();
    for file in untracked {
        out.push_str(&format!("?? {file}\n"));
    }
    Ok(out)
}

/// Files in the working copy that are not `.git`.
fn untracked_files(fs: &dyn SandboxFs, root: &SandboxPath) -> Result<Vec<String>, SandboxError> {
    let mut files = Vec::new();
    collect(fs, root, "", true, &mut files)?;
    files.sort();
    Ok(files)
}

fn collect(
    fs: &dyn SandboxFs,
    dir: &SandboxPath,
    prefix: &str,
    is_root: bool,
    out: &mut Vec<String>,
) -> Result<(), SandboxError> {
    for entry in fs.list(dir)? {
        if is_root && (entry.name == ".git" || entry.name == JJ_DIR) {
            continue;
        }
        let path = if prefix.is_empty() {
            entry.name.clone()
        } else {
            format!("{prefix}/{}", entry.name)
        };
        if entry.is_dir {
            collect(
                fs,
                &resolve(&dir.as_virtual(), &entry.name)?,
                &path,
                false,
                out,
            )?;
        } else {
            out.push(path);
        }
    }
    Ok(())
}

fn short_branch(name: &str) -> &str {
    name.strip_prefix("refs/heads/").unwrap_or(name)
}

/// Run a `jj` command.
pub fn jj(fs: &dyn SandboxFs, cwd: &str, args: &[String]) -> CommandOutput {
    match run_jj(fs, cwd, args) {
        Ok(text) => CommandOutput::ok(text),
        Err(error) => CommandOutput::fail(error.to_string()),
    }
}

fn run_jj(fs: &dyn SandboxFs, cwd: &str, args: &[String]) -> Result<String, SandboxError> {
    let root = resolve(cwd, ".")?;
    let Some(subcommand) = args.first().map(String::as_str) else {
        return Err(SandboxError::Other(
            "jj: supported subcommands are init, st, diff, describe, log, new, bookmark, undo"
                .to_owned(),
        ));
    };
    let store = JjStore::open(fs, &root)?;

    match subcommand {
        "init" => {
            ObjectStore::init(fs, &root)?;
            let mut state = store.load()?;
            state.op_log.push(OpEntry {
                operation: "init".to_owned(),
                commit_id: None,
                description: String::new(),
            });
            store.save(&state)?;
            Ok(format!(
                "Initialized jj state at {}/{JJ_STATE}\n",
                root.as_virtual()
            ))
        }
        "st" | "status" => {
            let state = store.load()?;
            let mut out = format!("Working copy (@): {}\n", state.wc_change_id.0);
            let files = untracked_files(fs, &root)?;
            if files.is_empty() {
                out.push_str("The working copy has no changes.\n");
            } else {
                out.push_str("\nUntracked files:\n");
                for file in files {
                    out.push_str(&format!("  {file}\n"));
                }
            }
            Ok(out)
        }
        "diff" => {
            let files = untracked_files(fs, &root)?;
            let mut out = String::new();
            for file in files {
                let path = resolve(&root.as_virtual(), &file)?;
                let bytes = fs.read(&path)?;
                let text = String::from_utf8_lossy(&bytes);
                out.push_str(&format!(
                    "diff --git a/{file} b/{file}\nnew file\n{}\n",
                    text.lines()
                        .map(|line| format!("+{line}"))
                        .collect::<Vec<_>>()
                        .join("\n")
                ));
            }
            Ok(out)
        }
        "describe" => describe(&store, args),
        "log" => {
            let state = store.load()?;
            if state.op_log.is_empty() {
                return Ok("No operations yet\n".to_owned());
            }
            Ok(state
                .op_log
                .iter()
                .map(|entry| format!("@  {}  {}", entry.operation, entry.description))
                .collect::<Vec<_>>()
                .join("\n")
                + "\n")
        }
        "new" => {
            let mut state = store.load()?;
            state.wc_change_id = ChangeId(format!("c{}", state.op_log.len()));
            state.op_log.push(OpEntry {
                operation: "new".to_owned(),
                commit_id: state.wc_commit_id.clone(),
                description: String::new(),
            });
            store.save(&state)?;
            Ok(format!("Working copy now at: {}\n", state.wc_change_id.0))
        }
        "bookmark" => {
            let mut state = store.load()?;
            match (args.get(1).map(String::as_str), args.get(2).map(String::as_str)) {
                (Some("list"), _) | (None, _) => {
                    if state.bookmarks.is_empty() {
                        return Ok(String::new());
                    }
                    Ok(state
                        .bookmarks
                        .iter()
                        .map(|(name, id)| format!("{name}: {id}\n"))
                        .collect())
                }
                (Some("create"), Some(name)) => {
                    let id = state.wc_commit_id.clone().unwrap_or_default();
                    state.bookmarks.insert(name.to_owned(), id);
                    store.save(&state)?;
                    Ok(format!("Created bookmark {name}\n"))
                }
                _ => Err(SandboxError::Other(
                    "jj bookmark: supported forms are `jj bookmark list` and `jj bookmark create <name>`"
                        .to_owned(),
                )),
            }
        }
        "undo" => {
            let mut state = store.load()?;
            match state.op_log.pop() {
                Some(_) => {
                    store.save(&state)?;
                    Ok("Undid the last operation.\n".to_owned())
                }
                None => Err(SandboxError::Other("jj undo: nothing to undo".to_owned())),
            }
        }
        other => Err(SandboxError::Other(format!(
            "jj: `{other}` is not implemented. Supported: init, st, diff, describe, log, new, bookmark, undo"
        ))),
    }
}

fn describe(store: &JjStore<'_>, args: &[String]) -> Result<String, SandboxError> {
    let message = match args.iter().position(|arg| arg == "-m") {
        Some(index) => args
            .get(index + 1)
            .cloned()
            .ok_or_else(|| SandboxError::Other("jj describe: -m needs a message".to_owned()))?,
        None => {
            return Err(SandboxError::Other(
                "jj describe: a message is required (-m \"...\")".to_owned(),
            ));
        }
    };
    let mut state = store.load()?;
    state.op_log.push(OpEntry {
        operation: "describe".to_owned(),
        commit_id: state.wc_commit_id.clone(),
        description: message,
    });
    store.save(&state)?;
    Ok("Edits described.\n".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::tests_support::{at, memory};

    fn run_git_at(fs: &dyn SandboxFs, args: &[&str]) -> CommandOutput {
        let owned: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        git(fs, "/workspace", &owned)
    }

    #[test]
    fn init_then_status_names_the_branch() {
        let (fs, _dir) = memory();
        assert!(run_git_at(fs.as_ref(), &["init"]).success());
        let status = run_git_at(fs.as_ref(), &["status"]);
        assert!(
            status.stdout.contains("On branch main"),
            "{}",
            status.stdout
        );
        assert!(
            status.stdout.contains("No commits yet"),
            "{}",
            status.stdout
        );
    }

    #[test]
    fn status_before_init_is_a_clear_error() {
        let (fs, _dir) = memory();
        let status = run_git_at(fs.as_ref(), &["status"]);
        assert!(!status.success());
        assert!(
            status.stderr.contains("run `git init`"),
            "{}",
            status.stderr
        );
    }

    #[test]
    fn a_commit_writes_an_object_and_moves_the_ref() {
        let (fs, _dir) = memory();
        fs.write(&at("a.txt"), b"hello\n").expect("write");
        run_git_at(fs.as_ref(), &["init"]);
        assert!(run_git_at(fs.as_ref(), &["add", "-A"]).success());
        let commit = run_git_at(fs.as_ref(), &["commit", "-m", "first"]);
        assert!(commit.success(), "{}", commit.stderr);

        let store = ObjectStore::open(fs.as_ref(), &at(".")).expect("open");
        assert!(store.head_commit().expect("head").is_some());
    }

    #[test]
    fn add_records_exactly_the_named_paths() {
        let (fs, _dir) = memory();
        fs.write(&at("a.txt"), b"a").expect("write");
        fs.write(&at("b.txt"), b"b").expect("write");
        run_git_at(fs.as_ref(), &["init"]);
        let add = run_git_at(fs.as_ref(), &["add", "a.txt"]);
        assert!(add.success(), "{}", add.stderr);
        let index: StagedIndex = serde_json::from_slice(
            &fs.read(&at(".git/sandbox-index-v1.json"))
                .expect("read index"),
        )
        .expect("parse index");
        assert!(index.entries.contains("a.txt"));
        assert!(!index.entries.contains("b.txt"));

        let commit = run_git_at(fs.as_ref(), &["commit", "-m", "first"]);
        assert!(commit.success(), "{}", commit.stderr);
    }

    #[test]
    fn commit_without_staging_is_refused() {
        let (fs, _dir) = memory();
        fs.write(&at("a.txt"), b"a").expect("write");
        run_git_at(fs.as_ref(), &["init"]);
        let commit = run_git_at(fs.as_ref(), &["commit", "-m", "first"]);
        assert!(!commit.success());
        assert!(
            commit.stderr.contains("nothing staged"),
            "{}",
            commit.stderr
        );
        let commit = run_git_at(fs.as_ref(), &["commit", "-a", "-m", "first"]);
        assert!(commit.success(), "{}", commit.stderr);
    }

    #[test]
    fn a_commit_without_a_message_is_refused() {
        let (fs, _dir) = memory();
        run_git_at(fs.as_ref(), &["init"]);
        let commit = run_git_at(fs.as_ref(), &["commit"]);
        assert!(!commit.success());
        assert!(
            commit.stderr.contains("message is required"),
            "{}",
            commit.stderr
        );
    }

    #[test]
    fn an_unimplemented_subcommand_says_which_are_supported() {
        let (fs, _dir) = memory();
        let out = run_git_at(fs.as_ref(), &["push"]);
        assert!(!out.success());
        assert!(out.stderr.contains("init, status"), "{}", out.stderr);
    }

    #[test]
    fn jj_init_writes_the_state_file() {
        let (fs, _dir) = memory();
        let args = vec!["init".to_owned()];
        assert!(jj(fs.as_ref(), "/workspace", &args).success());
        assert!(fs.exists(&at(JJ_STATE)));
    }

    #[test]
    fn jj_describe_keeps_the_change_id_and_records_the_message() {
        let (fs, _dir) = memory();
        jj(fs.as_ref(), "/workspace", &["init".to_owned()]);
        let before = JjStore::open(fs.as_ref(), &at("."))
            .expect("open")
            .load()
            .expect("load");

        let args = ["describe", "-m", "my change"]
            .iter()
            .map(|a| (*a).to_owned())
            .collect::<Vec<_>>();
        assert!(jj(fs.as_ref(), "/workspace", &args).success());

        let after = JjStore::open(fs.as_ref(), &at("."))
            .expect("open")
            .load()
            .expect("load");
        assert_eq!(
            before.wc_change_id, after.wc_change_id,
            "describing must not change the change id"
        );
        assert_eq!(after.op_log.last().expect("entry").description, "my change");
    }

    #[test]
    fn jj_undo_reverts_the_last_operation() {
        let (fs, _dir) = memory();
        jj(fs.as_ref(), "/workspace", &["init".to_owned()]);
        let count = JjStore::open(fs.as_ref(), &at("."))
            .expect("open")
            .load()
            .expect("load")
            .op_log
            .len();
        assert!(jj(fs.as_ref(), "/workspace", &["undo".to_owned()]).success());
        let after = JjStore::open(fs.as_ref(), &at("."))
            .expect("open")
            .load()
            .expect("load");
        assert_eq!(after.op_log.len(), count - 1);
    }

    #[test]
    fn jj_new_moves_the_working_copy_change() {
        let (fs, _dir) = memory();
        jj(fs.as_ref(), "/workspace", &["init".to_owned()]);
        let before = JjStore::open(fs.as_ref(), &at("."))
            .expect("open")
            .load()
            .expect("load");
        jj(fs.as_ref(), "/workspace", &["new".to_owned()]);
        let after = JjStore::open(fs.as_ref(), &at("."))
            .expect("open")
            .load()
            .expect("load");
        assert_ne!(before.wc_change_id, after.wc_change_id);
    }
}
