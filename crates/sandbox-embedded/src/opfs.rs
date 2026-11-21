//! OPFS transport for a sandbox snapshot.
//!
//! [`crate::snapshot`] defines the format and does the tree walk; this module
//! moves those bytes to and from `navigator.storage.getDirectory()`. It is the
//! only asynchronous part of persistence, and it exists as its own module so
//! the rule is visible: **the filesystem stays synchronous, the transport does
//! not.**
//!
//! | Target | Behaviour |
//! |---|---|
//! | `wasm32` | reads/writes `<opfs root>/<name>` |
//! | native | typed error — a desktop host has a real filesystem, and giving it a silent no-op would hide a wiring mistake |
//!
//! The filename is fixed per sandbox rather than derived from a thread id: one
//! worker owns one sandbox, and a second writer to the same file is the defect
//! the Web Lock in the host already prevents.

#[cfg(target_family = "wasm")]
use std::cell::RefCell;
#[cfg(target_family = "wasm")]
use std::collections::{BTreeMap, BTreeSet};
#[cfg(target_family = "wasm")]
use std::future::Future;

use sandbox_core::error::SandboxError;
#[cfg(target_family = "wasm")]
use serde::{Deserialize, Serialize};

use crate::fs::SandboxFs;
#[cfg(target_family = "wasm")]
use crate::fs::{MemoryFileMeta, MemoryFs, SANDBOX_ROOT, resolve};
#[cfg(target_family = "wasm")]
use crate::snapshot::SnapshotDecoder;
use crate::snapshot::{Snapshot, SnapshotLimits, SnapshotStream};
#[cfg(target_family = "wasm")]
use crate::snapshot::{SnapshotFile, validate_limits, validate_path};

#[cfg(target_family = "wasm")]
use wasm_bindgen::JsCast;

/// Where a snapshot lives inside the origin's OPFS.
pub const SNAPSHOT_FILE: &str = "sandbox-v1.snap";
#[cfg(target_family = "wasm")]
const V2_DIRECTORY: &str = "sandbox-v2";
#[cfg(target_family = "wasm")]
const WORKSPACES_DIRECTORY: &str = "workspaces";
#[cfg(target_family = "wasm")]
const DEFAULT_WORKSPACE: &str = "default";
#[cfg(target_family = "wasm")]
const BLOB_DIRECTORY: &str = "blobs";
#[cfg(target_family = "wasm")]
const MANIFEST_FILE: &str = "manifest-v1.json";
#[cfg(target_family = "wasm")]
const MANIFEST_BACKUP_FILE: &str = "manifest-v1.backup.json";
#[cfg(target_family = "wasm")]
const STREAM_FILE: &str = "stream-v2.bin";

#[cfg(target_family = "wasm")]
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Manifest {
    version: u8,
    generation: u64,
    files: Vec<ManifestFile>,
    directories: Vec<String>,
}

#[cfg(target_family = "wasm")]
impl Default for Manifest {
    fn default() -> Self {
        Self {
            version: 1,
            generation: 0,
            files: Vec::new(),
            directories: Vec::new(),
        }
    }
}

#[cfg(target_family = "wasm")]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ManifestFile {
    path: String,
    size: u64,
    checksum: u32,
    blob: String,
}

/// What one incremental commit changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IncrementalCommit {
    pub generation: u64,
    pub written_files: usize,
    pub reused_files: usize,
    pub deleted_files: usize,
}

/// The origin's current storage budget and persistence state.
///
/// Browser estimates are approximate: the quota is a ceiling for the whole
/// origin, not this workspace, and usage includes sibling browser storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StorageHealth {
    pub usage: u64,
    pub quota: u64,
    pub persisted: Option<bool>,
}

#[cfg(target_family = "wasm")]
fn validate_workspace_id(workspace: &str) -> Result<(), SandboxError> {
    if workspace.is_empty()
        || workspace.len() > 128
        || workspace == "."
        || workspace == ".."
        || !workspace
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err(SandboxError::Other(format!(
            "opfs: invalid workspace id {workspace:?}"
        )));
    }
    Ok(())
}

/// Read the snapshot, or `None` when this origin has never written one.
#[cfg(target_family = "wasm")]
pub async fn read() -> Result<Option<Snapshot>, SandboxError> {
    read_with_limits(SnapshotLimits::default()).await
}

/// Read the origin's approximate usage/quota and persistence state.
#[cfg(target_family = "wasm")]
pub async fn storage_health() -> Result<StorageHealth, SandboxError> {
    let storage = storage_manager()?;
    let estimate = wasm_bindgen_futures::JsFuture::from(
        storage
            .estimate()
            .map_err(|error| transport("estimate storage", error))?,
    )
    .await
    .map_err(|error| transport("estimate storage", error))?;
    let usage = js_sys::Reflect::get(&estimate, &wasm_bindgen::JsValue::from_str("usage"))
        .map_err(|error| transport("read storage usage", error))?
        .as_f64()
        .ok_or_else(|| SandboxError::Other("opfs: storage usage is unavailable".to_owned()))?;
    let quota = js_sys::Reflect::get(&estimate, &wasm_bindgen::JsValue::from_str("quota"))
        .map_err(|error| transport("read storage quota", error))?
        .as_f64()
        .ok_or_else(|| SandboxError::Other("opfs: storage quota is unavailable".to_owned()))?;
    let persisted = optional_persisted(&storage).await?;
    Ok(StorageHealth {
        usage: usage.max(0.0) as u64,
        quota: quota.max(0.0) as u64,
        persisted,
    })
}

