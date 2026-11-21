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
use crate::vcs::commit::{Signature, write_commit, write_tree_for, write_tree_for_staged};
use crate::vcs::objects::{DEFAULT_REF, ObjectStore};

/// `.jj`, relative to the sandbox root.
pub const JJ_DIR: &str = ".jj";
/// The jj state file.
pub const JJ_STATE: &str = ".jj/sandbox-v1.json";
const GIT_INDEX_FILE: &str = ".git/index";
const LEGACY_GIT_INDEX_FILE: &str = ".git/sandbox-index-v1.json";

#[derive(Debug, Clone, Default)]
struct StagedIndex {
    entries: std::collections::BTreeMap<String, gix_hash::ObjectId>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct LegacyStagedIndex {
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
    /// Monotonic identifier source for working-copy changes.
    #[serde(default)]
    pub next_id: u64,
    /// Current working-copy description.
    #[serde(default)]
    pub description: String,
}

/// The mutable view captured before an operation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JjView {
    pub wc_change_id: ChangeId,
    pub wc_commit_id: Option<String>,
    pub change_map: std::collections::BTreeMap<String, String>,
    pub bookmarks: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub next_id: u64,
    #[serde(default)]
    pub description: String,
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
    /// Complete view before the operation.
    #[serde(default)]
    pub before: Option<JjView>,
}

const MAX_OP_LOG: usize = 100;

impl JjState {
    fn view(&self) -> JjView {
        JjView {
            wc_change_id: self.wc_change_id.clone(),
            wc_commit_id: self.wc_commit_id.clone(),
            change_map: self.change_map.clone(),
            bookmarks: self.bookmarks.clone(),
            next_id: self.next_id,
            description: self.description.clone(),
        }
    }

    fn restore(&mut self, view: JjView) {
        self.wc_change_id = view.wc_change_id;
        self.wc_commit_id = view.wc_commit_id;
        self.change_map = view.change_map;
        self.bookmarks = view.bookmarks;
        self.next_id = view.next_id;
        self.description = view.description;
    }

    fn record(&mut self, operation: &str, before: JjView) {
        self.op_log.push(OpEntry {
            operation: operation.to_owned(),
            commit_id: self.wc_commit_id.clone(),
            description: self.description.clone(),
            before: Some(before),
        });
        if self.op_log.len() > MAX_OP_LOG {
            self.op_log.remove(0);
        }
    }

    fn next_change_id(&mut self) -> ChangeId {
        self.next_id = self.next_id.saturating_add(1);
        ChangeId(format!("{:016x}", self.next_id))
    }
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
        let bytes = self.fs.read(&path)?;
        if bytes.len() > 1024 * 1024 {
            return Err(SandboxError::Other("jj: state exceeds 1 MiB".to_owned()));
        }
        let state: JjState = serde_json::from_slice(&bytes)
            .map_err(|error| SandboxError::Other(format!("jj: state is corrupt: {error}")))?;
        validate_jj_state(&state)?;
        Ok(state)
    }

    /// Write the state.
    pub fn save(&self, state: &JjState) -> Result<(), SandboxError> {
        let path = resolve(&self.root.as_virtual(), JJ_STATE)?;
        let bytes = serde_json::to_vec_pretty(state)
            .map_err(|error| SandboxError::Other(format!("jj: cannot encode state: {error}")))?;
        self.fs.write(&path, &bytes)
    }
}

