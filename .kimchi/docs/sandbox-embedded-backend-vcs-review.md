# Backend, metadata, VCS, public-claim, and test review

Scope: `src/backend.rs`, `src/metadata.rs`, all `src/vcs/` files, both test files, README/PARITY,
and relevant `sandbox-core`, `sandbox-local`, `sandbox-remote`, and `infinity-wasm` contracts/call
sites. The full source/test surface was read.

## Critical

### `src/backend.rs:69`, `:88`, `:105`, `:116`, `:133` — every backend file tool ignores its sandbox argument

- **Wrong/impact:** `read_file`, `write_file`, `create_file`, `file_exists`, and `grep` ignore
  `_sandbox_dir` and resolve against the single global `/workspace`; `diff_files` uses the supplied
  sandbox name. Two different RAP groups can therefore read/overwrite/search one another's files,
  create-exclusive operations collide globally, path checks do not scope to the requested working
  directory, and diffs disagree with writes. This is a cross-sandbox isolation failure, not just an
  inaccurate path.
- **Root cause:** virtual paths were resolved from a constant rather than the backend method's
  contract-scoped working directory. Tests cover writes to the shared root and consequently reward
  the same bug.
- **Dynamic proof:** the desktop and Android harness wrote `backend.txt` and `new.txt` through the
  backend for `/workspace/backend-thread`, then got zero rather than two files from `diff_files` for
  that sandbox.
- **Recommended fix:** implement one helper that resolves the validated `sandbox_dir` as the virtual
  base and a relative tool path under it; reject absolute tool arguments. Route all operations and
  diffs through the same base. Add two independent groups that prove neither can read/create/search
  the other's files and each gets its own diff. Keep the lifecycle fix below in the same patch series
  because existing multi-call tests rely on the shared-root bug.
- **Evidence/proven rationale:** `sandbox-core/src/sandbox.rs` default methods join against the
  supplied sandbox directory; the server passes `create_sandbox`'s result at
  `sandbox-core/src/server.rs:1330`, `:1609`, `:1670`, `:1727`, and `:1820`. Use that existing
  default/local contract rather than inventing new semantics.

## High

### `src/backend.rs:136`, `:161`; `sandbox-core/src/server.rs:707` — ordinary cleanup deletes persistent workspace contents

- **Wrong/impact:** `create_sandbox` creates `/workspace/{group}`, and every RAP `with_sandbox`
  invocation subsequently calls `cleanup_sandbox`, which recursively removes the directory. Once the
  scope bug is fixed, a file created by `create_file` in one tool call is deleted before the next
  `read_file`. Today's tests avoid this only because file operations bypass that directory.
- **Root cause:** ephemeral per-invocation cleanup semantics were assigned to a cached,
  group-addressed persistent workspace.
- **Recommended fix:** make ordinary `cleanup_sandbox` release per-invocation resources without
  deleting the cached working tree (normally a no-op here), and reserve recursive deletion for
  `cleanup_sandbox_permanently`. Return `Ok` only after the intended lifecycle operation. Add a test
  chain create → read in a second call → modify → read in a third → permanent cleanup → confirmed
  absence.
- **Evidence/proven rationale:** `sandbox-local/src/backend.rs:471-474` explicitly documents ordinary
  cleanup as a no-op because sandboxes are cached, while permanent cleanup at lines 477+ removes the
  cached workspace. Adopt the sibling's established lifecycle.

### `Cargo.toml:70`, `src/js.rs:96` — Boa panics on the actual Android target

- **Wrong/impact:** `boa_engine = { default-features = false }` uses NaN-boxed values without the
  `jsvalue-enum` compatibility representation. On physical `SM-T875` (`arm64-v8a`, Android 13),
  `Context::default()` panics with Boa's unsupported NaN-box assertion instead of executing code.
  `has_code_runtime()` nevertheless reports true for a default Android build. Debug/Clippy/Android
  compilation does not establish runtime compatibility.
- **Root cause:** pointer representation assumptions were not tested on the intended device/address
  layout. The crate's declared `js` capability reflects compilation, not workability.
- **Recommended fix:** enable Boa's `jsvalue-enum` feature for Android (or globally after measuring),
  then execute real loop, memory-limit and FS/shell integration tests on device. Do not hide the
  true capability behind a target-name check; shipping the corrected representation lets
  `has_code_runtime()` remain feature-derived and truthful.