/// Ask the browser for best-effort persistent storage.
///
/// Chromium and Firefox expose this from a Window; worker support varies, so
/// callers receive a typed error instead of a guessed result when unavailable.
#[cfg(target_family = "wasm")]
pub async fn request_persistence() -> Result<bool, SandboxError> {
    let storage = storage_manager()?;
    let persist = js_sys::Reflect::get(&storage, &wasm_bindgen::JsValue::from_str("persist"))
        .map_err(|error| transport("resolve storage persistence", error))?;
    let persist: js_sys::Function = persist.dyn_into().map_err(|_| {
        SandboxError::Other("opfs: persistent storage is unavailable in this context".to_owned())
    })?;
    let result = wasm_bindgen_futures::JsFuture::from(
        persist
            .call0(&storage)
            .map_err(|error| transport("request persistent storage", error))?
            .unchecked_into::<js_sys::Promise>(),
    )
    .await
    .map_err(|error| transport("request persistent storage", error))?;
    result.as_bool().ok_or_else(|| {
        SandboxError::Other("opfs: persistence request returned no decision".to_owned())
    })
}

/// Read and decode in bounded slices.
#[cfg(target_family = "wasm")]
pub async fn read_with_limits(limits: SnapshotLimits) -> Result<Option<Snapshot>, SandboxError> {
    read_workspace_with_limits(DEFAULT_WORKSPACE, limits).await
}

/// Read and decode one namespaced workspace under its exclusive Web Lock.
#[cfg(target_family = "wasm")]
pub async fn read_workspace_with_limits(
    workspace: &str,
    limits: SnapshotLimits,
) -> Result<Option<Snapshot>, SandboxError> {
    let _guard = acquire_workspace_guard(workspace).await?;
    if let Some(snapshot) = read_incremental_workspace_with_limits(workspace, limits).await? {
        return Ok(Some(snapshot));
    }
    if let Some(bytes) = read_workspace_stream(workspace).await? {
        let mut decoder = SnapshotDecoder::new(limits)?;
        decoder.push(&bytes)?;
        return decoder.finish().map(Some);
    }
    if workspace != DEFAULT_WORKSPACE {
        return Ok(None);
    }
    let Some(file) = open_file(false).await? else {
        return Ok(None);
    };
    let file = file
        .get_file()
        .await
        .map_err(|error| transport("read", error))?
        .dyn_into::<web_sys::File>()
        .map_err(|error| transport("read", error))?;
    let size = file.size() as u64;
    let mut decoder = SnapshotDecoder::new(limits)?;
    let mut offset = 0u64;
    while offset < size {
        let end = (offset + limits.chunk_bytes as u64).min(size);
        let blob = file
            .slice_with_f64_and_f64(offset as f64, end as f64)
            .map_err(|error| transport("read slice", error))?;
        let buffer = blob
            .array_buffer()
            .await
            .map_err(|error| transport("read slice", error))?;
        let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
        if bytes.is_empty() {
            return Err(SandboxError::Other(
                "opfs: snapshot read made no progress".to_owned(),
            ));
        }
        decoder.push(&bytes)?;
        offset = end;
    }
    decoder.finish().map(Some)
}

/// Write the snapshot, replacing whatever was there.
#[cfg(target_family = "wasm")]
pub async fn write(snapshot: &Snapshot) -> Result<(), SandboxError> {
    write_workspace(DEFAULT_WORKSPACE, snapshot, SnapshotLimits::default()).await
}

/// Write a snapshot into a namespaced workspace under its exclusive Web Lock.
#[cfg(target_family = "wasm")]
pub async fn write_workspace(
    workspace: &str,
    snapshot: &Snapshot,
    limits: SnapshotLimits,
) -> Result<(), SandboxError> {
    let mut stream = SnapshotStream::from_snapshot(snapshot, limits)?;
    write_stream_workspace(workspace, &mut stream).await
}

/// Capture and write a live filesystem without materialising an archive image.
#[cfg(target_family = "wasm")]
pub async fn write_fs(fs: &dyn SandboxFs, limits: SnapshotLimits) -> Result<(), SandboxError> {
    write_fs_workspace(DEFAULT_WORKSPACE, fs, limits).await
}

/// Capture and write one namespaced workspace.
#[cfg(target_family = "wasm")]
pub async fn write_fs_workspace(
    workspace: &str,
    fs: &dyn SandboxFs,
    limits: SnapshotLimits,
) -> Result<(), SandboxError> {
    let mut stream = SnapshotStream::capture(fs, limits)?;
    write_stream_workspace(workspace, &mut stream).await
}

/// Consume a bounded snapshot stream into one OPFS file.
#[cfg(target_family = "wasm")]
pub async fn write_stream(stream: &mut SnapshotStream<'_>) -> Result<(), SandboxError> {
    write_stream_workspace(DEFAULT_WORKSPACE, stream).await
}

/// Consume a bounded stream into a workspace's full-snapshot file.
#[cfg(target_family = "wasm")]
pub async fn write_stream_workspace(
    workspace: &str,
    stream: &mut SnapshotStream<'_>,
) -> Result<(), SandboxError> {
    let _guard = acquire_workspace_guard(workspace).await?;
    let file = if workspace == DEFAULT_WORKSPACE {
        open_file(true).await?
    } else {
        let root = workspace_root(workspace, true)
            .await?
            .ok_or_else(|| SandboxError::Other("opfs: cannot create workspace".to_owned()))?;
        open_named_file(&root, STREAM_FILE, true).await?
    }
    .ok_or_else(|| SandboxError::Other("opfs: could not create the snapshot file".to_owned()))?;
    let writable = create_exclusive_writable(&file).await?;
    let writable: web_sys::FileSystemWritableFileStream = writable
        .dyn_into()
        .map_err(|error| transport("write", error))?;
    while let Some(chunk) = stream.next_chunk()? {
        let write = writable
            .write_with_u8_array(&chunk)
            .map_err(|error| transport("write", error))?;
        wasm_bindgen_futures::JsFuture::from(write)
            .await
            .map_err(|error| transport("write", error))?;
    }
    wasm_bindgen_futures::JsFuture::from(writable.close())
        .await
        .map_err(|error| transport("write", error))?;
    Ok(())
}