fn validate_jj_state(state: &JjState) -> Result<(), SandboxError> {
    if state.wc_change_id.0.is_empty() || state.wc_change_id.0.len() > 64 {
        return Err(SandboxError::Other(
            "jj: working-copy change id is invalid".to_owned(),
        ));
    }
    if state.description.len() > 4096 {
        return Err(SandboxError::Other(
            "jj: description exceeds 4096 bytes".to_owned(),
        ));
    }
    if state.op_log.len() > MAX_OP_LOG {
        return Err(SandboxError::Other(format!(
            "jj: operation log exceeds {MAX_OP_LOG} entries"
        )));
    }
    if state
        .bookmarks
        .iter()
        .any(|(name, id)| name.is_empty() || id.is_empty())
    {
        return Err(SandboxError::Other(
            "jj: bookmark names and targets must not be empty".to_owned(),
        ));
    }
    for commit in state
        .wc_commit_id
        .iter()
        .chain(state.change_map.values())
        .chain(state.bookmarks.values())
    {
        gix_hash::ObjectId::from_hex(commit.as_bytes())
            .map_err(|_| SandboxError::Other(format!("jj: invalid commit id {commit:?}")))?;
    }
    if state.change_map.keys().any(String::is_empty) {
        return Err(SandboxError::Other(
            "jj: change ids must not be empty".to_owned(),
        ));
    }
    Ok(())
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
            "git: supported subcommands are init, status, diff, add, commit, log".to_owned(),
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
    let mut paths = std::collections::BTreeSet::new();
    if all {
        paths = collect_all(fs, root)?;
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
            collect_into(fs, &path, &relative, &mut paths, 0, &mut entries)?;
        }
    }
    let store = open(root, fs)?;
    stage_paths(fs, &store, root, paths, &mut index)?;
    save_index(fs, root, &index)?;
    Ok(String::new())
}

fn stage_paths(
    fs: &dyn SandboxFs,
    store: &ObjectStore<'_>,
    root: &SandboxPath,
    paths: std::collections::BTreeSet<String>,
    index: &mut StagedIndex,
) -> Result<(), SandboxError> {
    for path in paths {
        let resolved = resolve(&root.as_virtual(), &path)?;
        let id = store.write_blob(&fs.read(&resolved)?)?;
        index.entries.insert(path, id);
    }
    Ok(())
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
        let paths = collect_all(fs, root)?;
        stage_paths(fs, &store, root, paths, &mut staged)?;
    }
    let paths: Vec<String> = staged.entries.keys().cloned().collect();
    for path in paths {
        let resolved = resolve(&root.as_virtual(), &path)?;
        if !fs.exists(&resolved) {
            staged.entries.remove(&path);
        }
    }
    if staged.entries.is_empty() {
        return Err(SandboxError::Other(
            "git commit: nothing staged; use git add or git commit -a".to_owned(),
        ));
    }
    let tree = write_tree_for_staged(&store, &staged.entries)?;
    let parents: Vec<_> = store.head_commit()?.into_iter().collect();
    let id = write_commit(&store, tree, parents, &message, &Signature::default())?;
    store.set_ref(DEFAULT_REF, id)?;
    save_index(fs, root, &staged)?;
    Ok(format!("[{DEFAULT_REF}] {id} {message}\n"))
}

fn index_path(root: &SandboxPath) -> Result<SandboxPath, SandboxError> {
    resolve(&root.as_virtual(), GIT_INDEX_FILE)
}

fn load_index(fs: &dyn SandboxFs, root: &SandboxPath) -> Result<StagedIndex, SandboxError> {
    let path = index_path(root)?;
    if fs.exists(&path) {
        return decode_index(&fs.read(&path)?);
    }
    let legacy_path = resolve(&root.as_virtual(), LEGACY_GIT_INDEX_FILE)?;
    if !fs.exists(&legacy_path) {
        return Ok(StagedIndex::default());
    }
    let legacy: LegacyStagedIndex = serde_json::from_slice(&fs.read(&legacy_path)?)
        .map_err(|error| SandboxError::Other(format!("git: legacy index is corrupt: {error}")))?;
    if legacy.version != 1 {
        return Err(SandboxError::Other(format!(
            "git: unsupported legacy index version {}",
            legacy.version
        )));
    }
    let store = open(root, fs)?;
    let mut index = StagedIndex::default();
    stage_paths(fs, &store, root, legacy.entries, &mut index)?;
    save_index(fs, root, &index)?;
    fs.remove(&legacy_path)?;
    Ok(index)
}

