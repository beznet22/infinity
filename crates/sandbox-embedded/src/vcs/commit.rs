//! Commits, and the tree walk that feeds them.
//!
//! A commit needs a tree, a tree needs a walk of the working copy, and a walk
//! needs to skip `.git` itself — otherwise every commit contains the objects it
//! just wrote.

use gix_hash::ObjectId;
use gix_object::tree::EntryKind;
use sandbox_core::error::SandboxError;

use crate::fs::{SandboxFs, SandboxPath, resolve};
use crate::vcs::commands::JJ_DIR;
use crate::vcs::objects::{GIT_DIR, ObjectStore, TreeEntry};

/// A person, for the commit header. Git rejects a commit without one.
#[derive(Debug, Clone)]
pub struct Signature {
    /// Display name.
    pub name: String,
    /// Email address.
    pub email: String,
    /// Seconds since the Unix epoch.
    pub seconds: i64,
}

impl Default for Signature {
    fn default() -> Self {
        // A sandbox has no OS user, so a stated placeholder is better than a
        // panic or a fabricated person. The UI shows it, so it is named.
        Self {
            name: "EdApex Sandbox".to_owned(),
            email: "sandbox@localhost".to_owned(),
            seconds: 0,
        }
    }
}

/// Write a tree for a directory, recursing into subdirectories.
///
/// `.git` is skipped at the root: including it would make a commit contain the
/// store that holds it, which grows without bound.
pub fn write_tree_for(
    store: &ObjectStore<'_>,
    fs: &dyn SandboxFs,
    dir: &SandboxPath,
    is_root: bool,
) -> Result<ObjectId, SandboxError> {
    write_tree(store, fs, dir, is_root, "", None)?
        .ok_or_else(|| SandboxError::Other("git: root tree was not written".to_owned()))
}

/// Write a tree containing only staged relative paths.
pub fn write_tree_for_selected(
    store: &ObjectStore<'_>,
    fs: &dyn SandboxFs,
    root: &SandboxPath,
    selected: &std::collections::BTreeSet<String>,
) -> Result<ObjectId, SandboxError> {
    write_tree(store, fs, root, true, "", Some(selected))?
        .ok_or_else(|| SandboxError::Other("git commit: staged tree is empty".to_owned()))
}

fn write_tree(
    store: &ObjectStore<'_>,
    fs: &dyn SandboxFs,
    dir: &SandboxPath,
    is_root: bool,
    prefix: &str,
    selected: Option<&std::collections::BTreeSet<String>>,
) -> Result<Option<ObjectId>, SandboxError> {
    let mut entries = Vec::new();
    for entry in fs.list(dir)? {
        if is_root && (entry.name == GIT_DIR || entry.name == JJ_DIR) {
            continue;
        }
        let relative = if prefix.is_empty() {
            entry.name.clone()
        } else {
            format!("{prefix}/{}", entry.name)
        };
        let child = resolve(&dir.as_virtual(), &entry.name)?;
        if entry.is_dir {
            if let Some(tree) = write_tree(store, fs, &child, false, &relative, selected)? {
                entries.push(TreeEntry {
                    mode: EntryKind::Tree.into(),
                    name: entry.name,
                    id: tree,
                });
            }
        } else if selected.is_none_or(|paths| paths.contains(&relative)) {
            let id = store.write_blob(&fs.read(&child)?)?;
            entries.push(TreeEntry {
                mode: EntryKind::Blob.into(),
                name: entry.name,
                id,
            });
        }
    }
    if is_root || !entries.is_empty() || selected.is_none() {
        store.write_tree(entries).map(Some)
    } else {
        Ok(None)
    }
}

/// Write a commit object and return its id.
pub fn write_commit(
    store: &ObjectStore<'_>,
    tree: ObjectId,
    parents: Vec<ObjectId>,
    message: &str,
    author: &Signature,
) -> Result<ObjectId, SandboxError> {
    let signature = gix_actor_signature(author);
    let commit = gix_object::Commit {
        tree,
        parents: parents.into_iter().collect(),
        author: signature.clone(),
        committer: signature,
        encoding: None,
        message: message.into(),
        extra_headers: Vec::new(),
    };
    store.write_object(&commit)
}

/// Build the gix signature.
///
/// `gix-object` re-exports the actor type through its own dependency, so the
/// version must come from there rather than a second `gix-actor` in the
/// manifest — two versions of the crate produce two incompatible types.
fn gix_actor_signature(author: &Signature) -> gix_actor::Signature {
    gix_actor::Signature {
        name: author.name.clone().into(),
        email: author.email.clone().into(),
        time: gix_actor::date::Time {
            seconds: author.seconds,
            offset: 0,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::tests_support::{at, memory};

    #[test]
    fn a_tree_covers_every_file_except_dot_git() {
        let (fs, _dir) = memory();
        fs.write(&at("a.txt"), b"a").expect("write");
        fs.write(&at("nested/b.txt"), b"b").expect("write");
        fs.write(&at(".jj/sandbox-v1.json"), b"{}")
            .expect("write jj state");
        let store = ObjectStore::init(fs.as_ref(), &at(".")).expect("init");

        let tree = write_tree_for(&store, fs.as_ref(), &at("."), true).expect("tree");
        let body = store.read_object(tree).expect("read");
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("a.txt"), "{text}");
        assert!(text.contains("nested"), "{text}");
        assert!(
            !text.contains(".git"),
            "the object store must not contain itself"
        );
        assert!(
            !text.contains(".jj"),
            "mutable jj state must not enter committed content"
        );
    }

    #[test]
    fn a_commit_names_its_tree_and_message() {
        let (fs, _dir) = memory();
        fs.write(&at("a.txt"), b"a").expect("write");
        let store = ObjectStore::init(fs.as_ref(), &at(".")).expect("init");
        let tree = write_tree_for(&store, fs.as_ref(), &at("."), true).expect("tree");
        let commit =
            write_commit(&store, tree, Vec::new(), "first", &Signature::default()).expect("commit");

        let body = String::from_utf8_lossy(&store.read_object(commit).expect("read")).into_owned();
        assert!(body.contains("first"), "{body}");
        assert!(body.contains(&tree.to_string()), "{body}");
        assert!(body.contains("EdApex Sandbox"), "{body}");
    }

    #[test]
    fn an_empty_directory_produces_an_empty_tree_not_an_error() {
        let (fs, _dir) = memory();
        let store = ObjectStore::init(fs.as_ref(), &at(".")).expect("init");
        let tree = write_tree_for(&store, fs.as_ref(), &at("."), true).expect("tree");
        assert!(store.read_object(tree).expect("read").is_empty());
    }
}