/// Persist only files dirtied since the previous successful commit.
#[cfg(target_family = "wasm")]
pub async fn write_incremental(
    fs: &MemoryFs,
    limits: SnapshotLimits,
) -> Result<IncrementalCommit, SandboxError> {
    write_incremental_workspace(DEFAULT_WORKSPACE, fs, limits).await
}

/// Persist dirty files for one namespaced workspace under its exclusive lock.
#[cfg(target_family = "wasm")]
pub async fn write_incremental_workspace(
    workspace: &str,
    fs: &MemoryFs,
    limits: SnapshotLimits,
) -> Result<IncrementalCommit, SandboxError> {
    let _guard = acquire_workspace_guard(workspace).await?;
    validate_limits(limits)?;
    let metadata = fs.metadata()?;
    let dirty = fs.dirty_state()?;
    let dirty: BTreeSet<String> = dirty.files.into_iter().collect();
    let previous = load_manifest_with_limits(workspace, SnapshotLimits::default())
        .await?
        .unwrap_or_default();
    let previous_blobs: BTreeSet<String> = previous
        .files
        .iter()
        .map(|entry| entry.blob.clone())
        .collect();
    let previous_backup = load_backup_manifest(workspace).await?.unwrap_or_default();
    let mut old_files: BTreeMap<String, ManifestFile> = previous
        .files
        .into_iter()
        .map(|entry| (entry.path.clone(), entry))
        .collect();

    let root = workspace_root(workspace, true)
        .await?
        .ok_or_else(|| SandboxError::Other("opfs: cannot create v2 root".to_owned()))?;
    let blobs = child_directory(&root, BLOB_DIRECTORY, true)
        .await?
        .ok_or_else(|| SandboxError::Other("opfs: cannot create blob root".to_owned()))?;

    if metadata.files.len() > limits.max_entries {
        return Err(SandboxError::Other(format!(
            "snapshot: entry count exceeds {}",
            limits.max_entries
        )));
    }
    let mut files = Vec::with_capacity(metadata.files.len());
    let mut written_files = 0;
    let mut reused_files = 0;
    let mut new_blobs = Vec::new();
    let mut total = 0u64;
    for file in metadata.files {
        validate_path(&file.path, limits)?;
        if file.size > limits.max_file_bytes {
            return Err(SandboxError::Other(format!(
                "snapshot: {} exceeds file size limit {}",
                file.path, limits.max_file_bytes
            )));
        }
        total = total
            .checked_add(file.size)
            .ok_or_else(|| SandboxError::Other("snapshot: byte count overflow".to_owned()))?;
        if total > limits.max_total_bytes {
            return Err(SandboxError::Other(format!(
                "snapshot: total bytes exceed {}",
                limits.max_total_bytes
            )));
        }
        if let Some(existing) = old_files.remove(&file.path)
            && !dirty.contains(&file.path)
            && existing.size == file.size
        {
            files.push(existing);
            reused_files += 1;
            continue;
        }
        let (entry, wrote_blob) = persist_file(fs, &blobs, &file, limits).await?;
        if wrote_blob {
            new_blobs.push(entry.blob.clone());
        }
        files.push(entry);
        written_files += 1;
    }
    let deleted_files = old_files.len();
    let generation = previous
        .generation
        .checked_add(1)
        .ok_or_else(|| SandboxError::Other("snapshot: generation overflow".to_owned()))?;
    let mut directories = metadata.directories;
    for path in &directories {
        validate_path(path, limits)?;
    }
    directories.sort();
    let manifest = Manifest {
        version: 1,
        generation,
        files,
        directories,
    };
    let encoded = serde_json::to_vec(&manifest)
        .map_err(|error| SandboxError::Other(format!("opfs: cannot encode manifest: {error}")))?;
    let mut commit_error = None;
    if let Some(current) = read_named_file(&root, MANIFEST_FILE).await? {
        if let Err(error) = write_named_file(&root, MANIFEST_BACKUP_FILE, &current).await {
            commit_error = Some(error);
        }
    }
    if commit_error.is_none()
        && let Err(error) = write_named_file(&root, MANIFEST_FILE, &encoded).await
    {
        commit_error = Some(error);
    }
    if let Some(error) = commit_error {
        let mut cleanup_failures = Vec::new();
        for blob in &new_blobs {
            if let Err(cleanup) = remove_named_file(&blobs, blob).await {
                cleanup_failures.push(cleanup.to_string());
            }
        }
        if cleanup_failures.is_empty() {
            return Err(error);
        }
        return Err(SandboxError::Other(format!(
            "{error}; commit cleanup also failed: {}",
            cleanup_failures.join("; ")
        )));
    }

    let mut retained: BTreeSet<&str> = manifest
        .files
        .iter()
        .map(|entry| entry.blob.as_str())
        .collect();
    retained.extend(previous_blobs.iter().map(String::as_str));
    for stale in previous_backup.files {
        if !retained.contains(stale.blob.as_str()) {
            remove_named_file(&blobs, &stale.blob).await?;
        }
    }
    fs.mark_clean()?;
    Ok(IncrementalCommit {
        generation,
        written_files,
        reused_files,
        deleted_files,
    })
}