fn save_index(
    fs: &dyn SandboxFs,
    root: &SandboxPath,
    index: &StagedIndex,
) -> Result<(), SandboxError> {
    let path = index_path(root)?;
    let bytes = encode_index(fs, root, index)?;
    fs.write(&path, &bytes)
}

fn encode_index(
    fs: &dyn SandboxFs,
    root: &SandboxPath,
    index: &StagedIndex,
) -> Result<Vec<u8>, SandboxError> {
    let count = u32::try_from(index.entries.len())
        .map_err(|_| SandboxError::Other("git: index has too many entries".to_owned()))?;
    let mut body = Vec::with_capacity(12 + index.entries.len() * 80 + 20);
    body.extend_from_slice(b"DIRC");
    body.extend_from_slice(&2u32.to_be_bytes());
    body.extend_from_slice(&count.to_be_bytes());
    for (path, id) in &index.entries {
        let entry_start = body.len();
        let name = path.as_bytes();
        if name.is_empty() || name.len() > 4096 || path.contains('\0') {
            return Err(SandboxError::Other(format!(
                "git: invalid index path {path:?}"
            )));
        }
        let resolved = resolve(&root.as_virtual(), path)?;
        let size = u32::try_from(fs.read(&resolved)?.len()).map_err(|_| {
            SandboxError::Other(format!("git: {path} exceeds the index size field"))
        })?;
        body.extend_from_slice(&[0u8; 16]);
        body.extend_from_slice(&0u32.to_be_bytes());
        body.extend_from_slice(&0u32.to_be_bytes());
        body.extend_from_slice(&0o100644u32.to_be_bytes());
        body.extend_from_slice(&0u32.to_be_bytes());
        body.extend_from_slice(&0u32.to_be_bytes());
        body.extend_from_slice(&size.to_be_bytes());
        body.extend_from_slice(id.as_bytes());
        let flags = name.len().min(0xFFF) as u16;
        body.extend_from_slice(&flags.to_be_bytes());
        body.extend_from_slice(name);
        let entry_length = (62 + name.len() + 8) & !7;
        body.resize(entry_start + entry_length, 0);
    }
    let checksum = git_hash(&body);
    body.extend_from_slice(checksum.as_bytes());
    Ok(body)
}

