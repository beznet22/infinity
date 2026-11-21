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
use std::collections::{BTreeMap, BTreeSet};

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
const BLOB_DIRECTORY: &str = "blobs";
#[cfg(target_family = "wasm")]
const MANIFEST_FILE: &str = "manifest-v1.json";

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

/// Read the snapshot, or `None` when this origin has never written one.
#[cfg(target_family = "wasm")]
pub async fn read() -> Result<Option<Snapshot>, SandboxError> {
    read_with_limits(SnapshotLimits::default()).await
}

/// Read and decode in bounded slices.
#[cfg(target_family = "wasm")]
pub async fn read_with_limits(limits: SnapshotLimits) -> Result<Option<Snapshot>, SandboxError> {
    if let Some(snapshot) = read_incremental_with_limits(limits).await? {
        return Ok(Some(snapshot));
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
    let mut stream = SnapshotStream::from_snapshot(snapshot, SnapshotLimits::default())?;
    write_stream(&mut stream).await
}

/// Capture and write a live filesystem without materialising an archive image.
#[cfg(target_family = "wasm")]
pub async fn write_fs(fs: &dyn SandboxFs, limits: SnapshotLimits) -> Result<(), SandboxError> {
    let mut stream = SnapshotStream::capture(fs, limits)?;
    write_stream(&mut stream).await
}

/// Consume a bounded snapshot stream into one OPFS file.
#[cfg(target_family = "wasm")]
pub async fn write_stream(stream: &mut SnapshotStream<'_>) -> Result<(), SandboxError> {
    let file = open_file(true).await?.ok_or_else(|| {
        SandboxError::Other("opfs: could not create the snapshot file".to_owned())
    })?;
    let writable = file
        .create_writable()
        .await
        .map_err(|error| transport("write", error))?;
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
    // `close` truncates to what was written, so a smaller snapshot cannot leave
    // the tail of a larger one behind.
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
    validate_limits(limits)?;
    let metadata = fs.metadata()?;
    let dirty = fs.dirty_state()?;
    let dirty: BTreeSet<String> = dirty.files.into_iter().collect();
    let previous = load_manifest().await?.unwrap_or_default();
    let old_blobs: BTreeSet<String> = previous
        .files
        .iter()
        .map(|entry| entry.blob.clone())
        .collect();
    let mut old_files: BTreeMap<String, ManifestFile> = previous
        .files
        .into_iter()
        .map(|entry| (entry.path.clone(), entry))
        .collect();

    let root = v2_root(true)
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
        let entry = persist_file(fs, &blobs, file, limits).await?;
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
    write_named_file(&root, MANIFEST_FILE, &encoded).await?;

    let referenced: BTreeSet<&str> = manifest
        .files
        .iter()
        .map(|entry| entry.blob.as_str())
        .collect();
    for stale in old_blobs {
        if !referenced.contains(stale.as_str()) {
            remove_named_file(&blobs, &stale).await?;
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
    file: MemoryFileMeta,
    limits: SnapshotLimits,
) -> Result<ManifestFile, SandboxError> {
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
    write_named_file(blobs, &blob, &bytes).await?;
    if file.size > limits.max_file_bytes {
        return Err(SandboxError::Other(format!(
            "snapshot: {} exceeds file size limit {}",
            file.path, limits.max_file_bytes
        )));
    }
    Ok(ManifestFile {
        path: file.path,
        size: file.size,
        checksum,
        blob,
    })
}

#[cfg(target_family = "wasm")]
async fn read_incremental_with_limits(
    limits: SnapshotLimits,
) -> Result<Option<Snapshot>, SandboxError> {
    let Some(manifest) = load_manifest_with_limits(limits).await? else {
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
    let root = v2_root(false)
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
async fn load_manifest() -> Result<Option<Manifest>, SandboxError> {
    load_manifest_with_limits(SnapshotLimits::default()).await
}

#[cfg(target_family = "wasm")]
async fn load_manifest_with_limits(
    limits: SnapshotLimits,
) -> Result<Option<Manifest>, SandboxError> {
    let Some(root) = v2_root(false).await? else {
        return Ok(None);
    };
    let Some(bytes) = read_named_file(&root, MANIFEST_FILE).await? else {
        return Ok(None);
    };
    let manifest_bound = limits
        .max_entries
        .checked_mul(limits.max_path_bytes.saturating_add(128))
        .ok_or_else(|| SandboxError::Other("snapshot: manifest bound overflow".to_owned()))?;
    if bytes.len() > manifest_bound {
        return Err(SandboxError::Other(
            "snapshot: manifest exceeds its configured bound".to_owned(),
        ));
    }
    let manifest: Manifest = serde_json::from_slice(&bytes)
        .map_err(|error| SandboxError::Other(format!("snapshot: corrupt manifest: {error}")))?;
    Ok(Some(manifest))
}

#[cfg(target_family = "wasm")]
async fn v2_root(create: bool) -> Result<Option<web_sys::FileSystemDirectoryHandle>, SandboxError> {
    let Some(root) = directory().await? else {
        return Ok(None);
    };
    child_directory(&root, V2_DIRECTORY, create).await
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
    let writable = handle
        .create_writable()
        .await
        .map_err(|error| transport("write", error))?;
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

/// Remove all persisted forms, including the legacy single archive.
#[cfg(target_family = "wasm")]
pub async fn clear() -> Result<(), SandboxError> {
    let Some(root) = directory().await? else {
        return Ok(());
    };
    let options = web_sys::FileSystemRemoveOptions::new();
    options.set_recursive(true);
    match wasm_bindgen_futures::JsFuture::from(
        root.remove_entry_with_options(V2_DIRECTORY, &options),
    )
    .await
    {
        Ok(_) => {}
        Err(error) if is_not_found(&error) => {}
        Err(error) => return Err(transport("clear v2", error)),
    }
    match root.remove_entry(SNAPSHOT_FILE).await {
        Ok(_) => Ok(()),
        Err(error) if is_not_found(&error) => Ok(()),
        Err(error) => Err(transport("clear", error)),
    }
}

#[cfg(target_family = "wasm")]
async fn directory() -> Result<Option<web_sys::FileSystemDirectoryHandle>, SandboxError> {
    let storage = match js_sys::global().dyn_into::<web_sys::Window>() {
        Ok(window) => window.navigator().storage(),
        Err(global) => global
            .dyn_into::<web_sys::WorkerGlobalScope>()
            .map_err(|error| transport("resolve worker scope", error.into()))?
            .navigator()
            .storage(),
    };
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
    let message = error
        .dyn_ref::<web_sys::DomException>()
        .map(|exception| format!("{}: {}", exception.name(), exception.message()))
        .or_else(|| error.as_string())
        .unwrap_or_else(|| format!("{error:?}"));
    SandboxError::Other(format!("opfs: {step} failed: {message}"))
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