#[cfg(target_family = "wasm")]
async fn persist_file(
    fs: &MemoryFs,
    blobs: &web_sys::FileSystemDirectoryHandle,
    file: &MemoryFileMeta,
    limits: SnapshotLimits,
) -> Result<(ManifestFile, bool), SandboxError> {
    let path = resolve(SANDBOX_ROOT, &file.path)?;
    let bytes = fs.read(&path)?;
    if bytes.len() as u64 != file.size {
        return Err(SandboxError::Other(format!(
            "snapshot: {} changed while being committed",
            file.path
        )));
    }
    let checksum = crc32fast::hash(&bytes);
    let blob = format!("{checksum:08x}-{:016x}", file.size);
    if let Some(existing) = read_named_file(blobs, &blob).await? {
        if existing.len() as u64 == file.size && crc32fast::hash(&existing) == checksum {
            return Ok((
                ManifestFile {
                    path: file.path.clone(),
                    size: file.size,
                    checksum,
                    blob,
                },
                false,
            ));
        }
    }
    if let Err(error) = write_named_file(blobs, &blob, &bytes).await {
        return match remove_named_file(blobs, &blob).await {
            Ok(()) => Err(error),
            Err(cleanup) => Err(SandboxError::Other(format!(
                "{error}; partial blob cleanup failed: {cleanup}"
            ))),
        };
    }
    if file.size > limits.max_file_bytes {
        return Err(SandboxError::Other(format!(
            "snapshot: {} exceeds file size limit {}",
            file.path, limits.max_file_bytes
        )));
    }
    Ok((
        ManifestFile {
            path: file.path.clone(),
            size: file.size,
            checksum,
            blob,
        },
        true,
    ))
}

