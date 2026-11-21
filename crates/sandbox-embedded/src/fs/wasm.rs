//! The browser half of [`crate::fs`].
//!
//! Files and directories live in sorted maps, so construction and I/O need no
//! host clock or other operating-system service. Persistence remains split
//! between [`crate::snapshot`] and [`crate::opfs`].

use super::{DirEntry, SandboxFs, SandboxPath, SnapshotGuard};
use crate::fs::SANDBOX_ROOT;
use crate::snapshot::Snapshot;
use sandbox_core::error::SandboxError;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Error, ErrorKind};
use std::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};

#[derive(Debug)]
struct MemoryState {
    files: BTreeMap<String, Vec<u8>>,
    directories: BTreeSet<String>,
    dirty_files: BTreeSet<String>,
    deleted_files: BTreeSet<String>,
}

impl MemoryState {
    fn new() -> Self {
        Self {
            files: BTreeMap::new(),
            directories: BTreeSet::from([String::new()]),
            dirty_files: BTreeSet::new(),
            deleted_files: BTreeSet::new(),
        }
    }

    fn mark_written(&mut self, key: String) {
        self.deleted_files.remove(&key);
        self.dirty_files.insert(key);
    }
}

/// Paths changed since the last successful persistence commit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DirtyState {
    pub files: Vec<String>,
    pub deleted: Vec<String>,
}

/// File metadata available without reading contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryFileMeta {
    pub path: String,
    pub size: u64,
}

/// A byte-free view of the current memory tree.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemoryMetadata {
    pub files: Vec<MemoryFileMeta>,
    pub directories: Vec<String>,
}

/// An in-memory sandbox for the browser.
pub struct MemoryFs {
    state: RwLock<MemoryState>,
    transaction: RwLock<()>,
}

struct MemorySnapshotGuard<'a>(
    #[expect(dead_code, reason = "held for its lifetime")] RwLockReadGuard<'a, ()>,
);

impl SnapshotGuard for MemorySnapshotGuard<'_> {}

impl MemoryFs {
    /// Create an empty sandbox.
    pub fn new() -> Self {
        Self {
            state: RwLock::new(MemoryState::new()),
            transaction: RwLock::new(()),
        }
    }

    fn read_transaction(&self) -> Result<RwLockReadGuard<'_, ()>, SandboxError> {
        self.transaction
            .read()
            .map_err(|_| SandboxError::Other("memory workspace lock is poisoned".to_owned()))
    }

    fn write_transaction(&self) -> Result<RwLockWriteGuard<'_, ()>, SandboxError> {
        self.transaction
            .write()
            .map_err(|_| SandboxError::Other("memory workspace lock is poisoned".to_owned()))
    }

    fn read_state(&self) -> Result<RwLockReadGuard<'_, MemoryState>, SandboxError> {
        self.state
            .read()
            .map_err(|_| SandboxError::Other("memory filesystem lock is poisoned".to_owned()))
    }

    fn write_state(&self) -> Result<RwLockWriteGuard<'_, MemoryState>, SandboxError> {
        self.state
            .write()
            .map_err(|_| SandboxError::Other("memory filesystem lock is poisoned".to_owned()))
    }

    /// Changed paths since the last successful commit.
    pub fn dirty_state(&self) -> Result<DirtyState, SandboxError> {
        let state = self.read_state()?;
        Ok(DirtyState {
            files: state.dirty_files.iter().cloned().collect(),
            deleted: state.deleted_files.iter().cloned().collect(),
        })
    }

    /// Mark every currently changed path as persisted.
    pub fn mark_clean(&self) -> Result<(), SandboxError> {
        let mut state = self.write_state()?;
        state.dirty_files.clear();
        state.deleted_files.clear();
        Ok(())
    }

    /// List current paths and sizes without reading file contents.
    pub fn metadata(&self) -> Result<MemoryMetadata, SandboxError> {
        let state = self.read_state()?;
        Ok(MemoryMetadata {
            files: state
                .files
                .iter()
                .filter(|(path, _)| !path.is_empty())
                .map(|(path, bytes)| MemoryFileMeta {
                    path: (*path).clone(),
                    size: bytes.len() as u64,
                })
                .collect(),
            directories: state
                .directories
                .iter()
                .filter(|path| !path.is_empty())
                .cloned()
                .collect(),
        })
    }

    /// Replace the whole tree from a snapshot.
    pub fn restore(&mut self, snapshot: &Snapshot) -> Result<(), SandboxError> {
        let mut staged = MemoryState::new();
        for directory in &snapshot.directories {
            let path = super::resolve(SANDBOX_ROOT, directory)?;
            create_directory(&mut staged, &key(&path))?;
        }
        for file in &snapshot.files {
            let relative = file.path.trim_start_matches('/');
            let path = super::resolve(SANDBOX_ROOT, relative)?;
            let key = key(&path);
            if staged.directories.contains(&key) {
                return Err(io(ErrorKind::InvalidInput, format!("not a file: {key}")));
            }
            create_parents(&mut staged, &key)?;
            staged.files.insert(key, file.bytes.clone());
        }
        self.state = RwLock::new(staged);
        Ok(())
    }
}