- **Evidence/proven rationale:** [Boa 0.22's feature list/source](https://docs.rs/crate/boa_engine/latest/source/Cargo.toml.orig)
  describes `jsvalue-enum` exactly as the less-performant but platform-compatible replacement and
  points to its pointer-layout issue. The panic itself directs users to this feature; this is the
  upstream-supported fix rather than a workaround.

### `src/vcs/commands.rs:142`, `:163-174` — `git add` is a silent no-op and commits unrelated changes

- **Wrong/impact:** `add` always returns `Ok(String::new())`, while `commit` writes the entire current
  working tree. Files that were never added are committed; modified files can be changed after add
  and the later contents are committed. This is the exact silent-success failure mode the crate
  rejects elsewhere.
- **Root cause:** there is no index/staging model, but the command is advertised instead of refused.
- **Recommended fix:** either implement an index with a proven `gix-index`-style staged snapshot
  model and make status/commit/diff honor it, or, preferably for this deliberately small delivery,
  refuse `add` and explicitly expose/document `commit -a` behavior until staging exists. Add tests
  for add-then-modify and untracked-file exclusion.
- **Evidence/proven rationale:** [official `git-add`](https://git-scm.com/docs/git-add) defines add as
  recording a staged version for the next commit and commit as committing staged changes. Returning
  success without recording that state is incompatible with the command.

## Medium

### `src/metadata.rs:84-86` — metadata enumeration silently loses unreadable/corrupt state

- **Wrong/impact:** `list_all` skips read and JSON failures with no warning/error/count. A corrupt
  state's `get` correctly errors, yet `list_all` presents an incomplete inventory as authoritative,
  compromising cleanup/migration/recovery.
- **Root cause:** availability of remaining entries was prioritized without surfacing skipped ones;
  “same as sandbox-local” copied a failure policy rather than preserving observability.
- **Recommended fix:** return per-file structured errors (or fail the entire listing if the core
  contract can change), and at minimum log an operation/path-specific warning plus expose a skipped
  count in an enriched result. Add corrupt JSON and injected read-error tests.
- **Evidence/proven rationale:** this follows the repository's mandatory no-ignored-errors rule and
  ordinary metadata recovery practice. Compatibility with a sibling's lossy default does not make
  silent loss production-ready.

### `src/vcs/objects.rs:121-139`, `:153-159` — loose object and ref parsing hide corruption

- **Wrong/impact:** `read_object` strips bytes up to the first NUL without validating kind, declared
  length, or that bytes hash to the requested object ID. Trailing/framed corruption can be consumed
  as legitimate content. `get_ref` converts malformed hex into `Ok(None)`, making a corrupt existing
  ref indistinguishable from a missing one.
- **Root cause:** object lookup validates only zlib decompression and fallback paths are conflated
  with missing data.
- **Recommended fix:** parse/verify the loose header and length, enforce exact remaining payload,
  verify the checksum against the requested ID, and parse/validate refs with a typed corruption
  error. Use gitoxide decode helpers instead of custom substring parsing.
- **Evidence/proven rationale:** [`gix_object::decode::loose_header`](https://docs.rs/gix-object/latest/gix_object/decode/fn.loose_header.html),
  [`Data::verify_checksum`](https://docs.rs/gix-object/latest/gix_object/struct.Data.html), and
  `ObjectRef::from_loose` implement these production checks. The [Git object format](https://git-scm.com/book/en/v2/Git-Internals-Git-Objects)
  includes type and byte length in its content-addressed identity.

### `src/vcs/commands.rs:324-361` — `jj` undo does not restore repository/view state

- **Wrong/impact:** undo merely pops the latest `OpEntry`; it does not restore the previous change
  ID, working-copy commit, bookmarks, or descriptions captured in entries. `new` can reuse IDs after
  undo because the next ID is based on log length. This contradicts the claimed operation-log-powered
  undo behavior even for the deliberately small model.
- **Root cause:** operations hold labels/options, not restorable snapshots or parent pointers/state.
- **Recommended fix:** store parent-linked complete view snapshots (working-copy change, commit,
  bookmarks, descriptions) and restore the previous view while recording undo consistently; generate
  collision-resistant unique IDs independently of log length. If that is out of scope, refuse
  `new`/`undo` rather than claiming them. Add undo-after-new and undo-after-bookmark tests.
- **Evidence/proven rationale:** [Jujutsu's operation-log model](https://docs.jj-vcs.dev/latest/operation-log/)
  defines operation views/snapshots and undo/restore in terms of repository state. This is the proven
  model to subset deliberately, not just log deletion.

### `src/vcs/commands.rs:47`, `:348-350`, plus all writers — bounded op log and bookmark invariants are absent

- **Wrong/impact:** `op_log: Vec` grows forever despite documentation saying bounded. No `jj` command
  assigns `wc_commit_id`; therefore `bookmark create` stores an empty-string object ID and claims
  success. The default change ID is also shared across repositories rather than identifying a unique
  change lineage.
- **Root cause:** the state schema exposes fields that command paths never maintain, and no invariant
  validation occurs on save.
- **Recommended fix:** define a real parent/view lifecycle that updates IDs on every relevant
  operation, refuse bookmark creation with no commit, enforce storage/validation limits, and reject
  invalid empty object IDs on load. Bound operation retention without deleting history required by
  undo. A smaller explicitly read-only log would be safer than partially mutable commands.
- **Evidence/proven rationale:** Jujutsu's referenced view model supplies the required commit/change
  invariants. Git/JJ IDs must be present and structurally valid before display as refs/bookmarks.

### `src/vcs/commit.rs:28`, `:45` — `.jj` internal state is committed into Git trees

- **Wrong/impact:** root traversal excludes only `.git`, despite jj and git explicitly sharing the
  object store. Mutable `.jj/sandbox-v1.json` becomes a committed source file, causing repository
  history to contain internal operation state and continually changing, noisy trees.
- **Root cause:** co-located metadata exclusions were not updated when JJ support was added.
- **Recommended fix:** explicitly exclude tool-owned `.jj` state from ordinary working-tree commits
  (and define a shared ignore boundary in core if more metadata types appear). Test co-located
  `jj init` followed by `git add/commit` and inspect the actual tree, not only the commit message.
- **Evidence/proven rationale:** existing `.git` exclusion is the same necessary repository-metadata
  boundary; co-located VCS implementations keep operation metadata out of content trees.

### `src/backend.rs:33`, `:141`, `:173`, `:187` — dead baseline map adds state but discards lock failure

- **Wrong/impact:** `created` stores `Vec::new()` per group and removes entries but is never used to
  produce a baseline/diff. Mutex poisoning is ignored. This gives a false impression that creation
  snapshots support diffs and leaks state when poisoned without any semantic benefit.
- **Root cause:** unfinished baseline infrastructure was left as a decorative field around the real
  all-files-added walk.
- **Recommended fix:** remove the map if all-added is the intentional contract, or implement an
  actual baseline snapshot/diff model and propagate/reconcile lock errors. Do not leave latent state
  with an unused invariant.

### `crates/infinity-wasm/src/lib.rs:41` — no host publishes/executes the embedded backend

- **Wrong/impact:** the wasm host still returns a prose “none” capability and never constructs
  `EmbeddedExecutor`/`EmbeddedBackend`; embedded's `BACKEND_ID` is therefore not integrated. This
  host integration is honestly called out in README, but it is a production-blocking delivery gap.
- **Root cause:** host wiring was not finished, and a comment in embedded says the prose “used to”
  exist although the current related crate still returns it.
- **Recommended fix:** after the browser blockers are fixed, publish capabilities from actual built
  features/backend registration and route host file/execution calls through `EmbeddedExecutor`.
  Add an end-to-end host test rather than only direct crate examples. The capability report must be
  data, not prose/platform identity.

## Low

### `tests/harness/mod.rs:75`, `:68-86` — RAP tests deliberately leak directories and tasks

- **Wrong/impact:** `std::mem::forget(dir)` intentionally leaks every temporary workspace; the Axum
  server and callback channel have no shutdown guard. A large/repeated test process accumulates
  directories/threads/network tasks and can mask lifecycle failures.
- **Root cause:** lifetimes were solved by leaking instead of RAII ownership.
- **Recommended fix:** let `Sandbox` own the `TempDir`, hold `JoinHandle`s/cancellation for servers,
  and implement `Drop` to stop tasks and remove the workspace. This is standard async/test RAII
  cleanup; port the local sibling's established server fixture pattern if available.

### `tests/parity.rs:6-11`; `PARITY.md:158`; `src/vcs/commands.rs:99-103` — current documentation/errors are self-contradictory

- **Wrong/impact:** test comments say RAP handlers bypass backends even though they now use them;
  PARITY says `default = ["js", "jq"]` while Cargo enables `vcs` too; bare `git` says checkout is
  supported while calling it returns not implemented. These statements direct consumers toward the
  wrong contract/tests.
- **Root cause:** documentation and lists were not updated after the implementation changed.
- **Recommended fix:** update claims from the actual source matrix and feature list, and make error
  text use the same per-subcommand implementation registry. Add a lightweight doc/feature assertion
  where practical rather than copy-pasting.

## Clean or intentionally limited areas

- Capability predicates are explicit and correct for a non-spawning backend. `push_sandbox` and
  unsupported squash return errors instead of false successes; missing `spawn_command` has a typed
  core default guarded by `supports_spawn`.
- `EmbeddedMetadataStore` correctly maps a missing `get` to `None`, serializes the core `RepoState`
  shape, maps JSON failures to `MetadataError` on direct get, and supports idempotent deletion under
  its current namespace assumptions.
- The loose Git blob constant `ce013625...` is correct, tree sorting has Git-specific handling, and a
  real external `git log` test verifies basic loose-object/commit/ref interoperability. Limits such
  as no checkout/tree-based diff and “jj is not Jujutsu” are stated rather than hidden, although the
  implemented commands above still violate their subset contracts.
- Related crates confirm `sandbox-embedded` has not been product-wired despite its API traits. This is
  a named integration gap, not evidence that hidden host code exists elsewhere.