#[cfg(target_family = "wasm")]
async fn read_incremental_workspace_with_limits(
    workspace: &str,
    limits: SnapshotLimits,
) -> Result<Option<Snapshot>, SandboxError> {
    let Some(manifest) = load_manifest_with_limits(workspace, limits).await? else {
        return Ok(None);
    };
    if manifest.version != 1 {
        return Err(SandboxError::Other(format!(
            "snapshot: unsupported manifest version {}",
            manifest.version
        )));
    }
    if manifest.files.len() > limits.max_entries {
        return Err(SandboxError::Other(format!(
            "snapshot: entry count exceeds {}",
            limits.max_entries
        )));
    }
    let root = workspace_root(workspace, false)
        .await?
        .ok_or_else(|| SandboxError::Other("opfs: v2 directory disappeared".to_owned()))?;
    let blobs = child_directory(&root, BLOB_DIRECTORY, false)
        .await?
        .ok_or_else(|| SandboxError::Other("opfs: blob directory is missing".to_owned()))?;
    let mut files = Vec::with_capacity(manifest.files.len());
    let mut seen = BTreeSet::new();
    let mut total = 0u64;
    for entry in manifest.files {
        validate_path(&entry.path, limits)?;
        if !seen.insert(entry.path.clone()) {
            return Err(SandboxError::Other(format!(
                "snapshot: duplicate path: {}",
                entry.path
            )));
        }
        if !is_blob_name(&entry.blob) {
            return Err(SandboxError::Other(format!(
                "snapshot: invalid blob name for {}",
                entry.path
            )));
        }
        if entry.size > limits.max_file_bytes {
            return Err(SandboxError::Other(format!(
                "snapshot: {} exceeds file size limit {}",
                entry.path, limits.max_file_bytes
            )));
        }
        total = total
            .checked_add(entry.size)
            .ok_or_else(|| SandboxError::Other("snapshot: byte count overflow".to_owned()))?;
        if total > limits.max_total_bytes {
            return Err(SandboxError::Other(format!(
                "snapshot: total bytes exceed {}",
                limits.max_total_bytes
            )));
        }
        let bytes = read_named_file(&blobs, &entry.blob).await?.ok_or_else(|| {
            SandboxError::Other(format!("snapshot: missing blob for {}", entry.path))
        })?;
        if bytes.len() as u64 != entry.size || crc32fast::hash(&bytes) != entry.checksum {
            return Err(SandboxError::Other(format!(
                "snapshot: corrupt blob for {}",
                entry.path
            )));
        }
        files.push(SnapshotFile {
            path: entry.path,
            bytes,
        });
    }
    for path in &manifest.directories {
        validate_path(path, limits)?;
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(Some(Snapshot {
        files,
        directories: manifest.directories,
    }))
}

#[cfg(target_family = "wasm")]
fn is_blob_name(name: &str) -> bool {
    let Some((checksum, size)) = name.split_once('-') else {
        return false;
    };
    checksum.len() == 8
        && size.len() == 16
        && checksum.bytes().all(|byte| byte.is_ascii_hexdigit())
        && size.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(target_family = "wasm")]
async fn load_manifest_with_limits(
    workspace: &str,
    limits: SnapshotLimits,
) -> Result<Option<Manifest>, SandboxError> {
    let Some(root) = workspace_root(workspace, false).await? else {
        return Ok(None);
    };
    let main = read_named_file(&root, MANIFEST_FILE).await?;
    let backup = read_named_file(&root, MANIFEST_BACKUP_FILE).await?;
    let Some(bytes) = main.as_ref().or(backup.as_ref()) else {
        return Ok(None);
    };
    match decode_manifest(bytes, limits) {
        Ok(manifest) => Ok(Some(manifest)),
        Err(main_error) => {
            let Some(backup) = backup
                .as_ref()
                .filter(|backup| Some(*backup) != main.as_ref())
            else {
                return Err(main_error);
            };
            decode_manifest(backup, limits)
                .map(Some)
                .map_err(|backup_error| {
                    SandboxError::Other(format!(
                        "{main_error}; backup manifest also failed: {backup_error}"
                    ))
                })
        }
    }
}

#[cfg(target_family = "wasm")]
async fn load_backup_manifest(workspace: &str) -> Result<Option<Manifest>, SandboxError> {
    let Some(root) = workspace_root(workspace, false).await? else {
        return Ok(None);
    };
    let Some(bytes) = read_named_file(&root, MANIFEST_BACKUP_FILE).await? else {
        return Ok(None);
    };
    // The backup is disposable recovery state. A corrupt backup is replaced by
    // this commit; only failures to read it are errors.
    Ok(decode_manifest(&bytes, SnapshotLimits::default()).ok())
}

#[cfg(target_family = "wasm")]
fn decode_manifest(bytes: &[u8], limits: SnapshotLimits) -> Result<Manifest, SandboxError> {
    let manifest_bound = limits
        .max_entries
        .checked_mul(limits.max_path_bytes.saturating_add(128))
        .ok_or_else(|| SandboxError::Other("snapshot: manifest bound overflow".to_owned()))?;
    if bytes.len() > manifest_bound {
        return Err(SandboxError::Other(
            "snapshot: manifest exceeds its configured bound".to_owned(),
        ));
    }
    serde_json::from_slice(bytes)
        .map_err(|error| SandboxError::Other(format!("snapshot: corrupt manifest: {error}")))
}

#[cfg(target_family = "wasm")]
async fn v2_root(create: bool) -> Result<Option<web_sys::FileSystemDirectoryHandle>, SandboxError> {
    let Some(root) = directory().await? else {
        return Ok(None);
    };
    child_directory(&root, V2_DIRECTORY, create).await
}

#[cfg(target_family = "wasm")]
async fn workspace_root(
    workspace: &str,
    create: bool,
) -> Result<Option<web_sys::FileSystemDirectoryHandle>, SandboxError> {
    validate_workspace_id(workspace)?;
    let Some(base) = v2_root(create).await? else {
        return Ok(None);
    };
    if workspace == DEFAULT_WORKSPACE {
        return Ok(Some(base));
    }
    let Some(workspaces) = child_directory(&base, WORKSPACES_DIRECTORY, create).await? else {
        return Ok(None);
    };
    child_directory(&workspaces, workspace, create).await
}

#[cfg(target_family = "wasm")]
async fn read_workspace_stream(workspace: &str) -> Result<Option<Vec<u8>>, SandboxError> {
    let Some(root) = workspace_root(workspace, false).await? else {
        return Ok(None);
    };
    read_named_file(&root, STREAM_FILE).await
}

#[cfg(target_family = "wasm")]
async fn open_named_file(
    root: &web_sys::FileSystemDirectoryHandle,
    name: &str,
    create: bool,
) -> Result<Option<web_sys::FileSystemFileHandle>, SandboxError> {
    let options = web_sys::FileSystemGetFileOptions::new();
    options.set_create(create);
    match wasm_bindgen_futures::JsFuture::from(root.get_file_handle_with_options(name, &options))
        .await
    {
        Ok(value) => value
            .dyn_into::<web_sys::FileSystemFileHandle>()
            .map(Some)
            .map_err(|error| transport("open file handle", error)),
        Err(error) if !create && is_not_found(&error) => Ok(None),
        Err(error) => Err(transport("open", error)),
    }
}

#[cfg(target_family = "wasm")]
async fn child_directory(
    parent: &web_sys::FileSystemDirectoryHandle,
    name: &str,
    create: bool,
) -> Result<Option<web_sys::FileSystemDirectoryHandle>, SandboxError> {
    let options = web_sys::FileSystemGetDirectoryOptions::new();
    options.set_create(create);
    match wasm_bindgen_futures::JsFuture::from(
        parent.get_directory_handle_with_options(name, &options),
    )
    .await
    {
        Ok(value) => value
            .dyn_into::<web_sys::FileSystemDirectoryHandle>()
            .map(Some)
            .map_err(|error| transport("open directory handle", error)),
        Err(error) if !create && is_not_found(&error) => Ok(None),
        Err(error) => Err(transport("open directory", error)),
    }
}

#[cfg(target_family = "wasm")]
async fn create_exclusive_writable(
    file: &web_sys::FileSystemFileHandle,
) -> Result<wasm_bindgen::JsValue, SandboxError> {
    let options = js_sys::Object::new();
    js_sys::Reflect::set(
        &options,
        &wasm_bindgen::JsValue::from_str("mode"),
        &wasm_bindgen::JsValue::from_str("exclusive"),
    )
    .map_err(|error| transport("build writable options", error))?;
    let create = js_sys::Reflect::get(file, &wasm_bindgen::JsValue::from_str("createWritable"))
        .map_err(|error| transport("resolve createWritable", error))?;
    let create: js_sys::Function = create
        .dyn_into()
        .map_err(|error| transport("cast createWritable", error))?;
    wasm_bindgen_futures::JsFuture::from(
        create
            .call1(file, &options)
            .map_err(|error| transport("create writable", error))?
            .unchecked_into::<js_sys::Promise>(),
    )
    .await
    .map_err(|error| transport("create writable", error))
}

#[cfg(target_family = "wasm")]
async fn write_named_file(
    directory: &web_sys::FileSystemDirectoryHandle,
    name: &str,
    bytes: &[u8],
) -> Result<(), SandboxError> {
    let options = web_sys::FileSystemGetFileOptions::new();
    options.set_create(true);
    let handle = wasm_bindgen_futures::JsFuture::from(
        directory.get_file_handle_with_options(name, &options),
    )
    .await
    .map_err(|error| transport("open file", error))?
    .dyn_into::<web_sys::FileSystemFileHandle>()
    .map_err(|error| transport("open file", error))?;
    let writable = create_exclusive_writable(&handle).await?;
    let writable: web_sys::FileSystemWritableFileStream = writable
        .dyn_into()
        .map_err(|error| transport("write", error))?;
    for chunk in bytes.chunks(64 * 1024) {
        wasm_bindgen_futures::JsFuture::from(
            writable
                .write_with_u8_array(chunk)
                .map_err(|error| transport("write", error))?,
        )
        .await
        .map_err(|error| transport("write", error))?;
    }
    wasm_bindgen_futures::JsFuture::from(writable.close())
        .await
        .map_err(|error| transport("write", error))?;
    Ok(())
}

#[cfg(target_family = "wasm")]
async fn read_named_file(
    directory: &web_sys::FileSystemDirectoryHandle,
    name: &str,
) -> Result<Option<Vec<u8>>, SandboxError> {
    let options = web_sys::FileSystemGetFileOptions::new();
    options.set_create(false);
    let value = wasm_bindgen_futures::JsFuture::from(
        directory.get_file_handle_with_options(name, &options),
    )
    .await;
    let handle = match value {
        Ok(value) => value
            .dyn_into::<web_sys::FileSystemFileHandle>()
            .map_err(|error| transport("read file", error))?,
        Err(error) if is_not_found(&error) => return Ok(None),
        Err(error) => return Err(transport("read file", error)),
    };
    let file = handle
        .get_file()
        .await
        .map_err(|error| transport("read", error))?
        .dyn_into::<web_sys::File>()
        .map_err(|error| transport("read", error))?;
    let buffer = file
        .array_buffer()
        .await
        .map_err(|error| transport("read", error))?;
    Ok(Some(js_sys::Uint8Array::new(&buffer).to_vec()))
}

#[cfg(target_family = "wasm")]
async fn remove_named_file(
    directory: &web_sys::FileSystemDirectoryHandle,
    name: &str,
) -> Result<(), SandboxError> {
    match directory.remove_entry(name).await {
        Ok(_) => Ok(()),
        Err(error) if is_not_found(&error) => Ok(()),
        Err(error) => Err(transport("remove", error)),
    }
}

/// Remove the default workspace's persisted forms, including its legacy archive.
#[cfg(target_family = "wasm")]
pub async fn clear() -> Result<(), SandboxError> {
    clear_workspace(DEFAULT_WORKSPACE).await
}

/// Remove exactly one namespaced workspace under its exclusive lock.
#[cfg(target_family = "wasm")]
pub async fn clear_workspace(workspace: &str) -> Result<(), SandboxError> {
    let _guard = acquire_workspace_guard(workspace).await?;
    validate_workspace_id(workspace)?;
    if workspace == DEFAULT_WORKSPACE {
        if let Some(root) = v2_root(false).await? {
            remove_named_file(&root, MANIFEST_FILE).await?;
            remove_named_file(&root, MANIFEST_BACKUP_FILE).await?;
            remove_named_file(&root, STREAM_FILE).await?;
            remove_directory(&root, BLOB_DIRECTORY).await?;
        }
        let Some(root) = directory().await? else {
            return Ok(());
        };
        match root.remove_entry(SNAPSHOT_FILE).await {
            Ok(_) => Ok(()),
            Err(error) if is_not_found(&error) => Ok(()),
            Err(error) => Err(transport("clear", error)),
        }
    } else {
        if let Some(base) = v2_root(false).await?
            && let Some(workspaces) = child_directory(&base, WORKSPACES_DIRECTORY, false).await?
        {
            remove_directory(&workspaces, workspace).await?;
        }
        Ok(())
    }
}

#[cfg(target_family = "wasm")]
async fn remove_directory(
    parent: &web_sys::FileSystemDirectoryHandle,
    name: &str,
) -> Result<(), SandboxError> {
    let options = web_sys::FileSystemRemoveOptions::new();
    options.set_recursive(true);
    match wasm_bindgen_futures::JsFuture::from(parent.remove_entry_with_options(name, &options))
        .await
    {
        Ok(_) => Ok(()),
        Err(error) if is_not_found(&error) => Ok(()),
        Err(error) => Err(transport("remove directory", error)),
    }
}

#[cfg(target_family = "wasm")]
thread_local! {
    static ACTIVE_LOCKS: RefCell<BTreeSet<String>> = RefCell::new(BTreeSet::new());
}

#[cfg(target_family = "wasm")]
struct WebLockGuard {
    name: String,
    release: js_sys::Function,
    _callback:
        wasm_bindgen::closure::Closure<dyn FnMut(wasm_bindgen::JsValue) -> wasm_bindgen::JsValue>,
}

#[cfg(target_family = "wasm")]
impl Drop for WebLockGuard {
    fn drop(&mut self) {
        ACTIVE_LOCKS.with(|locks| {
            locks.borrow_mut().remove(&self.name);
        });
        self.release
            .call0(&wasm_bindgen::JsValue::UNDEFINED)
            .expect("bug: Web Lock release callback failed");
    }
}

#[cfg(target_family = "wasm")]
async fn acquire_workspace_guard(workspace: &str) -> Result<Option<WebLockGuard>, SandboxError> {
    validate_workspace_id(workspace)?;
    let name = format!("infinity-sandbox:{workspace}");
    if ACTIVE_LOCKS.with(|locks| locks.borrow().contains(&name)) {
        return Ok(None);
    }
    let global = js_sys::global();
    let navigator = js_sys::Reflect::get(&global, &wasm_bindgen::JsValue::from_str("navigator"))
        .map_err(|error| transport("resolve navigator", error))?;
    let locks = js_sys::Reflect::get(&navigator, &wasm_bindgen::JsValue::from_str("locks"))
        .map_err(|error| transport("resolve Web Locks", error))?;
    if locks.is_undefined() || locks.is_null() {
        return Err(SandboxError::Other(
            "opfs: Web Locks are unavailable in this context".to_owned(),
        ));
    }
    let request = js_sys::Reflect::get(&locks, &wasm_bindgen::JsValue::from_str("request"))
        .map_err(|error| transport("resolve Web Lock request", error))?;
    let request: js_sys::Function = request
        .dyn_into()
        .map_err(|error| transport("cast Web Lock request", error))?;

    let mut acquired_resolve = None;
    let acquired = js_sys::Promise::new(&mut |resolve, _reject| {
        acquired_resolve = Some(resolve);
    });
    let mut release_resolve = None;
    let release = js_sys::Promise::new(&mut |resolve, _reject| {
        release_resolve = Some(resolve);
    });
    let mut acquired_on_grant =
        Some(acquired_resolve.ok_or_else(|| {
            SandboxError::Other("opfs: acquisition resolver unavailable".to_owned())
        })?);
    let callback_release = release.clone();
    let callback = wasm_bindgen::closure::Closure::<
        dyn FnMut(wasm_bindgen::JsValue) -> wasm_bindgen::JsValue,
    >::new(move |_lock| {
        if let Some(resolve) = acquired_on_grant.take() {
            resolve
                .call0(&wasm_bindgen::JsValue::UNDEFINED)
                .expect("bug: Web Lock acquisition callback failed");
        }
        callback_release.clone().into()
    });
    let callback_js: js_sys::Function = callback.as_ref().clone().unchecked_into();
    let request_promise = request
        .call2(
            &locks,
            &wasm_bindgen::JsValue::from_str(&name),
            &callback_js,
        )
        .map_err(|error| transport("request Web Lock", error))?;

    let race = js_sys::Array::new();
    race.push(&acquired.into());
    race.push(&request_promise);
    wasm_bindgen_futures::JsFuture::from(js_sys::Promise::race(&race))
        .await
        .map_err(|error| transport("wait for Web Lock", error))?;
    ACTIVE_LOCKS.with(|locks| {
        locks.borrow_mut().insert(name.clone());
    });
    Ok(Some(WebLockGuard {
        name,
        release: release_resolve
            .ok_or_else(|| SandboxError::Other("opfs: release resolver unavailable".to_owned()))?,
        _callback: callback,
    }))
}

/// Hold the origin-wide exclusive lock for a workspace around a host operation.
#[cfg(target_family = "wasm")]
pub async fn with_workspace_lock<T, F>(workspace: &str, operation: F) -> Result<T, SandboxError>
where
    F: Future<Output = Result<T, SandboxError>>,
{
    let _guard = acquire_workspace_guard(workspace).await?;
    operation.await
}

#[cfg(target_family = "wasm")]
fn storage_manager() -> Result<web_sys::StorageManager, SandboxError> {
    let global = js_sys::global();
    let navigator = js_sys::Reflect::get(&global, &wasm_bindgen::JsValue::from_str("navigator"))
        .map_err(|error| transport("resolve navigator", error))?;
    let storage = js_sys::Reflect::get(&navigator, &wasm_bindgen::JsValue::from_str("storage"))
        .map_err(|error| transport("resolve storage manager", error))?;
    if !storage.is_object() {
        return Err(SandboxError::Other(
            "opfs: StorageManager is unavailable in this context".to_owned(),
        ));
    }
    storage
        .dyn_into::<web_sys::StorageManager>()
        .map_err(|error| transport("cast storage manager", error))
}

#[cfg(target_family = "wasm")]
async fn optional_persisted(
    storage: &web_sys::StorageManager,
) -> Result<Option<bool>, SandboxError> {
    let persisted = js_sys::Reflect::get(storage, &wasm_bindgen::JsValue::from_str("persisted"))
        .map_err(|error| transport("resolve storage persistence state", error))?;
    let Ok(persisted) = persisted.dyn_into::<js_sys::Function>() else {
        return Ok(None);
    };
    let result = wasm_bindgen_futures::JsFuture::from(
        persisted
            .call0(storage)
            .map_err(|error| transport("read persistent storage state", error))?
            .unchecked_into::<js_sys::Promise>(),
    )
    .await
    .map_err(|error| transport("read persistent storage state", error))?;
    Ok(result.as_bool())
}

#[cfg(target_family = "wasm")]
async fn directory() -> Result<Option<web_sys::FileSystemDirectoryHandle>, SandboxError> {
    let storage = storage_manager()?;
    let get_directory =
        js_sys::Reflect::get(&storage, &wasm_bindgen::JsValue::from_str("getDirectory"))
            .map_err(|error| transport("resolve getDirectory", error))?;
    if !get_directory.is_function() {
        return Err(SandboxError::Other(
            "opfs: StorageManager.getDirectory is unavailable in this context".to_owned(),
        ));
    }
    let value = wasm_bindgen_futures::JsFuture::from(storage.get_directory())
        .await
        .map_err(|error| transport("open", error))?;
    value
        .dyn_into::<web_sys::FileSystemDirectoryHandle>()
        .map(Some)
        .map_err(|error| transport("open directory handle", error))
}

#[cfg(target_family = "wasm")]
async fn open_file(create: bool) -> Result<Option<web_sys::FileSystemFileHandle>, SandboxError> {
    let Some(root) = directory().await? else {
        return Ok(None);
    };
    let options = web_sys::FileSystemGetFileOptions::new();
    options.set_create(create);
    let promise = root.get_file_handle_with_options(SNAPSHOT_FILE, &options);
    match wasm_bindgen_futures::JsFuture::from(promise).await {
        Ok(value) => value
            .dyn_into::<web_sys::FileSystemFileHandle>()
            .map(Some)
            .map_err(|error| transport("open file handle", error)),
        // `NotFoundError` is the ordinary "nothing written yet" case, not a
        // failure — a first run must not look like a broken one.
        Err(error) if !create && is_not_found(&error) => Ok(None),
        Err(error) => Err(transport("open", error)),
    }
}

#[cfg(target_family = "wasm")]
fn is_not_found(error: &wasm_bindgen::JsValue) -> bool {
    error
        .dyn_ref::<web_sys::DomException>()
        .is_some_and(|exception| exception.name() == "NotFoundError")
}

#[cfg(target_family = "wasm")]
fn transport(step: &str, error: wasm_bindgen::JsValue) -> SandboxError {
    let exception = error.dyn_ref::<web_sys::DomException>();
    let message = exception
        .map(|exception| format!("{}: {}", exception.name(), exception.message()))
        .or_else(|| error.as_string())
        .unwrap_or_else(|| format!("{error:?}"));
    let message = format!("opfs: {step} failed: {message}");
    if exception.is_some_and(|exception| {
        matches!(
            exception.name().as_str(),
            "QuotaExceededError" | "NS_ERROR_DOM_QUOTA_REACHED"
        )
    }) {
        SandboxError::StorageQuota(message)
    } else {
        SandboxError::Other(message)
    }
}

/// Native targets persist through the filesystem itself, so OPFS is absent by
/// design. Stated rather than a silent success: a desktop host that called this
/// has a wiring mistake, and returning `Ok(())` would hide it.
#[cfg(not(target_family = "wasm"))]
#[expect(
    clippy::unused_async,
    reason = "mirrors the wasm signature so a caller has one shape on every target"
)]
pub async fn read() -> Result<Option<Snapshot>, SandboxError> {
    Err(SandboxError::Other(
        "opfs: not available on this target; native hosts use the filesystem".to_owned(),
    ))
}

