# Filesystem, persistence, and rendering review

Scope: `src/lib.rs`, `src/fs/mod.rs`, `src/fs/wasm.rs`, `src/opfs.rs`, `src/snapshot.rs`, and
`src/segments.rs`, their inline tests, and relevant backend/executor/OPFS call sites. All were read.
Results below are source findings; dynamic evidence is linked from
`sandbox-embedded-verification.md`.

## Critical

### `src/fs/wasm.rs:26` — `MemoryFs::new()` aborts on `wasm32-unknown-unknown`

- **Wrong/impact:** `MemoryFS::new()` immediately creates `vfs::MemoryFS`. Its implementation calls
  `SystemTime::now()` (registry `vfs-0.12.2/src/impls/memory.rs:323`) for the root entry, which
  panics on this target. The real Chrome dedicated-worker run reached `wasm_entry` and aborted in
  `MemoryFs::new()` before one API scenario could execute. The nominal browser backend is unusable;
  check-only WASM compilation did not detect this. Writes and directory opens call the same time API
  elsewhere in `vfs`, so moving only the constructor call is insufficient.
- **Root cause:** a native-time-dependent third-party in-memory filesystem was selected for browser
  use without exercising the constructor in a browser.
- **Recommended fix:** make `vfs` use its supported `SystemTime` abstraction on browser WASM. The
  minimal proven patch is [`web_time::SystemTime`](https://docs.rs/web-time/latest/web_time/), a
  drop-in `SystemTime` implementation based on `Date.now()` for browser targets, behind target cfg in
  `vfs` (upstream or an explicit maintained patch), then run every operation in a real worker. A
  smaller in-repo `BTreeMap` filesystem is an alternative after benchmarking because timestamps are
  unused by `DirEntry`, but it carries more custom-FS maintenance cost. Do not replace this with
  merely increasing test coverage while retaining `std::time::SystemTime`.
- **Evidence/proven rationale:** [Rust issue #48564](https://github.com/rust-lang/rust/issues/48564)
  reproduces this exact abort, the [official target documentation](https://doc.rust-lang.org/rustc/platform-support/wasm32-unknown-unknown.html)
  documents host-free std limitations, and `web-time` specifically documents its drop-in fix and
  worker synchronization. This is established browser-runtime practice, not an invented workaround.

### `src/opfs.rs:89` — OPFS uses `window()` in the intended dedicated-worker host

- **Wrong/impact:** `directory()` starts with `web_sys::window()`. In a dedicated worker this is
  `None`, so `read` behaves as absent and `write` reaches the hard-coded “could not create” error.
  The direct OPFS transport test executed in a real worker and failed exactly there. This
  independently blocks persistence even after the `MemoryFs` abort is fixed.
- **Root cause:** the API was designed around a Window global although the crate's own persistence
  contract and OPFS performance model place it in a worker.
- **Recommended fix:** obtain `WorkerGlobalScope` from `js_sys::global()`, call its `navigator()` and
  `storage()` through `WorkerGlobalScope`/`WorkerNavigator` web-sys features; optionally support both
  Window and Worker via an explicit `StorageManager` resolver. Preserve dynamic errors rather than
  mapping a bad cast to `None`. Add dedicated-worker read/write/clear/reload tests before accepting
  the backend.
- **Evidence/proven rationale:** [MDN OPFS](https://developer.mozilla.org/en-US/docs/Web/API/File_System_API/Origin_private_file_system)
  documents worker support; web-sys [`WorkerGlobalScope`](https://docs.rs/web-sys/latest/web_sys/struct.WorkerGlobalScope.html)
  and [`WorkerNavigator`](https://docs.rs/web-sys/latest/web_sys/struct.WorkerNavigator.html)
  expose this exact standard route.

## High

### `src/opfs.rs:120` — all read-open failures become “no snapshot”; `clear` discards every error

- **Wrong/impact:** `Err(_) if !create => Ok(None)` treats permission errors, I/O failures, type
  mismatches and quota/security failures as a first run. A broken or inaccessible snapshot can lead
  to a fresh workspace that later overwrites good state. At `opfs.rs:82`, `clear` ignores every
  removal error and claims success, so stale snapshots can survive eviction narratives. At lines
  103/117, failed dynamic casts also silently become `None`.
- **Root cause:** error handling was written around the common first-run case without inspecting the
  `DOMException` class.
- **Recommended fix:** map only a verified `NotFoundError` to `Ok(None)`/idempotent clear success;
  propagate permission, quota, type, modification and other transport errors with operation/path
  context. Require dynamic casts to return typed transport errors.
- **Evidence/proven rationale:** MDN defines distinct errors for
  [`removeEntry`](https://developer.mozilla.org/en-US/docs/Web/API/FileSystemDirectoryHandle/removeEntry)
  and handle lookup, rather than treating all failure as absence. Selective exception mapping is the
  standard filesystem/web-storage pattern.

### `src/fs/wasm.rs:54`, `src/snapshot.rs:91` — restore can destroy the current workspace and leave a partial one

- **Wrong/impact:** `MemoryFs::restore` replaces `self.root` with an empty memory filesystem before
  checking or ingesting any entries. Any join/create/write error after that returns early with the
  previous workspace already lost and some new files installed. `Snapshot::decode` accepts paths that
  trigger exactly such errors, and non-FS failures are not transactional either. This undermines the
  “never partially restored” guarantee implied by the persistence design.
- **Root cause:** decode-time byte availability was confused with atomic tree restoration; no local
  staging/commit boundary exists.
- **Recommended fix:** validate the complete snapshot first, build the entire replacement tree in a
  local value, and swap `self.root` only after every entry has succeeded. On any error the old root
  must remain untouched. Add failure-injection tests at each entry and after a valid existing tree.
- **Evidence/proven rationale:** [SQLite atomic-commit material](https://sqlite.org/atomiccommit.html)
  is the canonical staged/commit recovery model: do not expose a partially applied replacement.
  An in-memory pointer swap after a complete build is the same proven approach without disk I/O.

### `src/fs/mod.rs:259`, `:267`, `:326` — native whole-file writes expose partial files and give no durability contract

- **Wrong/impact:** `Dir::create` truncates an existing destination in `write`/`copy`; `create_new`
  creates the final pathname before writing. A short write, quota error, process crash, or close-time
  failure can leave a truncated final file or a newly created partial file. A later `create_new`
  then reports `AlreadyExists`, blocking clean retry. `rename` is not a write transactional boundary.
  No `sync_all`/parent-directory sync or explicit non-durable semantics exist.
- **Root cause:** final names are opened directly and success is returned after `write_all`, with no
  staging, failure cleanup, or durable-commit API.
- **Recommended fix:** use `cap_tempfile::TempFile` and its `replace` for atomic native whole-file
  replacement, with appropriate permissions and failure cleanup; for create-exclusive semantics,
  use a proven create-new primitive and remove an incomplete new file on write failure or stage/link
  without replacing. Keep normal edits non-durable if desired, but add an explicit commit/sync API
  that syncs file data/metadata and the parent directory when durability is requested.
- **Evidence/proven rationale:** [`cap_tempfile::TempFile`](https://docs.rs/cap-tempfile/latest/cap_tempfile/struct.TempFile.html)
  supplies capability-scoped staged replacement. [Rust `File`](https://doc.rust-lang.org/std/fs/struct.File.html)
  documents ignored drop errors and `sync_all`; [SQLite](https://sqlite.org/atomiccommit.html)
  validates the file-plus-directory ordering required for real durability.

### `src/snapshot.rs:47`, `:69`, `src/opfs.rs:58` — snapshot persistence is unbounded, full-tree, full-copy I/O

- **Wrong/impact:** capture recursively reads every file into a `Vec`, `encode` allocates another
  complete image, and OPFS converts to a JS byte array. Large workspaces require multiple times their
  size in transient memory, block one turn slice, and can OOM a browser/Android host. There is no
  file-count, depth, per-file, aggregate, output, recursion, or time budget. The fixed per-turn
  whole-workspace capture is O(total workspace) even after one small edit.
- **Root cause:** a convenient archive transport became the only persistence layer without streaming
  metadata, dirty tracking, or resource budgets.
- **Recommended fix:** add a streaming/chunked snapshot writer/reader with a versioned manifest and
  checksums, explicit file/byte/count/depth limits, incremental dirty-state persistence, and
  backpressure before allocating. Check `navigator.storage.estimate()` only as a conservative hint;
  still handle write quota rejection. Return typed budget errors rather than aborting the worker.
- **Evidence/proven rationale:** streaming I/O avoids whole-file residency, while
  [MDN `StorageManager.estimate()`](https://developer.mozilla.org/en-US/docs/Web/API/StorageManager/estimate)
  and [storage quota/eviction guidance](https://developer.mozilla.org/en-US/docs/Web/API/Storage_API/Storage_quotas_and_eviction_criteria)
  document the required quota/error model. Strong resource limits are standard in mature sandbox
  runtimes.

## Medium

### `src/snapshot.rs:100`, `:69`, `src/fs/wasm.rs:55` — decoded snapshots are not validated as a trusted archive

- **Wrong/impact:** decode accepts arbitrary UTF-8 paths, absolute paths, `..`, duplicate paths, and
  trailing bytes despite `SnapshotFile`'s stated invariant. Restore strips all leading `/`, changing
  absolute paths into different relative paths, while `vfs` normalizes `..` rather than rejecting it.
  Duplicate names can silently decide final content; trailing garbage is accepted as if the archive
  ended cleanly. No checksum detects flipped bytes.
- **Root cause:** parser length checks are present, but semantic validation and end-of-input checks
  were omitted.
- **Recommended fix:** require canonical relative paths through the shared `SandboxPath` rules and
  reject any textual mismatch, absolute/empty/traversal/duplicate paths, trailing bytes, and bad
  UTF-8. Add count/size budgets and an archive checksum before restore. Keep strict decoding and
  staged restoration as independent checks.
- **Evidence/proven rationale:** [OWASP input-validation guidance](https://cheatsheetseries.owasp.org/cheatsheets/Input_Validation_Cheat_Sheet.html)
  says parse, validate decoded values, and apply the same representation throughout. The crate's own
  `SandboxPath` type is the appropriate single canonical validator.

### `src/fs/wasm.rs:127-135` — `MemoryFs::list` turns entry failures into false metadata

- **Wrong/impact:** `child.is_dir().unwrap_or(false)` turns failure into “file” and metadata failure
  into size zero. Listings can be structurally wrong while reporting success, mirroring the native
  directory-size mismatch in the other backend.
- **Root cause:** per-entry errors are discarded after the outer `read_dir` result was handled.
- **Recommended fix:** propagate `is_dir` and metadata errors with the entry name and operation.
  Add a backend failure-injection test, not just success fixtures.

### `src/opfs.rs:24`, `:55` — fixed snapshot name and default siloed writers are unsafe for multiple owners

- **Wrong/impact:** every workspace in one origin uses `sandbox-v1.snap`; distinct sandboxes can
  overwrite each other. `createWritable()` defaults to `siloed`, allowing multiple writers whose
  last close wins. Comments rely on a Web Lock in “the host”, but that locking/name discipline is not
  part of this API and `infinity-wasm` does not wire it here.
- **Root cause:** single-owner assumptions live only in comments, not enforced parameters/namespaces.
- **Recommended fix:** encode a stable workspace ID into the path and use an application Web Lock
  around read-modify-write/restore, optionally `mode = "exclusive"` as defense in depth. Keep one
  owner per snapshot and test two independent workspaces/writers.
- **Evidence/proven rationale:** [MDN `createWritable`](https://developer.mozilla.org/en-US/docs/Web/API/FileSystemFileHandle/createWritable)
  documents the siloed last-writer behavior and exclusive option. Web Locks are an established API
  for cross-context ownership; they must be enforced, not assumed.

### `src/segments.rs:89` — the binary-data fallback is unreachable for every non-empty input

- **Wrong/impact:** `from_utf8_lossy` yields a non-empty string for any non-empty bytes, so
  `!text.is_empty()` always wins and arbitrary binary files render replacement-character soup. The
  intended `<N bytes of binary data>` branch never runs despite the comment claiming otherwise.
- **Root cause:** lossy UTF-8 decoding was used as binary detection.
- **Recommended fix:** use `std::str::from_utf8` first, then apply an explicit policy: valid UTF-8 as
  text and invalid UTF-8 as binary summary (or lossy text only when the caller explicitly requests
  it). Test NUL-only and mixed invalid bytes.
- **Evidence/proven rationale:** [Rust documents](https://doc.rust-lang.org/std/string/struct.String.html#method.from_utf8_lossy)
  that invalid sequences become U+FFFD, not empty output or an error.

### `src/snapshot.rs:69`, `:100` — encoder casts unbounded `usize` lengths to `u32`

- **Wrong/impact:** file count, path length and file byte length are silently truncated with `as u32`
  during encoding. Very large inputs produce an archive representing different values rather than a
  typed overflow error.
- **Root cause:** fixed-width serialization lacks checked conversion.
- **Recommended fix:** use `u32::try_from` for every count/length at encode time and reject overflow;
  streaming v2 should use explicit chunk limits so these values stay representable.
- **Evidence/proven rationale:** this is standard checked-binary-format handling; silent narrowing is
  incompatible with archive integrity. The existing decoder's `checked_add` is the right local model.

## Low

### `src/fs/mod.rs:313` — native directory entries violate `DirEntry`'s cross-target size invariant

- **Wrong/impact:** directories get `metadata.len()` rather than the documented zero, unlike
  `MemoryFs`. Desktop and Android runs fail the same harness assertion.
- **Root cause:** host metadata was copied directly without applying the abstraction invariant.
- **Recommended fix:** set `size = if metadata.is_dir() { 0 } else { metadata.len() }` and test both
  backends with the same contract fixture.

### `src/fs/mod.rs:314` — non-UTF-8 native filenames become different names

- **Wrong/impact:** `to_string_lossy()` can map filesystem entries to U+FFFD names which cannot be
  reopened and can collide, breaking copy/snapshot/diff traversal for legitimate Unix filenames.
- **Root cause:** `SandboxPath` and `DirEntry` are UTF-8-only while host paths are not.
- **Recommended fix:** either reject non-UTF-8 entries explicitly with a useful error (best fit for
  the current portable contract), or redesign path types around `OsString`/byte strings. Never make
  lossy output an input to subsequent I/O.

### `src/fs/mod.rs:65` — path resolution silently trims valid filenames

- **Wrong/impact:** leading/trailing spaces are removed from `requested`, so a valid filename can
  target another file. The whole-space guard relies on that mutation.
- **Root cause:** user-input whitespace normalization is mixed with canonical path normalization.
- **Recommended fix:** trim only for the empty-input check, then parse the original string. Preserve
  exact path bytes/UTF-8 everywhere else; add a leading/trailing-space round-trip test.

## Clean or deliberately non-defective areas

- Snapshot length-prefix truncation checks and UTF-8 validation of path bytes are present; no
  unchecked `u32` length addition in the decoder.
- `SandboxPath` rejects caller-side `..` above root, NUL, and backslash paths in ordinary relative
  flows; `CapFs` uses descriptor-scoped path access and atomic `O_CREAT|O_EXCL` creation. Symlink and
  concurrent-create tests cover those concerns.
- `Snapshot::capture` sorts files and deterministically encodes arbitrary file bytes. Empty-directory
  loss is explicitly documented as an intentional v1 limitation, not a hidden bug.
- `ImageKind` checks PNG/JPEG/GIF/WebP magic bytes, and `base64` has RFC-compatible known-value tests.
- Native `opfs::{read,write,clear}` returns explicit target errors instead of pretending persistence.
