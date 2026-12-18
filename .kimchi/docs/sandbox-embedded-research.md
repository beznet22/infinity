# sandbox-embedded review research ledger

This is a working evidence ledger. Exact source locations, dynamic evidence, severities, and final
recommendations are validated again in `.kimchi/docs/sandbox-embedded-review.md`.

## Confirmed during harness/runtime work

### Backend sandbox scoping

- `EmbeddedBackend::read_file`, `write_file`, `create_file`, `file_exists`, and `grep` accept but
  ignore `_sandbox_dir` and resolve at `/workspace`; `diff_files` resolves the actual supplied
  sandbox name. The desktop harness wrote two files through the backend and found zero files in the
  created sandbox diff.
- Production relevance is confirmed by `sandbox-core/src/server.rs`: the server calls
  `create_sandbox`, then passes that returned path to backend file methods (e.g. lines 1330, 1609,
  1670, 1727, 1820 in the current tree).
- Existing parity tests write and read through the same shared root rather than two sandbox IDs,
  so they do not detect cross-sandbox mixing.
- Final research cross-check: `sandbox-core/src/sandbox.rs` default implementations join the
  supplied `sandbox_dir` with each relative path, establishing the sibling/default contract.

### `DirEntry.size` for directories

- The trait documents size zero for directories. Native `CapFs::list` currently populates
  `metadata.len()` for both files and directories; the desktop assertion fails on the host's real
  directory length. Browser `MemoryFs` explicitly sets directory size zero.
- Final fix will use the trait's own target-independent invariant, with a cross-target fixture that
  exercises both backend implementations.

## Persistence research

### Worker access and OPFS errors

- [MDN: Origin private file system](https://developer.mozilla.org/en-US/docs/Web/API/File_System_API/Origin_private_file_system)
  establishes OPFS secure-context/worker behavior and storage-quota constraints.
- [web-sys `WorkerGlobalScope`](https://docs.rs/web-sys/latest/web_sys/struct.WorkerGlobalScope.html)
  exposes `navigator()` with `WorkerGlobalScope` and `WorkerNavigator` features;
  [web-sys `WorkerNavigator`](https://docs.rs/web-sys/latest/web_sys/struct.WorkerNavigator.html)
  exposes `storage()` with `WorkerNavigator` and `StorageManager`. This is the established wasm
  binding path to use from a worker instead of `web_sys::window()`.
- [MDN: `FileSystemDirectoryHandle.removeEntry()`](https://developer.mozilla.org/en-US/docs/Web/API/FileSystemDirectoryHandle/removeEntry)
  specifies promise rejection, including `NotFoundError` and permission/modification errors. Only a
  confirmed not-found result should be mapped to idempotent-clear success; all other errors need
  propagation with operation context.
- [MDN: `FileSystemDirectoryHandle.getDirectoryHandle()` and related handle APIs](https://developer.mozilla.org/en-US/docs/Web/API/FileSystemDirectoryHandle/getDirectoryHandle)
  documents `NotFoundError` distinctly from permission and type errors. Reads must not collapse every
  promise rejection into “no snapshot”.
- [MDN: `FileSystemFileHandle.createWritable()`](https://developer.mozilla.org/en-US/docs/Web/API/FileSystemFileHandle/createWritable)
  says changes are reflected only after close, commonly via a temporary/swap file, and documents
  `siloed` versus `exclusive` writer modes. Awaiting close is therefore the correct commit point;
  explicit exclusive mode plus an application Web Lock is the proven way to avoid last-writer-wins
  behavior across tabs.

### Native atomicity and durability

- [`cap_tempfile::TempFile`](https://docs.rs/cap-tempfile/latest/cap_tempfile/struct.TempFile.html)
  provides capability-scoped temporary files and `replace(destname)` for persistent replacement,
  including anonymous temporary-file support on Linux/Android. It is the natural battle-tested fit
  for avoiding partially-written final CapFs files without string-based ambient paths.
- [Rust `std::fs::File`](https://doc.rust-lang.org/std/fs/struct.File.html) documents that drop-time
  close errors are ignored and `sync_all` is required when those errors/durability must be handled.
  A mere `flush` on an unbuffered native `File` is not a durability guarantee.
- [SQLite: Atomic Commit](https://sqlite.org/atomiccommit.html) and
  [SQLite: How To Corrupt A Database](https://www.sqlite.org/howtocorrupt.html) document production
  transaction ordering, file and directory sync requirements, and the distinction between atomic
  consistency and power-loss durability. These patterns justify separating `write` (non-durable
  update) from an explicitly atomic/durable commit API rather than silently fsyncing every small edit.

## Rendering research

- [Rust `String::from_utf8_lossy`](https://doc.rust-lang.org/std/string/struct.String.html#method.from_utf8_lossy)
  always decodes invalid sequences to U+FFFD rather than returning an empty string. Consequently the
  branch in `read_segments` that intends to return `<N bytes of binary data>` for non-image binary
  data is unreachable for every non-empty byte slice. Final recommendation will use `std::str::from_utf8`
  (or explicit binary policy) before lossy conversion, retaining lossy display only as an explicit
  text fallback.

## Additional audit leads requiring final validation

- Snapshot trailing bytes, paths, counts and full-tree/full-file buffering need format validation,
  explicit limits, and a streaming/versioned production design assessment.
- Native writes/create_new/copy need atomicity, failure cleanup, and clearly documented durability;
  recursive snapshot/grep/find need depth/file/byte/output caps.
- `git add` succeeds without doing anything, `jj` op-log bounding/undo semantics need review, and
  loose-object reads need validation rather than decompression alone.
- RAP harness lifetime uses `mem::forget` for its temporary directory; server/task cleanup is absent.