#[cfg(not(target_family = "wasm"))]
#[expect(
    clippy::unused_async,
    reason = "mirrors the wasm signature so a caller has one shape on every target"
)]
pub async fn storage_health() -> Result<StorageHealth, SandboxError> {
    Err(SandboxError::Other(
        "opfs: storage health is not available on this target; native hosts use the filesystem"
            .to_owned(),
    ))
}

#[cfg(not(target_family = "wasm"))]
#[expect(
    clippy::unused_async,
    reason = "mirrors the wasm signature so a caller has one shape on every target"
)]
pub async fn request_persistence() -> Result<bool, SandboxError> {
    Err(SandboxError::Other(
        "opfs: persistent storage requests are not available on this target; native hosts use the filesystem"
            .to_owned(),
    ))
}

#[cfg(not(target_family = "wasm"))]
#[expect(
    clippy::unused_async,
    reason = "mirrors the wasm signature so a caller has one shape on every target"
)]
pub async fn read_with_limits(_limits: SnapshotLimits) -> Result<Option<Snapshot>, SandboxError> {
    Err(SandboxError::Other(
        "opfs: not available on this target; native hosts use the filesystem".to_owned(),
    ))
}

/// See [`read`] — the same rule for writing.
#[cfg(not(target_family = "wasm"))]
#[expect(
    clippy::unused_async,
    reason = "mirrors the wasm signature so a caller has one shape on every target"
)]
pub async fn write(_snapshot: &Snapshot) -> Result<(), SandboxError> {
    Err(SandboxError::Other(
        "opfs: not available on this target; native hosts use the filesystem".to_owned(),
    ))
}

