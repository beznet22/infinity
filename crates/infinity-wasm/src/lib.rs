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
//! | Sandbox | not provided here: the host/consumer supplies it (e.g. `edapex-sandbox`) |
//!
//! A browser cannot spawn a process, so this crate hosts no executor. The
//! in-process sandbox that briefly lived in the fork as `crates/sandbox-embedded`
//! now lives in the consumer repo, vendored as `edapex-sandbox`.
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

pub use timer::{SliceTimer, browser_timer};
