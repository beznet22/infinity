# `sandbox-embedded` exhaustive review

## Overall readiness

**Not production-ready.** The implementation has useful low-level building blocks—capability-scoped
native paths, a small dispatch surface, deterministic loose Git objects, typed capability refusals,
and good legacy happy-path tests—but three target/contract failures are critical: the browser memory
filesystem aborts during construction, dedicated-worker OPFS cannot open storage, and backend file
operations ignore sandbox identity and can mix sessions. Android's advertised JavaScript runtime
also panics on a real device. Beyond those defects, error swallowing, non-atomic persistence,
unbounded memory/CPU use, incomplete command grammars and lifecycle semantics create significant
correctness and data-loss risks. The full legacy suite passes 131 tests, and desktop/Android execute
all 13 new API groups, but those tests expose defects not covered by the legacy suite. Browser tests
fail before the shared scenario registry; direct worker OPFS execution independently fails too.

## Critical

### C01 — `src/fs/wasm.rs:26`: `MemoryFs::new()` aborts in the browser

`vfs::MemoryFS::new()` calls `SystemTime::now()` (`vfs-0.12.2/src/impls/memory.rs:323`), which
panics on `wasm32-unknown-unknown`; other operations call it too. The real worker aborted before
`memory_fs_created`, so no browser scenario runs. **Root cause:** a native-time-dependent dependency
was accepted after compile-only validation. **Fix:** use `web_time::SystemTime` through an upstream
or explicitly maintained target-cfg patch to `vfs`, then run all methods in a real worker;
alternatively replace this dependency with a deliberately smaller BTreeMap backend after measuring
maintenance tradeoffs. [Rust issue #48564](https://github.com/rust-lang/rust/issues/48564) proves the
operation, and [`web-time`](https://docs.rs/web-time/latest/web_time/) provides the battle-tested
browser implementation.

### C02 — `src/opfs.rs:89`: dedicated workers cannot access the OPFS transport

`web_sys::window()` is `None` in a dedicated worker, so `directory()` resolves to `None` and write
fails with “could not create the snapshot file”. This was reproduced independently with a manually
constructed snapshot, without `MemoryFs`. **Root cause:** a Window API was used for a worker-only
host design. **Fix:** resolve `js_sys::global()` as `WorkerGlobalScope`, then
`navigator().storage()` using `WorkerGlobalScope`/`WorkerNavigator` web-sys features; optionally use
one explicit Window-or-Worker resolver. [MDN OPFS](https://developer.mozilla.org/en-US/docs/Web/API/File_System_API/Origin_private_file_system)
and [`WorkerNavigator`](https://docs.rs/web-sys/latest/web_sys/struct.WorkerNavigator.html) define
this standard production path. Test actual clear/write/read/reload behavior in a DedicatedWorker.

### C03 — `src/backend.rs:69`, `:88`, `:105`, `:116`, `:133`: backend file tools ignore `sandbox_dir`

Read/write/create/exists/grep all resolve at the global root while `diff_files` scopes to the supplied
sandbox. Groups can read, overwrite, and search one another's files, exclusive creates collide, and
backend writes are absent from their own diff (reproduced desktop and Android). **Root cause:**
constant-root resolution plus tests that use the same shared root. **Fix:** introduce one helper that
resolves every validated tool path under the supplied virtual sandbox directory, including grep and
diff; reject absolute tool arguments. Test two mutually invisible groups. The existing defaults in
[`sandbox-core/src/sandbox.rs`](https://doc.rust-lang.org/std/path/struct.PathBuf.html#method.join)
and real `sandbox-core/src/server.rs:1330,1609,1670,1727,1820` call sites prove the intended
contract—no new abstraction is needed.

## High

### H01 — `src/backend.rs:136`, `:161`: per-tool cleanup destroys the persistent working tree

`with_sandbox` cleans up after every call, and embedded cleanup recursively deletes
`/workspace/{group}`. With C03 fixed normally, create-file followed by read in the next call loses
the file; currently shared-root writes mask this. **Root cause:** temporary-operation cleanup was
applied to a cached persistent workspace. **Fix:** make ordinary cleanup release only
per-invocation resources (normally no-op), leaving recursive deletion to permanent cleanup, with a
multi-call persistence/lifecycle test. `sandbox-local/src/backend.rs:471-474` explicitly implements
this cached-sandbox semantics and is the proven sibling model.

### H02 — `Cargo.toml:70`, `src/js.rs:96`: Android JavaScript execution panics

The default NaN-boxed Boa representation panics on the physical SM-T875 / arm64-v8a / Android 13
run (`nan_boxed.rs:284`), while `has_code_runtime()` advertises true. **Root cause:** a pointer-layout
assumption passed compile checks but was never run on device. **Fix:** enable Boa 0.22's
[`jsvalue-enum` feature](https://docs.rs/crate/boa_engine/latest/source/Cargo.toml.orig) for Android
(or globally after measurements) and execute runtime/FS/shell tests on device. This is upstream's
supported less-performant, more-compatible representation, not a custom workaround.

### H03 — `src/executor.rs:114-133`: rejected requests still execute side effects

`shell.run` precedes `stdin`/`env` refusal; write/delete/VCS side effects can occur even though the
call returns an error/failure. **Root cause:** post-dispatch validation. **Fix:** fully validate argv,
cwd, stdin and env before any shell construction/dispatch and return one consistent error shape.
Include a write-command regression proving no side effect. The sibling `ProcessSandboxExecutor`
performs all request validation/configuration before spawn, which is the battle-tested preflight
model.

### H04 — `src/opfs.rs:103`, `:117`, `:120`, `:82`: OPFS failures are mistaken for absence/success

Every read-open error becomes `Ok(None)`, casts can silently become `None`, and `clear` ignores all
removal errors. Permission/quota/type/I/O damage can therefore trigger overwrite-from-empty, while
stale data survives a reported clear. **Root cause:** errors were collapsed instead of classifying
DOM exceptions. **Fix:** map only verified `NotFoundError` to absence/idempotent clear; propagate all
other failures and bad casts with operation context. [MDN `removeEntry`](https://developer.mozilla.org/en-US/docs/Web/API/FileSystemDirectoryHandle/removeEntry)
and handle APIs define distinct error categories and are the production contract.

### H05 — `src/fs/mod.rs:259`, `:267`, `:326`: native writes/copies/create-new are non-atomic and non-durable

`Dir::create` truncates final names; `create_new` creates its final name before writing. Short writes,
quota failures or crashes can leave/truncate valid files or leave partial exclusive files that block
retry. No sync/close/commit contract exists. **Root cause:** direct final-path create/write without
staged commit. **Fix:** use [`cap_tempfile::TempFile`](https://docs.rs/cap-tempfile/latest/cap_tempfile/struct.TempFile.html)
for staged replacement, cleanup incomplete creates, and add an explicit durable commit path using
file `sync_all` and parent-directory sync. [Rust File docs](https://doc.rust-lang.org/std/fs/struct.File.html)
and [SQLite atomic commit](https://sqlite.org/atomiccommit.html) establish this production pattern.

### H06 — `src/fs/wasm.rs:54`, `src/snapshot.rs:91`: restore empties the live tree before success

A restore error loses all old data and exposes a partial new workspace because `self.root` is reset
before entry ingestion. **Root cause:** no validated staging/commit boundary. **Fix:** validate all
entries, build the complete replacement locally, and pointer-swap only on success; the old root must
survive every injected failure. [SQLite atomic commit](https://sqlite.org/atomiccommit.html) is the
canonical no-partial-state model.

### H07 — `src/snapshot.rs:47`, `:69`, `src/opfs.rs:58`: snapshot I/O has unbounded full-tree copies

Capture loads every file, encode allocates the entire image again, JS receives another copy, and
there are no count/depth/file/aggregate/output limits or dirty tracking. Workspaces can cause excess
memory, UI stalls and OOM. **Root cause:** archive convenience replaced production persistence.
**Fix:** stream a versioned/checksummed manifest and chunks, add explicit quotas and depth/resource
limits, use incremental dirtied-state writes, and handle quota failures even after checking
[`StorageManager.estimate()`](https://developer.mozilla.org/en-US/docs/Web/API/StorageManager/estimate).
These are established streaming/browser-storage mechanisms; compilation-time size savings do not
justify runtime memory exhaustion.

### H08 — `src/executor.rs:121-135`, `src/backend.rs:69-151`, `src/metadata.rs:41-87`: async entry points block their executor

All filesystem, shell, traversal and metadata work is synchronous inside async methods, so large I/O
or compute stalls shared workers. **Root cause:** sync `SandboxFs` was carried through async APIs
without a native adapter. **Fix:** offload bounded native closures through
[`tokio::task::spawn_blocking`](https://docs.rs/tokio/latest/tokio/task/fn.spawn_blocking.html),
with a concurrency cap and direct local execution on wasm. Tokio explicitly recommends this approach
and documents that cancellation only stops waiting, not the OS write.

### H09 — `src/dispatch/parse.rs:142`, `src/commands/text/mod.rs:59`: file errors become empty success

`read_or_empty` maps every resolve/read failure to empty input; grep skips every read failure.
Missing/unreadable paths can make head/sort/uniq/cut/awk/wc or grep succeed with empty output.
**Root cause:** helper APIs return strings rather than `Result`. **Fix:** propagate typed failures and
keep no-match distinct from read failure; test all affected command families with injected I/O
failures. This follows normal utility exit-status behavior and the project's no-ignored-errors rule.

### H10 — `src/dispatch/mod.rs:181-196`, `src/dispatch/commands.rs:241-260`: append loses content and arbitrary bytes

Redirect append and `tee -a` read/concatenate/rewrite entire files, use lossy UTF-8, and default on
read failure; concurrent appends lose updates. **Root cause:** append emulation through the limited
trait instead of a real operation. **Fix:** add `SandboxFs::append` based on byte-oriented
[`OpenOptions::append`](https://doc.rust-lang.org/std/fs/struct.OpenOptions.html#method.append), or
explicitly refuse unsupported backends; propagate all I/O errors and never use text conversion here.
The std primitive defines the production-proven end-of-file concurrency guarantee and its limits.

### H11 — `src/dispatch/commands.rs:48`, `:196`, `:320`, `:357`: option values are misclassified as operands

`cut -d , ...` and `awk -F , ...` read `,` as a filename (empty after H09), and grep `--include`
shifts its pattern/root. Invalid counts/cut fields silently default/disappear. **Root cause:** a
hyphen-only filter with no option-value ownership. **Fix:** use per-command option parsers that
consume values once, handle `--`, and reject bad/missing values; assert stdout, not just success.
[POSIX Utility Conventions](https://pubs.opengroup.org/onlinepubs/9799919799.2024edition/basedefs/V1_chap12.html)
formalize this established `getopt`-style distinction.

### H12 — `src/js.rs:37-48`, `:87-120`: JS and command resource limits do not cover memory/all compute

Loop count and recursion depth alone do not bound source/object/string/array allocations, native
builtins, transcripts/files, regex/JSON work or recursive walkers; OOM/stack overflow remains
possible. **Fix:** add source/input/output/depth/file limits and Boa stack-size limits immediately.
**Design decision required:** Boa's documented `RuntimeLimits` and Tokio blocking tasks do not offer
a general heap quota/safe forced cancellation. Do not claim untrusted-code safety from a watchdog;
choose cooperative limits for trusted/model code or a separately supervised runtime architecture.
[Boa limits](https://docs.rs/boa_engine/latest/boa_engine/vm/struct.RuntimeLimits.html) confirm the
available subset; no proven single in-process patch solves all allocation/cancellation paths here.

### H13 — `src/vcs/commands.rs:142`, `:163-174`: `git add` silently stages nothing, commit captures everything

`add` returns success with no state while commit walks all files, so untracked-by-user and post-add
modifications enter commits. **Root cause:** no index exists behind an advertised command. **Fix:**
refuse `add` until staging exists and explicitly document `commit -a` behavior (preferred for the
current minimal scope), or implement a `gix-index`-style staged model. [Official git-add](https://git-scm.com/docs/git-add)
specifies the staged snapshot contract. Silent approximation is not acceptable.

## Medium

### M01 — `src/snapshot.rs:100`, `:69`, `src/fs/wasm.rs:55`: archive semantics are not validated

Decode accepts absolute/traversal/duplicate paths and trailing bytes; restore strips leading `/` and
lets `vfs` normalize `..`, changing meaning instead of refusing. **Fix:** require shared canonical
`SandboxPath` validation, unique exact relative paths, no trailing bytes, and a checksum before the
staged restore. [OWASP](https://cheatsheetseries.owasp.org/cheatsheets/Input_Validation_Cheat_Sheet.html)
recommends parse-then-validate for untrusted structured input; the existing path type is the right
single validator.

### M02 — `src/snapshot.rs:47-64`: capture is not a point-in-time snapshot

Concurrent directory/file changes can produce mixed versions, partial reads or capture failures while
`Snapshot::capture` walks the live FS; `&self`/web-lock comments do not enforce a transaction.
**Fix:** introduce per-workspace read/write ownership spanning all mutations and the whole capture,
or version/COW the filesystem. Ordinary `RwLock` ownership provides lock exclusion;
[SQLite's transaction model](https://sqlite.org/lockingv3.html) illustrates why read transactions
must see one version. Do not take an OS global lock—scope per workspace.

### M03 — `src/fs/wasm.rs:127-135`: memory listing hides entry errors

`is_dir` failure becomes “file”; metadata failure becomes zero size. **Fix:** propagate per-entry
errors with the child name, as the outer `read_dir` already does. Returning false metadata is not an
acceptable degradation.

### M04 — `src/opfs.rs:24`, `:55`: fixed snapshot naming and default siloed writes allow ownership loss

All origin workspaces share one snapshot path, and default `siloed` streams permit last-close-wins.
The claimed host Web Lock is not an enforced API contract and no wasm integration supplies it.
**Fix:** namespace by stable workspace ID and use a real application Web Lock around
read-modify-write/restore, with optional exclusive writer mode. [MDN `createWritable`](https://developer.mozilla.org/en-US/docs/Web/API/FileSystemFileHandle/createWritable)
proves both the default race and exclusive option.

### M05 — `src/segments.rs:89`: binary fallback is dead code

Lossy decoding is non-empty for every non-empty byte slice, so the advertised binary summary never
runs and invalid binary renders U+FFFD soup. **Fix:** inspect with `std::str::from_utf8`; return valid
text or explicit binary summary, with lossy text only as an explicit request. [Rust's
`from_utf8_lossy`](https://doc.rust-lang.org/std/string/struct.String.html#method.from_utf8_lossy)
documents the replacement behavior.

### M06 — `src/commands/text/mod.rs:216-219`: sed `i` flag is silently ignored

Only `g` is inspected despite advertised `[gi]` support. **Fix:** reject unknown flags and either
use `regex::RegexBuilder::case_insensitive` or explicitly refuse `i` when the binary-size tradeoff
wins. [RegexBuilder](https://docs.rs/regex/latest/regex/struct.RegexBuilder.html) provides the proven
implementation and size-limit support. Never silently ignore the request.

### M07 — `src/commands/text/mod.rs:151-186`, `:313-359`: tr/awk partial grammars accept unsupported programs

`[:alpha:]` becomes literal tr characters rather than a documented refusal; awk `{print $1+$2}`
prints an expression as text rather than rejecting arithmetic. **Fix:** validate the full supported
syntax before evaluation and reject every other construct with a specific error. A small complete
grammar is safer than permissive approximation; [POSIX conventions](https://pubs.opengroup.org/onlinepubs/9799919799.2024edition/basedefs/V1_chap12.html)
and the crate's refusal policy support this approach.

### M08 — `src/dispatch/parse.rs:20-44`, `:64-99`: incompatible hand-written shell lexers change input meaning

Backslash escapes are not respected by separator scanning, single `&` behaves like `&&`, and invalid
or escaped redirect targets become argv instead of parse/path errors. Quoted redirect targets are not
shell-word decoded. **Root cause:** operator scanning and `shell_words::split` independently define
syntax. **Fix:** parse once into words/operators/redirects, using maintained `shell_words`
tokenization plus explicit operator states; reject unsupported/malformed operations pre-execution.
[POSIX Shell Command Language §2](https://pubs.opengroup.org/onlinepubs/9799919799.2024edition/utilities/V3_chap02.html)
provides the reference grammar.

### M09 — `src/commands/files.rs:96-117`: `mktemp` has a create race

`exists` then `write` permits concurrent callers to select and overwrite the same candidate.
**Fix:** use capability-scoped [`cap_tempfile::TempFile`](https://docs.rs/cap-tempfile/latest/cap_tempfile/struct.TempFile.html)
or the backend's exclusive-create primitive, with an actual concurrent barrier test. Atomic creation
is the standard tempfile solution; predictable counters are not exclusive creation.

### M10 — `src/executor.rs:71`: write diff discards old-file read failures

Any old-file error is treated as an empty file, turning an unreadable existing file into an
apparently new-file diff before write. **Fix:** map only explicit not-found to empty; abort all other
reads before write. Binary writes must not go through lossy text-diff logic.

### M11 — `src/js.rs:112-120`, `:202-216`, `:277`: JS conversion/lock failures are hidden

Failed value/argument strings become empty/missing, a poisoned transcript becomes empty, and cwd
lock poisoning falls back to root—which can target the wrong directory for subsequent writes.
**Fix:** return `JsError`/typed errors for every conversion and lock failure, never recover cwd to a
new authority root. This follows basic Rust `Result` discipline; there is no error compatibility
benefit to silently changing paths.

### M12 — `src/metadata.rs:84-86`: metadata listing hides corrupt/unreadable state

`list_all` silently skips read/JSON errors and presents an incomplete set as authoritative even
when direct `get` reports the same corruption correctly. **Fix:** expose structured per-file
failures/skipped counts, or fail the listing, with corrupt/read-error fixtures. Compatibility with
`sandbox-local` should not override the repository's no-ignored-errors requirement.

### M13 — `src/vcs/objects.rs:121-139`, `:153-159`: object/ref corruption is accepted or hidden

Object reads do not validate kind, declared length, trailing payload or hash identity; invalid ref
hex becomes “missing”. **Fix:** use `gix_object::decode::loose_header`, enforce exact payload,
verify checksum to requested ID, and return typed corrupt-ref errors. Gitoxide's [`Data::verify_checksum`](https://docs.rs/gix-object/latest/gix_object/struct.Data.html)
and header decoders provide the battle-tested checks; [Git's format](https://git-scm.com/book/en/v2/Git-Internals-Git-Objects)
requires them.

### M14 — `src/vcs/commands.rs:324-361`: jj undo does not restore state and can reuse IDs

Undo only pops a log entry, not the working-copy change, commit, bookmark or description state;
new IDs derive from shortened log length and can repeat. **Fix:** store parent-linked full view
snapshots and restore them, or refuse these commands until that exists. [Jujutsu operation-log
views](https://docs.jj-vcs.dev/latest/operation-log/) are precisely the established state model.

### M15 — `src/vcs/commands.rs:47`, `:348-350`: claimed bounded log/bookmark invariants are missing

The operation log has no bound, no writer sets `wc_commit_id`, and bookmark creation stores an empty
ID with success; default change IDs are shared across repos. **Fix:** maintain commit/change ID
invariants on every mutation, refuse empty IDs/no-commit bookmarks, and bound history while keeping
sound undo snapshots. Reject invalid persisted state on load. The Jujutsu view model above is the
appropriate proven reference.

### M16 — `src/vcs/commit.rs:28`, `:45`: internal `.jj` state is committed into Git content

Only `.git` is excluded, so co-located mutable `.jj/sandbox-v1.json` enters commits and creates noisy
internal history. **Fix:** exclude tool-owned jj state at the same repository metadata boundary and
test a co-located commit's real tree. This generalizes the existing, necessary `.git` exclusion.

### M17 — `src/backend.rs:33`, `:141`, `:173`, `:187`: decorative baseline map discards poison errors

`created` stores empty vectors unused for diff/baseline semantics, and lock failures disappear.
**Fix:** remove it if all-added is deliberate, or implement real baselines and handle poison. Dead
state cannot be relied on to provide future correctness.

### M18 — `crates/infinity-wasm/src/lib.rs:41`: host integration remains absent

The browser host still exposes prose “none” and never registers the embedded backend/executor.
**Fix:** after browser blockers are fixed, publish data-derived capabilities and route host calls
through `EmbeddedExecutor`/`EmbeddedBackend`, with an end-to-end host test. This is honestly
acknowledged in README but blocks product use; `BACKEND_ID` alone is not wiring.

## Low

### L01 — `src/snapshot.rs:69`, `:100`: unchecked `usize -> u32` serialization casts

Counts/lengths silently wrap above `u32::MAX`, producing different archive metadata. **Fix:** use
checked [`u32::try_from`](https://doc.rust-lang.org/std/primitive.u32.html#method.try_from) and
reject overflow; streaming chunk limits should prevent these states.

### L02 — `src/fs/mod.rs:313`: directory size violates the trait invariant

Native directories use host `metadata.len()` instead of documented zero (desktop and Android
harness failure); memory uses zero. **Fix:** return zero for directories and apply the
`DirEntry`-level invariant consistently to both backends, as documented at
`src/fs/mod.rs:141`.

### L03 — `src/fs/mod.rs:314`: lossy native filenames cannot reliably round trip

Non-UTF-8 names become U+FFFD, potentially colliding and preventing subsequent reads. **Fix:** reject
non-UTF-8 entries explicitly (smallest portable contract change) or move path types to `OsString`/byte
paths; [`OsString`/`OsStr`](https://doc.rust-lang.org/std/ffi/struct.OsString.html) and
[`OsStr::to_string_lossy`](https://doc.rust-lang.org/std/ffi/struct.OsStr.html#method.to_string_lossy)
document both the native-byte alternative and the replacement behavior. Never feed lossy names back
to I/O.

### L04 — `src/fs/mod.rs:65`: resolution mutates valid leading/trailing-space names

`requested.trim()` can target a different file. **Fix:** trim only for the empty-path check, then
parse the original text and test exact space-preserving round trips.

### L05 — `src/executor.rs:124-128`; PARITY executor table: env refusal shape disagrees with docs

Env returns `Ok(status=1)` while docs say `Err` and stdin already returns `Err`. **Fix:** choose one
typed contract after H03 and test it; this prevents host-specific branching.

### L06 — `src/dispatch/mod.rs:149`, `src/dispatch/parse.rs:41`: avoidable pipeline/segment copies

stdout and split buffers are cloned repeatedly. **Fix:** move consumed outputs with
[`std::mem::take`](https://doc.rust-lang.org/std/mem/fn.take.html), then benchmark large pipelines.
This is a small ownership fix, not a new runtime abstraction.

### L07 — `tests/harness/mod.rs:75`, `:68-86`: RAP fixture leaks directories and async tasks

`mem::forget(tempdir)` and absent server shutdown accumulate resources. **Fix:** retain the TempDir,
own JoinHandles/cancellation and clean up via RAII/Drop, following standard server-fixture practice.
This will also make lifecycle defects easier to assert.

### L08 — `tests/parity.rs:6-11`, `PARITY.md:158`, `src/vcs/commands.rs:99-103`: docs/errors conflict with implementation

The test says handlers bypass backend, PARITY omits `vcs` from default features, and bare git calls
checkout supported while refusing it. **Fix:** generate/verify claims from current feature/method
registries where possible and remove stale comments/messages so users test the real contract.

## Production-ready pluggable filesystem requirements

1. **One scoped path/namespace model.** Preserve `SandboxPath` validation and cap-std containment;
   every backend operation must include its sandbox base, with separate workspaces for every group.
   Explicitly reject or support non-UTF-8 names and preserve valid whitespace exactly. Absolute,
   traversal, malformed and symlink paths require target-equal tests.
2. **A real backend capability contract.** Document atomicity for create/write/copy/rename/append,
   file-vs-directory entry metadata, whether parent directories are implicit, symlink behavior,
   UTF-8 restrictions, locking and maximums. Add byte-preserving `append`; do not emulate it with
   lossy text rewrites. OPFS remains an async persistence adapter, not a reason to force `async fn`
   through the simple synchronous shell trait.
3. **Atomic updates and restore.** Native uses cap-tempfile staged replacement; exclusive-create
   failures clean up; snapshot ingestion validates/stages fully and preserves the old root on every
   error. Ordinary cleanup never deletes cached workspaces. Metadata writes get the same atomicity.
4. **Explicit durability semantics.** Separate fast non-durable edits from a documented commit API.
   Native commit requires file and parent-directory syncs where power-loss durability is requested;
   OPFS commit means successful write and awaited stream close. Describe crash guarantees honestly
   rather than treating `flush()` as durability.
5. **Point-in-time consistency and ownership.** Use per-workspace mutation/read locks or COW/versioned
   snapshots during capture. Use Web Locks across tabs/workers plus namespaced snapshot IDs and
   exclusive-create semantics; never rely on an unenforced comment about a single writer.
6. **Strict, resource-bounded archive format.** Canonical unique paths, no trailing bytes, checked
   integer conversions, versioning/migration, archive checksums, file/count/depth/byte limits, and
   failure-injection tests. Decide and document whether empty directories and file modes must be
   preserved; the current documented empty-directory loss is not production parity.
7. **Streaming and backpressure, not whole-workspace duplication.** Chunked manifest/content writes,
   incremental dirty-state persistence, bounded queues and bounded report/output sizes. Do not hold
   FS bytes + encoded bytes + JS copies simultaneously. Enforce execution depth and CPU time/size
   budgets across shell, VCS, grep/find and JS as well.
8. **Quota and eviction handling.** Use `StorageManager.estimate()` as an approximate signal only,
   handle quota errors transactionally, and expose actionable typed errors. If critical persistence
   is required, use `navigator.storage.persist()` from an appropriate Window host flow and describe
   best-effort eviction otherwise; workers can use `persisted()`/estimate methods but not all
   browsers expose `persist()` in WorkerNavigator.
9. **Correct async boundaries on native.** Keep the sync shell simple, but offload bounded
   `cap-std`/compute work using `spawn_blocking` with overload limits and explicit cancellation
   semantics. On browser, ensure the synchronous FS never performs `SystemTime::now()` or other
   host-free std calls; OPFS remains asynchronous transport.
10. **End-to-end target/integration gates.** Exercise the same contracts on desktop, a real Android
    app/device and dedicated browser workers, including reload/restart, two tabs/workspaces,
    concurrent writers, quota/disk-full, corrupt snapshots/refs, dump/restore failures and deep/large
    trees. Register the backend with `infinity-wasm` and test `segments`/diff/image flows as raw
    bytes; compile/clippy checks alone are not acceptance evidence.

## Prioritized “must implement” list

1. **Restore backend isolation and lifecycle (C03, H01).** Adopt the core/local sandbox-directory and
   cached-cleanup contracts; add two-group and multi-invocation tests before any release.
2. **Make browser construction and OPFS access work (C01, C02).** Apply `web-time` to the `vfs`
   browser time source and `WorkerNavigator.storage()` for OPFS; require a real worker reload test.
3. **Make Android JS match its advertised capability (H02).** Enable Boa `jsvalue-enum` and require
   physical-device runtime tests.
4. **Write the FS semantic/resource contract first.** Define workspace identity, byte/path invariants,
   append/atomicity, durability, locks, limits, quota and error behavior across CapFs/MemoryFs/OPFS.
   Use the core trait and browser filesystem standards rather than implicit per-module assumptions.
5. **Implement atomic, correct persistence (H04-H07, M01-M04, L01-L04).** Use cap-tempfile,
   Worker-scoped storage with exact errors, staged restore, Web Locks/namespaces, strict validated
   streaming snapshots, checked integers, quotas and point-in-time capture. This is the largest FS
   work package and must precede real user data.
6. **Eliminate silent errors and execution-before-refusal (H03, H09-H11, M10-M12).** Preflight
   requests, use `Result` end to end, implement real append and command-specific option parsing, and
   preserve metadata/JS failures. POSIX `getopt` semantics and normal Rust error propagation are the
   proven models.
7. **Put a native async/resource boundary around compute (H08, H12).** Use bounded `spawn_blocking`
   and concrete source/output/file/depth limits. Make the required architectural choice for JS:
   cooperative Boa limits or a genuinely supervised isolated runtime—do not advertise a strong
   in-process memory/kill guarantee that Boa cannot provide.
8. **Replace partial shell behavior with complete parsers (M06-M09).** Use one shell tokenizer/AST,
   full per-command syntax checks, proper case-insensitive regex or explicit refusals, and atomic
   tempfile creation. POSIX behavior should be either supported or rejected, never approximated
   silently.
9. **Repair VCS contracts or narrow the advertised surface (H13, M13-M16).** Refuse `git add`
   staging until real staging exists, validate objects/refs through gitoxide, exclude internal `.jj`
   data, and implement complete parent/view snapshots for jj or refuse new/undo/bookmark mutations.
10. **Finish wiring, documentation and test ownership (M17-M18, L05-L08).** Register the real backend
    with `infinity-wasm`, remove dead baselines, update claims/capabilities, use RAII test cleanup,
    and keep the new cross-platform scenario runner in the required production gate.

## Areas explicitly clean in this review

- No `TODO!`, `unimplemented!`, hidden process-spawn fallback, or process-wide `chdir` was found in
  production code. Missing VCS/process features are generally named—`git add` is the important
  silent exception.
- `SandboxPath` ordinary `..` rejection, descriptor-scoped `CapFs`, and `O_CREAT|O_EXCL` creation are
  sound for their tested operating range, including concurrent create and escaping-symlink cases.
- All listed command names have real dispatch arms, sorted unique feature-aware advertisement, and
  refusal messages for unavailable process executables/feature-disabled jq. These arms are not proof
  of complete option semantics, detailed above.
- `RepoState` JSON shape, direct metadata `get` errors/missing behavior, stable backend identity,
  and no-spawn/no-push capability predicates are correct within their intended contracts.
- Snapshot sorted output and truncation-readable length checks, RFC-compatible base64 vectors and
  magic-byte image detection work for ordinary fixtures. Documented empty-directory/non-durable
  limitations are classified separately from implementation defects.
- Loose Git blob hashing, standard object paths, zlib wrapping, ref/tree sorting and basic commit
  interoperability are validated by a real external `git log`; this is the cleanest VCS area.
- `HostHandle`'s sole `unsafe Trace` impl holds Arc/Rust data and no GC-managed references; the
  justification is consistent with actual fields. No other unsafe blocks were found.

## Detailed evidence and companion files

- `.kimchi/docs/sandbox-embedded-fs-review.md`
- `.kimchi/docs/sandbox-embedded-execution-review.md`
- `.kimchi/docs/sandbox-embedded-backend-vcs-review.md`
- `.kimchi/docs/sandbox-embedded-research.md`
- `.kimchi/docs/sandbox-embedded-verification.md`
- Harness: `crates/sandbox-embedded/examples/api_scenarios/`
- Runtime logs: `.kimchi/docs/sandbox-embedded-runs/`
