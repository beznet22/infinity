//! A cross-platform embedded sandbox.
//!
//! A jailed virtual filesystem, a pure-Rust shell dispatcher, and (on native
//! targets) an optional JavaScript runtime. It fills the same `sandbox-core`
//! traits as `sandbox-local`, so a host that consumes one can consume the
//! other — but where `sandbox-local` needs `fork`/`exec` and a git or jj
//! worktree, this needs neither.
//!
//! # What runs where
//!
//! | Capability | Browser | Desktop / Android / headless |
//! |---|---|---|
//! | Jailed filesystem | `MemoryFs`, hydrated from OPFS | `cap-std`, descriptor-isolated |
//! | Shell (`bash`) | yes | yes |
//! | `execute_code` | **no** — `js` off by default here | yes, feature `js` |
//! | Process spawning | never | never |
//!
//! Process spawning is absent by construction: `sandbox-core` gates
//! `spawn_command` behind `feature = "native"`, and this crate consumes
//! `sandbox-core` with `default-features = false`.
//!
//! # Why the JavaScript runtime is optional
//!
//! Measured, not estimated: `boa_engine` adds 1,817,416 bytes gzip to a wasm
//! build; the shell stack adds 19,928. Against a 279,015-byte budget that is a
//! 6.8× overshoot, so browser builds omit it. The numbers and method are in
//! `docs/workspace/sandbox-dependency-verification.md` in the EdApex tree.

pub mod backend;
mod blocking;
pub mod commands;
pub mod dispatch;
pub mod executor;
pub mod fs;
pub mod limits;
pub mod metadata;
pub mod opfs;
pub mod segments;
pub mod snapshot;

#[cfg(feature = "js")]
pub mod js;

#[cfg(feature = "vcs")]
pub mod vcs;

pub use backend::EmbeddedBackend;
pub use dispatch::{CommandOutput, Shell};
pub use executor::EmbeddedExecutor;
pub use fs::{DirEntry, SANDBOX_ROOT, SandboxFs, SandboxPath, resolve};
pub use metadata::EmbeddedMetadataStore;
pub use snapshot::{Snapshot, SnapshotFile};

/// The name a host publishes for this backend.
///
/// Returned as data rather than prose so a capability check can compare it:
/// `infinity-wasm`'s `sandbox_backend()` used to return a sentence, which
/// nothing could assert on.
pub const BACKEND_ID: &str = "embedded";

/// Whether this build can run model-written code.
///
/// A host must publish its `execute_code` capability from this, not from a
/// platform name — a desktop build with `--no-default-features` has the shell
/// and not the code runner, exactly as the browser does.
pub const fn has_code_runtime() -> bool {
    cfg!(feature = "js")
}

/// What safety contract the optional code runtime provides.
///
/// `boa_engine` supports loop, recursion, stack, source, I/O and output
/// budgets, but not a per-context heap quota or forced cancellation. Hosts
/// must not describe `execute_code` as safe for hostile code; a hard boundary
/// requires a separately supervised runtime.
pub const CODE_RUNTIME_ISOLATION: &str = "cooperative-trusted-code";

#[cfg(test)]
mod tests {
    #[test]
    fn the_backend_id_is_a_stable_identifier() {
        assert_eq!(super::BACKEND_ID, "embedded");
        assert!(
            !super::BACKEND_ID.contains(' '),
            "a capability value must be comparable, not a sentence"
        );
    }

    #[test]
    fn the_code_runtime_capability_follows_the_feature() {
        // The assertion is the relationship, not the value: this test must
        // pass in both a `js` and a `--no-default-features` build.
        assert_eq!(super::has_code_runtime(), cfg!(feature = "js"));
    }

    #[test]
    fn the_isolation_contract_never_claims_a_heap_sandbox() {
        assert_eq!(super::CODE_RUNTIME_ISOLATION, "cooperative-trusted-code");
    }
}