#[cfg(not(target_family = "wasm"))]
#[expect(
    clippy::unused_async,
    reason = "mirrors the wasm signature so a caller has one shape on every target"
)]
pub async fn write_fs(_fs: &dyn SandboxFs, _limits: SnapshotLimits) -> Result<(), SandboxError> {
    Err(SandboxError::Other(
        "opfs: not available on this target; native hosts use the filesystem".to_owned(),
    ))
}

#[cfg(not(target_family = "wasm"))]
#[expect(
    clippy::unused_async,
    reason = "mirrors the wasm signature so a caller has one shape on every target"
)]
pub async fn write_stream(_stream: &mut SnapshotStream<'_>) -> Result<(), SandboxError> {
    Err(SandboxError::Other(
        "opfs: not available on this target; native hosts use the filesystem".to_owned(),
    ))
}

/// See [`read`] — the same rule for clearing.
#[cfg(not(target_family = "wasm"))]
#[expect(
    clippy::unused_async,
    reason = "mirrors the wasm signature so a caller has one shape on every target"
)]
pub async fn clear() -> Result<(), SandboxError> {
    Err(SandboxError::Other(
        "opfs: not available on this target; native hosts use the filesystem".to_owned(),
    ))
}

#[cfg(test)]
mod tests {
    /// A native build must refuse rather than pretend to have written something.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn native_targets_refuse_rather_than_silently_succeeding() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime");
        let outcome = runtime.block_on(super::read());
        assert!(outcome.is_err(), "a native host must not claim OPFS works");
    }

    #[test]
    fn the_snapshot_filename_is_fixed() {
        assert_eq!(super::SNAPSHOT_FILE, "sandbox-v1.snap");
    }
}