impl Default for MemoryFs {
    fn default() -> Self {
        Self::new()
    }
}

impl SandboxFs for MemoryFs {
    fn snapshot_guard(&self) -> Result<Box<dyn SnapshotGuard + '_>, SandboxError> {
        Ok(Box::new(MemorySnapshotGuard(self.read_transaction()?)))
    }

    fn read(&self, path: &SandboxPath) -> Result<Vec<u8>, SandboxError> {
        let _transaction = self.read_transaction()?;
        let key = key(path);
        let state = self.read_state()?;
        if state.directories.contains(&key) {
            return Err(io(ErrorKind::InvalidInput, format!("not a file: {key}")));
        }
        state
            .files
            .get(&key)
            .cloned()
            .ok_or_else(|| io(ErrorKind::NotFound, format!("file not found: {key}")))
    }

    fn write(&self, path: &SandboxPath, contents: &[u8]) -> Result<(), SandboxError> {
        let _transaction = self.write_transaction()?;
        let key = key(path);
        let mut state = self.write_state()?;
        if state.directories.contains(&key) {
            return Err(io(ErrorKind::InvalidInput, format!("not a file: {key}")));
        }
        create_parents(&mut state, &key)?;
        state.files.insert(key.clone(), contents.to_vec());
        state.mark_written(key);
        Ok(())
    }

    fn append(&self, path: &SandboxPath, contents: &[u8]) -> Result<(), SandboxError> {
        let _transaction = self.write_transaction()?;
        let key = key(path);
        let mut state = self.write_state()?;
        if state.directories.contains(&key) {
            return Err(io(ErrorKind::InvalidInput, format!("not a file: {key}")));
        }
        create_parents(&mut state, &key)?;
        state
            .files
            .entry(key.clone())
            .or_default()
            .extend_from_slice(contents);
        state.mark_written(key);
        Ok(())
    }

    fn try_create(&self, path: &SandboxPath, contents: &[u8]) -> Result<bool, SandboxError> {
        let _transaction = self.write_transaction()?;
        let key = key(path);
        let mut state = self.write_state()?;
        if state.files.contains_key(&key) || state.directories.contains(&key) {
            return Ok(false);
        }
        create_parents(&mut state, &key)?;
        state.files.insert(key.clone(), contents.to_vec());
        state.mark_written(key);
        Ok(true)
    }

    fn try_create_dir(&self, path: &SandboxPath) -> Result<bool, SandboxError> {
        let _transaction = self.write_transaction()?;
        let key = key(path);
        let mut state = self.write_state()?;
        if state.files.contains_key(&key) || state.directories.contains(&key) {
            return Ok(false);
        }
        create_parents(&mut state, &key)?;
        state.directories.insert(key);
        Ok(true)
    }

    fn remove(&self, path: &SandboxPath) -> Result<(), SandboxError> {
        let _transaction = self.write_transaction()?;
        let key = key(path);
        let mut state = self.write_state()?;
        if state.directories.contains(&key) {
            return Err(io(ErrorKind::InvalidInput, format!("not a file: {key}")));
        }
        if state.files.remove(&key).is_none() {
            return Err(io(ErrorKind::NotFound, format!("file not found: {key}")));
        }
        state.dirty_files.remove(&key);
        state.deleted_files.insert(key);
        Ok(())
    }

    fn remove_dir_all(&self, path: &SandboxPath) -> Result<(), SandboxError> {
        let _transaction = self.write_transaction()?;
        let key = key(path);
        let mut state = self.write_state()?;
        if !state.directories.contains(&key) {
            return Err(io(
                ErrorKind::NotFound,
                format!("directory not found: {key}"),
            ));
        }
        let removed: Vec<String> = state
            .files
            .keys()
            .filter(|candidate| within(candidate, &key))
            .cloned()
            .collect();
        state.files.retain(|candidate, _| !within(candidate, &key));
        state
            .directories
            .retain(|candidate| candidate.is_empty() || !within(candidate, &key));
        for path in removed {
            state.dirty_files.remove(&path);
            state.deleted_files.insert(path);
        }
        Ok(())
    }

    fn create_dir_all(&self, path: &SandboxPath) -> Result<(), SandboxError> {
        let _transaction = self.write_transaction()?;
        let key = key(path);
        let mut state = self.write_state()?;
        create_directory(&mut state, &key)
    }

    fn list(&self, path: &SandboxPath) -> Result<Vec<DirEntry>, SandboxError> {
        let _transaction = self.read_transaction()?;
        let key = key(path);
        let state = self.read_state()?;
        if !state.directories.contains(&key) {
            return Err(io(
                ErrorKind::NotFound,
                format!("directory not found: {key}"),
            ));
        }
        let mut entries = BTreeMap::new();
        for (candidate, bytes) in &state.files {
            if parent(candidate) == key {
                entries.insert(
                    name(candidate).to_owned(),
                    DirEntry {
                        name: name(candidate).to_owned(),
                        is_dir: false,
                        size: bytes.len() as u64,
                    },
                );
            }
        }
        for candidate in &state.directories {
            if candidate != &key && parent(candidate) == key {
                entries.insert(
                    name(candidate).to_owned(),
                    DirEntry {
                        name: name(candidate).to_owned(),
                        is_dir: true,
                        size: 0,
                    },
                );
            }
        }
        Ok(entries.into_values().collect())
    }

    fn exists(&self, path: &SandboxPath) -> bool {
        let _transaction = self
            .transaction
            .read()
            .expect("bug: memory workspace lock poisoned during exists");
        let key = key(path);
        let state = self
            .state
            .read()
            .expect("bug: memory filesystem lock poisoned during exists");
        state.files.contains_key(&key) || state.directories.contains(&key)
    }

    fn is_dir(&self, path: &SandboxPath) -> bool {
        let _transaction = self
            .transaction
            .read()
            .expect("bug: memory workspace lock poisoned during is_dir");
        self.state
            .read()
            .expect("bug: memory filesystem lock poisoned during is_dir")
            .directories
            .contains(&key(path))
    }

    fn rename(&self, from: &SandboxPath, to: &SandboxPath) -> Result<(), SandboxError> {
        let _transaction = self.write_transaction()?;
        let source = key(from);
        let destination = key(to);
        let mut state = self.write_state()?;
        if state.directories.contains(&destination) {
            return Err(io(
                ErrorKind::InvalidInput,
                format!("not a file: {destination}"),
            ));
        }
        ensure_parent(&state, &destination)?;
        let bytes = state
            .files
            .remove(&source)
            .ok_or_else(|| io(ErrorKind::NotFound, format!("file not found: {source}")))?;
        state.files.insert(destination.clone(), bytes);
        state.dirty_files.remove(&source);
        state.deleted_files.insert(source);
        state.mark_written(destination);
        Ok(())
    }

    fn copy(&self, from: &SandboxPath, to: &SandboxPath) -> Result<(), SandboxError> {
        let contents = self.read(from)?;
        self.write(to, &contents)
    }

    fn commit(&self, path: &SandboxPath) -> Result<(), SandboxError> {
        let _transaction = self.read_transaction()?;
        let key = key(path);
        let state = self.read_state()?;
        if state.files.contains_key(&key) {
            Ok(())
        } else {
            Err(io(ErrorKind::NotFound, format!("file not found: {key}")))
        }
    }
}

