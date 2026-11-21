//! Browser runtime for Infinity (`wasm32-unknown-unknown`).
//!
//! Phase 3 assembly point. The browser has no processes, no filesystem and no
//! OS trust store, so this crate pairs the shared core with the capabilities a
//! browser actually provides:
//!
//! | Capability | Browser implementation |
//! |---|---|
//! | HTTP | `reqwest` on the JS stack (`web_async`/`wasmtimer` timers) |
//! | Storage | IndexedDB (`idb`) — step 3.3 |
//! | Sleeps | `wasmtimer` over `performance.now()` — step 3.2 |
//! | Sandbox | `crates/sandbox-embedded`, in-process — `exec` does not exist here |
//!
//! Steps 3.1–3.5 are tracked in `docs/docs/WASM/PROGRESS.md`.

/// Whether this build targets a browser.
pub const IS_BROWSER_BUILD: bool = cfg!(target_family = "wasm");

pub mod timer;

#[cfg(target_family = "wasm")]
pub mod conversation_store;
#[cfg(target_family = "wasm")]
pub mod state_store;

#[cfg(target_family = "wasm")]
pub use conversation_store::IndexedDbConversationStore;
#[cfg(target_family = "wasm")]
pub use state_store::IndexedDbStateStore;

#[cfg(target_family = "wasm")]
pub mod browser;
#[cfg(target_family = "wasm")]
pub mod sandbox;
#[cfg(target_family = "wasm")]
pub use sandbox::BrowserSandbox;

pub use timer::{SliceTimer, browser_timer};

/// The sandbox backend this build can host.
///
/// Returns an **identifier**, not a sentence, so a caller can compare it rather
/// than parse it. The value matches `sandbox_embedded::BACKEND_ID`: a browser
/// cannot spawn a process, so it hosts the embedded in-process sandbox instead.
///
/// This replaces a string that read `"none (… Wasm interpreter planned)"`, which
/// no caller could assert on and which was out of date the moment
/// `crates/sandbox-embedded` existed.
pub fn sandbox_backend() -> &'static str {
    sandbox_embedded::BACKEND_ID
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sandbox_backend_is_an_identifier_not_a_sentence() {
        // A capability value must be comparable. A string with spaces is a
        // description, and the previous one could not be asserted on at all.
        assert_eq!(sandbox_backend(), "embedded");
        assert!(!sandbox_backend().contains(' '));
    }
}