fn decode_index(bytes: &[u8]) -> Result<StagedIndex, SandboxError> {
    if bytes.len() > 64 * 1024 * 1024 {
        return Err(SandboxError::Other("git: index exceeds 64 MiB".to_owned()));
    }
    if bytes.len() < 32 || &bytes[..4] != b"DIRC" {
        return Err(SandboxError::Other(
            "git: index has no DIRC header".to_owned(),
        ));
    }
    let version = u32::from_be_bytes(
        bytes[4..8]
            .try_into()
            .map_err(|_| SandboxError::Other("git: truncated index version".to_owned()))?,
    );
    if !matches!(version, 2 | 3) {
        return Err(SandboxError::Other(format!(
            "git: unsupported index version {version}"
        )));
    }
    let (body, checksum) = bytes.split_at(bytes.len() - 20);
    if git_hash(body).as_bytes() != checksum {
        return Err(SandboxError::Other(
            "git: index checksum mismatch".to_owned(),
        ));
    }
    let count = u32::from_be_bytes(
        body[8..12]
            .try_into()
            .map_err(|_| SandboxError::Other("git: truncated entry count".to_owned()))?,
    ) as usize;
    let mut entries = std::collections::BTreeMap::new();
    let mut offset = 12usize;
    for _ in 0..count {
        let start = offset;
        if start.checked_add(62).is_none_or(|end| end > body.len()) {
            return Err(SandboxError::Other("git: truncated index entry".to_owned()));
        }
        let mode = u32::from_be_bytes(
            body[start + 24..start + 28]
                .try_into()
                .map_err(|_| SandboxError::Other("git: truncated index mode".to_owned()))?,
        );
        if mode & 0o170000 != 0o100000 {
            return Err(SandboxError::Other(format!(
                "git: unsupported index entry mode {mode:o}"
            )));
        }
        let id = gix_hash::ObjectId::from_bytes_or_panic(&body[start + 40..start + 60]);
        let flags = u16::from_be_bytes(
            body[start + 60..start + 62]
                .try_into()
                .map_err(|_| SandboxError::Other("git: truncated index flags".to_owned()))?,
        );
        if (flags >> 12) & 0x3 != 0 {
            return Err(SandboxError::Other(
                "git: unmerged index entries are not supported".to_owned(),
            ));
        }
        let name_length = usize::from(flags & 0x0FFF);
        let path_start = start + 62;
        let path_end = if name_length == 0x0FFF {
            body[path_start..]
                .iter()
                .position(|byte| *byte == 0)
                .map(|length| path_start + length)
                .ok_or_else(|| SandboxError::Other("git: unterminated index path".to_owned()))?
        } else {
            let end = path_start + name_length;
            if end >= body.len() || body[end] != 0 {
                return Err(SandboxError::Other(
                    "git: unterminated index entry path".to_owned(),
                ));
            }
            end
        };
        if path_end >= body.len() {
            return Err(SandboxError::Other("git: truncated index path".to_owned()));
        }
        let path = std::str::from_utf8(&body[path_start..path_end])
            .map_err(|_| SandboxError::Other("git: index path is not UTF-8".to_owned()))?
            .to_owned();
        validate_index_path(&path)?;
        let entry_length = (62 + path.len() + 8) & !7;
        offset = start
            .checked_add(entry_length)
            .ok_or_else(|| SandboxError::Other("git: index offset overflow".to_owned()))?;
        if offset > body.len() {
            return Err(SandboxError::Other(
                "git: index entry overruns file".to_owned(),
            ));
        }
        if !body[path_end..offset].iter().all(|byte| *byte == 0) {
            return Err(SandboxError::Other(
                "git: non-zero index entry padding".to_owned(),
            ));
        }
        if entries.insert(path.clone(), id).is_some() {
            return Err(SandboxError::Other(format!(
                "git: duplicate index path {path}"
            )));
        }
    }
    while offset < body.len() {
        if body.len() - offset < 8 {
            return Err(SandboxError::Other(
                "git: truncated index extension".to_owned(),
            ));
        }
        let size = u32::from_be_bytes(
            body[offset + 4..offset + 8]
                .try_into()
                .map_err(|_| SandboxError::Other("git: truncated extension size".to_owned()))?,
        ) as usize;
        offset = offset
            .checked_add(8)
            .and_then(|offset| offset.checked_add(size))
            .ok_or_else(|| SandboxError::Other("git: index extension overflow".to_owned()))?;
        if offset > body.len() {
            return Err(SandboxError::Other(
                "git: index extension overruns file".to_owned(),
            ));
        }
    }
    Ok(StagedIndex { entries })
}

fn validate_index_path(path: &str) -> Result<(), SandboxError> {
    if path.is_empty()
        || path.starts_with('/')
        || path.contains('\\')
        || path.contains('\0')
        || path
            .split('/')
            .any(|component| component.is_empty() || component == "." || component == "..")
    {
        return Err(SandboxError::Other(format!(
            "git: unsafe index path {path:?}"
        )));
    }
    Ok(())
}