fn key(path: &SandboxPath) -> String {
    match path.as_relative() {
        relative if relative == "." => String::new(),
        relative => relative,
    }
}

fn name(key: &str) -> &str {
    key.rsplit('/').next().unwrap_or(key)
}

fn parent(key: &str) -> String {
    key.rsplit_once('/')
        .map_or_else(String::new, |(parent, _)| parent.to_owned())
}

fn within(candidate: &str, root: &str) -> bool {
    root.is_empty() || candidate == root || candidate.starts_with(&format!("{root}/"))
}

fn create_parents(state: &mut MemoryState, key: &str) -> Result<(), SandboxError> {
    let parent = parent(key);
    create_directory(state, &parent)
}

fn create_directory(state: &mut MemoryState, key: &str) -> Result<(), SandboxError> {
    if state.files.contains_key(key) {
        return Err(io(
            ErrorKind::InvalidInput,
            format!("not a directory: {key}"),
        ));
    }
    let mut current = String::new();
    for component in key.split('/').filter(|component| !component.is_empty()) {
        if !current.is_empty() {
            current.push('/');
        }
        current.push_str(component);
        if state.files.contains_key(&current) {
            return Err(io(
                ErrorKind::InvalidInput,
                format!("not a directory: {current}"),
            ));
        }
        state.directories.insert(current.clone());
    }
    Ok(())
}

fn ensure_parent(state: &MemoryState, key: &str) -> Result<(), SandboxError> {
    let parent = parent(key);
    if state.directories.contains(&parent) {
        Ok(())
    } else {
        Err(io(
            ErrorKind::NotFound,
            format!("directory not found: {parent}"),
        ))
    }
}

fn io(kind: ErrorKind, message: String) -> SandboxError {
    SandboxError::Io(Error::new(kind, message))
}
