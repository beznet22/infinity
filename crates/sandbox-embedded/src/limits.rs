//! Explicit cooperative resource bounds for trusted shell and script code.
//!
//! These limits stop runaway work and accidental quadratic growth. They are not
//! a heap sandbox: a hostile script that can allocate inside a bounded
//! operation may still exhaust the host. Untrusted code needs a separately
//! supervised runtime.

/// Largest text input a built-in command will materialise.
pub const MAX_TEXT_INPUT_BYTES: usize = 8 * 1024 * 1024;

/// Largest combined stdout/stderr one command stage may produce.
pub const MAX_COMMAND_OUTPUT_BYTES: usize = 4 * 1024 * 1024;

/// Largest number of directory entries one recursive walk may inspect.
pub const MAX_WALK_ENTRIES: usize = 10_000;

/// Deepest directory recursion a bounded walk may enter.
pub const MAX_WALK_DEPTH: usize = 128;
