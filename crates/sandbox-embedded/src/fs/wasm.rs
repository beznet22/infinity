//! The browser half of [`crate::fs`].
//!
//! Files and directories live in sorted maps, so construction and I/O need no
//! host clock or other operating-system service. Persistence remains split
//! between [`crate::snapshot`] and [`crate::opfs`].

use super::{DirEntry, SandboxFs, SandboxPath};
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
}

impl MemoryState {
    fn new() -> Self {
        Self {
            files: BTreeMap::new(),
            directories: BTreeSet::from([String::new()]),
        }
    }
}

/// An in-memory sandbox for the browser.
pub struct MemoryFs {
    state: RwLock<MemoryState>,
}

impl MemoryFs {
    /// Create an empty sandbox.
    pub fn new() -> Self {
        Self {
            state: RwLock::new(MemoryState::new()),
        }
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

    /// Replace the whole tree from a snapshot.
    pub fn restore(&mut self, snapshot: &Snapshot) -> Result<(), SandboxError> {
        let mut staged = MemoryState::new();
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
    fn read(&self, path: &SandboxPath) -> Result<Vec<u8>, SandboxError> {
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
        let key = key(path);
        let mut state = self.write_state()?;
        if state.directories.contains(&key) {
            return Err(io(ErrorKind::InvalidInput, format!("not a file: {key}")));
        }
        create_parents(&mut state, &key)?;
        state.files.insert(key, contents.to_vec());
        Ok(())
    }

    fn create_new(&self, path: &SandboxPath, contents: &[u8]) -> Result<(), SandboxError> {
        let key = key(path);
        let mut state = self.write_state()?;
        if state.files.contains_key(&key) || state.directories.contains(&key) {
            return Err(SandboxError::Other(format!(
                "file already exists: {}. Use edit_file to modify existing files.",
                path.as_relative()
            )));
        }
        create_parents(&mut state, &key)?;
        state.files.insert(key, contents.to_vec());
        Ok(())
    }

    fn remove(&self, path: &SandboxPath) -> Result<(), SandboxError> {
        let key = key(path);
        let mut state = self.write_state()?;
        if state.directories.contains(&key) {
            return Err(io(ErrorKind::InvalidInput, format!("not a file: {key}")));
        }
        state
            .files
            .remove(&key)
            .map(|_| ())
            .ok_or_else(|| io(ErrorKind::NotFound, format!("file not found: {key}")))
    }

    fn remove_dir_all(&self, path: &SandboxPath) -> Result<(), SandboxError> {
        let key = key(path);
        let mut state = self.write_state()?;
        if !state.directories.contains(&key) {
            return Err(io(
                ErrorKind::NotFound,
                format!("directory not found: {key}"),
            ));
        }
        state.files.retain(|candidate, _| !within(candidate, &key));
        state
            .directories
            .retain(|candidate| candidate.is_empty() || !within(candidate, &key));
        Ok(())
    }

    fn create_dir_all(&self, path: &SandboxPath) -> Result<(), SandboxError> {
        let key = key(path);
        let mut state = self.write_state()?;
        create_directory(&mut state, &key)
    }

    fn list(&self, path: &SandboxPath) -> Result<Vec<DirEntry>, SandboxError> {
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
        let key = key(path);
        let state = self
            .state
            .read()
            .expect("bug: memory filesystem lock poisoned during exists");
        state.files.contains_key(&key) || state.directories.contains(&key)
    }

    fn is_dir(&self, path: &SandboxPath) -> bool {
        self.state
            .read()
            .expect("bug: memory filesystem lock poisoned during is_dir")
            .directories
            .contains(&key(path))
    }

    fn rename(&self, from: &SandboxPath, to: &SandboxPath) -> Result<(), SandboxError> {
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
        state.files.insert(destination, bytes);
        Ok(())
    }

    fn copy(&self, from: &SandboxPath, to: &SandboxPath) -> Result<(), SandboxError> {
        let contents = self.read(from)?;
        self.write(to, &contents)
    }

    fn commit(&self, path: &SandboxPath) -> Result<(), SandboxError> {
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