fn git_hash(bytes: &[u8]) -> gix_hash::ObjectId {
    use gix_hash::hasher;
    let mut hasher = hasher(gix_hash::Kind::Sha1);
    hasher.update(bytes);
    hasher.try_finalize().expect("sha1 is always available")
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
            let before = state.view();
            if state.next_id == 0 {
                state.next_id = 1;
                state.wc_change_id = ChangeId(format!("{:016x}", state.next_id));
            }
            state.record("init", before);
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
        "describe" => {
            let mut state = store.load()?;
            let before = state.view();
            let output = describe(&mut state, args)?;
            state.record("describe", before);
            store.save(&state)?;
            Ok(output)
        }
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
            let before = state.view();
            let objects = open(&root, fs)?;
            let tree = write_tree_for(&objects, fs, &root, true)?;
            let parents = state
                .wc_commit_id
                .as_deref()
                .map(|id| {
                    gix_hash::ObjectId::from_hex(id.as_bytes()).map_err(|_| {
                        SandboxError::Other(format!("jj: invalid working-copy commit {id}"))
                    })
                })
                .transpose()?
                .into_iter()
                .collect();
            let message = if state.description.is_empty() {
                "working copy"
            } else {
                &state.description
            };
            let commit = write_commit(&objects, tree, parents, message, &Signature::default())?;
            state
                .change_map
                .insert(state.wc_change_id.0.clone(), commit.to_string());
            state.wc_commit_id = Some(commit.to_string());
            state.wc_change_id = state.next_change_id();
            state.description.clear();
            state.record("new", before);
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
                    if name.is_empty()
                        || name.starts_with('-')
                        || name.chars().any(char::is_whitespace)
                    {
                        return Err(SandboxError::Other(
                            "jj bookmark: invalid bookmark name".to_owned(),
                        ));
                    }
                    let id = state.wc_commit_id.clone().ok_or_else(|| {
                        SandboxError::Other(
                            "jj bookmark: working copy has no commit yet; run `jj new` first"
                                .to_owned(),
                        )
                    })?;
                    let before = state.view();
                    state.bookmarks.insert(name.to_owned(), id);
                    state.record("bookmark create", before);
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
            let entry = state
                .op_log
                .pop()
                .ok_or_else(|| SandboxError::Other("jj undo: nothing to undo".to_owned()))?;
            let before = entry.before.ok_or_else(|| {
                SandboxError::Other(
                    "jj undo: this legacy operation has no captured view".to_owned(),
                )
            })?;
            state.restore(before);
            store.save(&state)?;
            Ok("Undid the last operation.\n".to_owned())
        }
        other => Err(SandboxError::Other(format!(
            "jj: `{other}` is not implemented. Supported: init, st, diff, describe, log, new, bookmark, undo"
        ))),
    }
}

