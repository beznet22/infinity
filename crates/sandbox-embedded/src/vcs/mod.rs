//! A git object store, written into the sandbox filesystem.
//!
//! See [`objects`] for the layout. The `vcs` feature gates the whole module so
//! a build that does not need it pays nothing — the gix stack is 51,728 bytes
//! gzip on wasm, which is real money against a small budget.

pub mod commands;
pub mod commit;
pub mod objects;

pub use commands::{JjState, JjStore, git, jj};
pub use commit::{Signature, write_commit, write_tree_for};
pub use objects::{GIT_DIR, ObjectStore, TreeEntry};
