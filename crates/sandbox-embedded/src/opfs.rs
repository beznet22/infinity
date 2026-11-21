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

use sandbox_core::error::SandboxError;

use crate::snapshot::Snapshot;

#[cfg(target_family = "wasm")]
use wasm_bindgen::JsCast;

/// Where a snapshot lives inside the origin's OPFS.
pub const SNAPSHOT_FILE: &str = "sandbox-v1.snap";

/// Read the snapshot, or `None` when this origin has never written one.
#[cfg(target_family = "wasm")]
pub async fn read() -> Result<Option<Snapshot>, SandboxError> {
    let Some(file) = open_file(false).await? else {
        return Ok(None);
    };
    let handle = file
        .get_file()
        .await
        .map_err(|error| transport("read", error))?
        .dyn_into::<web_sys::File>()
        .map_err(|error| transport("read", error))?;
    let buffer = handle
        .array_buffer()
        .await
        .map_err(|error| transport("read", error))?;
    let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
    Snapshot::decode(&bytes).map(Some)
}

/// Write the snapshot, replacing whatever was there.
#[cfg(target_family = "wasm")]
pub async fn write(snapshot: &Snapshot) -> Result<(), SandboxError> {
    let file = open_file(true).await?.ok_or_else(|| {
        SandboxError::Other("opfs: could not create the snapshot file".to_owned())
    })?;
    let writable = file
        .create_writable()
        .await
        .map_err(|error| transport("write", error))?;
    let bytes = snapshot.encode();
    let stream: web_sys::FileSystemWritableFileStream = writable
        .dyn_into()
        .map_err(|error| transport("write", error))?;
    let write = stream
        .write_with_u8_array(&bytes)
        .map_err(|error| transport("write", error))?;
    wasm_bindgen_futures::JsFuture::from(write)
        .await
        .map_err(|error| transport("write", error))?;
    // `close` truncates to what was written, so a smaller snapshot cannot leave
    // the tail of a larger one behind.
    wasm_bindgen_futures::JsFuture::from(stream.close())
        .await
        .map_err(|error| transport("write", error))?;
    Ok(())
}

/// Remove the snapshot, if present.
#[cfg(target_family = "wasm")]
pub async fn clear() -> Result<(), SandboxError> {
    let Some(root) = directory().await? else {
        return Ok(());
    };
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