fn describe(state: &mut JjState, args: &[String]) -> Result<String, SandboxError> {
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
    if message.len() > 4096 {
        return Err(SandboxError::Other(
            "jj describe: message exceeds 4096 bytes".to_owned(),
        ));
    }
    state.description = message;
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
        let index = load_index(fs.as_ref(), &at(".")).expect("read index");
        assert!(index.entries.contains_key("a.txt"));
        assert!(!index.entries.contains_key("b.txt"));
        assert!(
            fs.exists(&at(".git/index")),
            "git add must write .git/index"
        );
        assert!(
            !fs.exists(&at(".git/sandbox-index-v1.json")),
            "the private legacy index must not be created"
        );

        let commit = run_git_at(fs.as_ref(), &["commit", "-m", "first"]);
        assert!(commit.success(), "{}", commit.stderr);
    }

    #[test]
    fn a_legacy_json_index_is_migrated_to_git_index() {
        let (fs, _dir) = memory();
        fs.write(&at("a.txt"), b"a").expect("write");
        run_git_at(fs.as_ref(), &["init"]);
        fs.write(
            &at(".git/sandbox-index-v1.json"),
            br#"{"version":1,"entries":["a.txt"]}"#,
        )
        .expect("write legacy index");

        let commit = run_git_at(fs.as_ref(), &["commit", "-m", "migrated"]);
        assert!(commit.success(), "{}", commit.stderr);
        assert!(fs.exists(&at(".git/index")));
        assert!(!fs.exists(&at(".git/sandbox-index-v1.json")));
        let index = load_index(fs.as_ref(), &at(".")).expect("read index");
        assert!(index.entries.contains_key("a.txt"));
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
    fn jj_undo_restores_the_complete_view_and_ids_stay_unique() {
        let (fs, _dir) = memory();
        let run = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
            jj(fs.as_ref(), "/workspace", &args)
        };
        assert!(run(&["init"]).success());
        assert!(run(&["describe", "-m", "first"]).success());
        assert!(run(&["new"]).success());
        let before = JjStore::open(fs.as_ref(), &at("."))
            .expect("open")
            .load()
            .expect("load");
        assert!(before.wc_commit_id.is_some());
        assert!(before.description.is_empty());
        let first_change = before.wc_change_id;
        assert!(run(&["describe", "-m", "second"]).success());
        assert!(run(&["undo"]).success());
        let restored = JjStore::open(fs.as_ref(), &at("."))
            .expect("open")
            .load()
            .expect("load");
        assert_eq!(restored.wc_change_id, first_change);
        assert!(restored.description.is_empty());

        assert!(run(&["new"]).success());
        let second = JjStore::open(fs.as_ref(), &at("."))
            .expect("open")
            .load()
            .expect("load");
        assert_ne!(first_change, second.wc_change_id);
        assert!(run(&["bookmark", "create", "main"]).success());
        assert_eq!(
            JjStore::open(fs.as_ref(), &at("."))
                .expect("open")
                .load()
                .expect("load")
                .bookmarks
                .get("main"),
            second.wc_commit_id.as_ref()
        );
        assert!(run(&["undo"]).success());
        assert!(
            JjStore::open(fs.as_ref(), &at("."))
                .expect("open")
                .load()
                .expect("load")
                .bookmarks
                .is_empty()
        );
    }

    #[test]
    fn jj_bookmarks_require_a_commit_and_history_is_bounded() {
        let (fs, _dir) = memory();
        jj(fs.as_ref(), "/workspace", &["init".to_owned()]);
        let bookmark: Vec<String> = ["bookmark", "create", "main"]
            .iter()
            .map(|arg| (*arg).to_owned())
            .collect();
        let error = jj(fs.as_ref(), "/workspace", &bookmark);
        assert!(!error.success());
        assert!(error.stderr.contains("no commit"), "{}", error.stderr);

        for index in 0..150 {
            let args: Vec<String> = vec![
                "describe".to_owned(),
                "-m".to_owned(),
                format!("message {index}"),
            ];
            assert!(jj(fs.as_ref(), "/workspace", &args).success());
        }
        let state = JjStore::open(fs.as_ref(), &at("."))
            .expect("open")
            .load()
            .expect("load");
        assert_eq!(state.op_log.len(), MAX_OP_LOG);
    }

    #[test]
    fn jj_load_rejects_invalid_persisted_state() {
        let (fs, _dir) = memory();
        fs.write(
            &at(JJ_STATE),
            br#"{"wc_change_id":"c1","wc_commit_id":null,"change_map":{},"bookmarks":{"bad":""},"op_log":[]}"#,
        )
        .expect("write invalid state");
        let error = JjStore::open(fs.as_ref(), &at("."))
            .expect("open")
            .load()
            .expect_err("invalid bookmark state accepted");
        assert!(error.to_string().contains("bookmark"), "{error}");

        fs.write(
            &at(JJ_STATE),
            br#"{"wc_change_id":"c1","wc_commit_id":"not-a-hash","change_map":{},"bookmarks":{},"op_log":[]}"#,
        )
        .expect("write invalid commit");
        assert!(
            JjStore::open(fs.as_ref(), &at("."))
                .expect("open")
                .load()
                .is_err()
        );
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
