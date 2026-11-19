//! The browser half of [`crate::fs`].
//!
//! `vfs::MemoryFS` gives synchronous file I/O inside a dedicated worker, which
//! is what lets the shell stay synchronous. Persistence is somebody else's job:
//! see `crate::snapshot` for the format and `crate::opfs` for the transport.

use super::{DirEntry, SandboxFs, SandboxPath};
use crate::snapshot::Snapshot;
use sandbox_core::error::SandboxError;
use std::io::{Read, Write};
use vfs::{MemoryFS, VfsPath};

/// An in-memory sandbox for the browser.
///
/// The host hydrates this from OPFS before the first turn and flushes it after
/// a tool settles. Keeping the working copy in memory is what makes the shell
/// synchronous: OPFS's async handle API cannot serve a synchronous `read`.
pub struct MemoryFs {
    root: VfsPath,
}

impl MemoryFs {
    /// Create an empty sandbox.
    pub fn new() -> Self {
        Self {
            root: MemoryFS::new().into(),
        }
    }

    fn vfs<E: std::fmt::Display>(error: E) -> SandboxError {
        SandboxError::Other(format!("sandbox filesystem: {error}"))
    }

    fn at(&self, path: &SandboxPath) -> Result<VfsPath, SandboxError> {
        let relative = path.as_relative();
        if relative == "." {
            return Ok(self.root.clone());
        }
        match self.root.join(&relative) {
            Ok(joined) => Ok(joined),
            Err(error) => Err(Self::vfs(format!("cannot address {relative}: {error}"))),
        }
    }

    /// Replace the whole tree from a snapshot.
    ///
    /// This is the ingest half of hydration: the host reads OPFS
    /// asynchronously, decodes it, and hands the result here. Keeping it
    /// synchronous is deliberate — [`SandboxFs`] is synchronous, and making the
    /// trait async to accommodate one backend would push `?Send` and `.await`
    /// through every command.
    pub fn restore(&mut self, snapshot: &Snapshot) -> Result<(), SandboxError> {
        self.root = MemoryFS::new().into();
        for file in &snapshot.files {
            let relative = file.path.trim_start_matches('/');
            let target = self
                .root
                .join(relative)
                .map_err(|error| Self::vfs(format!("{}: {error}", file.path)))?;
            target.parent().create_dir_all().map_err(Self::vfs)?;
            let mut handle = target.create_file().map_err(Self::vfs)?;
            handle.write_all(&file.bytes).map_err(Self::vfs)?;
        }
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
        let mut file = self.at(path)?.open_file().map_err(Self::vfs)?;
        let mut buffer = Vec::new();
        file.read_to_end(&mut buffer).map_err(Self::vfs)?;
        Ok(buffer)
    }

    fn write(&self, path: &SandboxPath, contents: &[u8]) -> Result<(), SandboxError> {
        let target = self.at(path)?;
        target.parent().create_dir_all().map_err(Self::vfs)?;
        let mut file = target.create_file().map_err(Self::vfs)?;
        file.write_all(contents).map_err(Self::vfs)?;
        Ok(())
    }

    /// Create a file, refusing one that exists.
    ///
    /// A memory filesystem has no `O_EXCL`, and it does not need one: one
    /// worker owns the sandbox under a Web Lock, and the filesystem is
    /// synchronous, so two creates cannot interleave. The check is here for
    /// the error message, not for the race.
    fn create_new(&self, path: &SandboxPath, contents: &[u8]) -> Result<(), SandboxError> {
        if self.exists(path) {
            return Err(SandboxError::Other(format!(
                "file already exists: {}. Use edit_file to modify existing files.",
                path.as_relative()
            )));
        }
        self.write(path, contents)
    }

    fn remove(&self, path: &SandboxPath) -> Result<(), SandboxError> {
        self.at(path)?.remove_file().map_err(Self::vfs)?;
        Ok(())
    }

    fn remove_dir_all(&self, path: &SandboxPath) -> Result<(), SandboxError> {
        self.at(path)?.remove_dir_all().map_err(Self::vfs)?;
        Ok(())
    }

    fn create_dir_all(&self, path: &SandboxPath) -> Result<(), SandboxError> {
        self.at(path)?.create_dir_all().map_err(Self::vfs)?;
        Ok(())
    }

    fn list(&self, path: &SandboxPath) -> Result<Vec<DirEntry>, SandboxError> {
        let dir = self.at(path)?;
        let mut entries = Vec::new();
        for child in dir.read_dir().map_err(Self::vfs)? {
            let name = child.filename();
            let is_dir = child.is_dir().unwrap_or(false);
            let size = if is_dir {
                0
            } else {
                child.metadata().map(|m| m.len).unwrap_or(0)
            };
            entries.push(DirEntry { name, is_dir, size });
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(entries)
    }

    fn exists(&self, path: &SandboxPath) -> bool {
        self.at(path)
            .ok()
            .and_then(|p| p.exists().ok())
            .unwrap_or(false)
    }

    fn is_dir(&self, path: &SandboxPath) -> bool {
        self.at(path)
            .ok()
            .and_then(|p| p.is_dir().ok())
            .unwrap_or(false)
    }

    fn rename(&self, from: &SandboxPath, to: &SandboxPath) -> Result<(), SandboxError> {
        let target = self.at(to)?;
        self.at(from)?.move_file(&target).map_err(Self::vfs)?;
        Ok(())
    }

    fn copy(&self, from: &SandboxPath, to: &SandboxPath) -> Result<(), SandboxError> {
        let contents = self.read(from)?;
        self.write(to, &contents)
    }
}
