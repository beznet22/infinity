# sandbox-embedded

A cross-platform sandbox that runs **one** Rust implementation on a browser, in a Tauri window, on
Android, and in a headless background worker — with **no process spawning anywhere**.

Where [`sandbox-local`](../sandbox-local/src/backend.rs) gives the agent a `fork`/`exec` shell and a
jj-or-git worktree, this crate gives it a jailed virtual filesystem, an in-process command
dispatcher, and an optional JavaScript runtime. Both implement the same
[`sandbox-core`](../sandbox-core/src/sandbox.rs) traits, so a host can swap one for the other.

**Status:** works and is tested (158 unit and integration tests, clippy clean on `x86_64`,
`aarch64-linux-android` and `wasm32`). `infinity-wasm` hosts it through `BrowserSandbox`; no product
registers its tools as a `sandbox` capability yet. See [PARITY.md](./PARITY.md) for the
contract-by-contract comparison with `sandbox-local` and the honest list of what is absent.

---

## Contents

- [Why it exists](#why-it-exists)
- [Quick start](#quick-start)
- [Features and what they cost](#features-and-what-they-cost)
- [API reference](#api-reference)
  - [`SandboxFs`](#sandboxfs) · [`resolve` / `SandboxPath`](#resolve--sandboxpath)
  - [`Shell`](#shell) · [`CommandOutput`](#commandoutput) · the command list
  - [`EmbeddedExecutor`](#embeddedexecutor) · [`EmbeddedBackend`](#embeddedbackend) · [`EmbeddedMetadataStore`](#embeddedmetadata)
  - [`Snapshot`](#snapshot) · [`opfs`](#opfs)
  - [`segments`](#segments) · [`js`](#js)
  - [`vcs`](#vcs)
- [Host integration](#host-integration)
- [Testing](#testing)
- [Design decisions that are easy to get wrong](#design-decisions-that-are-easy-to-get-wrong)
- [File map](#file-map)

---

## Why it exists

The agent needs to touch files. Three of the four hosts cannot give it a process:

| Host | `fork`/`exec` | Why |
|---|---|---|
| Browser | ✗ | No process model at all |
| Android | ✗ | SELinux blocks child processes from an app |
| Android headless (`WorkManager`) | ✗ | No WebView, no JS engine, no shell |
| Desktop | ✓ | — |

`sandbox-local` is correct for desktop and unusable everywhere else. This crate is the same
capability expressed as Rust functions over a virtual filesystem, so it compiles and behaves
identically on all four.

---

## Quick start

```rust
use std::sync::Arc;

// `SandboxExecutor` must be in scope for `executor.run(...)` to resolve.
use sandbox_core::executor::SandboxExecutor as _;
use sandbox_embedded::{EmbeddedExecutor, SandboxFs, Shell};

let dir = tempfile::tempdir()?;

// 1. A filesystem. `CapFs` on native, `MemoryFs` on wasm — see "Host integration".
let fs: Arc<dyn SandboxFs> = Arc::new(sandbox_embedded::fs::CapFs::open(dir.path())?);

// 2. Run a command line. Synchronous by design.
let mut shell = Shell::new(fs.as_ref());
let output = shell.run("echo hello > notes.txt && cat notes.txt");
assert!(output.success());
assert_eq!(output.stdout, "hello\n");

// 3. Or go through the `SandboxExecutor` trait a host already knows.
let executor = EmbeddedExecutor::new(Arc::clone(&fs));
let out = executor
    .run(sandbox_core::executor::ExecRequest::new(["ls"]))
    .await?;
assert!(out.success());
```

`Shell` is synchronous on purpose — see [why](#the-filesystem-is-synchronous-and-stays-that-way).

---

## Features and what they cost

```toml
sandbox-embedded = { version = "0.2", default-features = false }
```

| Feature | Default | Default features off — wasm cost | Why it can be off |
|---|---|---|---|
| *(base)* | — | **82,565 bytes gzip** | The shell, the filesystem, the traits. |
| `js` | on | +1,817,416 | `boa_engine`. A browser build cannot afford it. |
| `jq` | on | +585,000 | The `jaq` stack. Second-largest item after `boa_engine`. |
| `vcs` | on | +51,728 | `gix-object`/`gix-hash`/`flate2`. Cheapest of the three. |

Sizes are measured on the real crate through EdApex's own `wasm-opt -Oz` pipeline, not estimated.
`has_code_runtime()` reports the `js` feature so a host publishes its capability from the build
rather than from a platform name.

**A build that omits a feature refuses the command rather than failing obscurely:**

```
$ jq .
jq is not available in this build (the `jq` feature is off)
```

---

## API reference

### `SandboxFs`

[`src/fs/mod.rs`](./src/fs/mod.rs) — the only filesystem the crate uses. Two implementations:
`CapFs` (native, via `cap-std`) and `MemoryFs` (wasm, the in-crate sorted tree).

```rust
pub trait SandboxFs: Send + Sync {
    fn read(&self, path: &SandboxPath) -> Result<Vec<u8>, SandboxError>;
    fn write(&self, path: &SandboxPath, contents: &[u8]) -> Result<(), SandboxError>;
    fn create_new(&self, path: &SandboxPath, contents: &[u8]) -> Result<(), SandboxError>;
    fn remove(&self, path: &SandboxPath) -> Result<(), SandboxError>;
    fn remove_dir_all(&self, path: &SandboxPath) -> Result<(), SandboxError>;
    fn create_dir_all(&self, path: &SandboxPath) -> Result<(), SandboxError>;
    fn list(&self, path: &SandboxPath) -> Result<Vec<DirEntry>, SandboxError>;
    fn exists(&self, path: &SandboxPath) -> bool;
    fn is_dir(&self, path: &SandboxPath) -> bool;
    fn rename(&self, from: &SandboxPath, to: &SandboxPath) -> Result<(), SandboxError>;
    fn copy(&self, from: &SandboxPath, to: &SandboxPath) -> Result<(), SandboxError>;
}
```

**`create_new` has no default, deliberately.** A default of `exists()`-then-`write()` is a
TOCTOU race ([CWE-367](https://cwe.mitre.org/data/definitions/367.html)): two concurrent creates
both pass the check and one silently overwrites the other. `CapFs` implements it with
`O_CREAT|O_EXCL` relative to a directory descriptor, which also refuses to follow a symlink in any
component. `MemoryFs` is single-writer under a Web Lock, so its check cannot interleave.

| Constructor | Target | Places the sandbox at |
|---|---|---|
| `CapFs::open(path)` | native | exactly `path` |
| `CapFs::open_in(data_dir)` | native | `<data_dir>/agent_workspace` — what a Tauri host should call |
| `MemoryFs::new()` | wasm | an empty in-memory tree |

`CapFs::WORKSPACE_DIR` is `"agent_workspace"`, defined once so a desktop host, an Android worker and
a headless task cannot each invent a different name.

`DirEntry` is `{ name, is_dir, size }`.

### `resolve` / `SandboxPath`

[`src/fs/mod.rs`](./src/fs/mod.rs) — **the only place a caller-supplied string becomes a path.**

```rust
pub fn resolve(cwd: &str, requested: &str) -> Result<SandboxPath, SandboxError>;
```

`SANDBOX_ROOT` is `"/workspace"`. Resolution normalises `.`, pops `..`, and **refuses**:

| Input | Result |
|---|---|
| `../x` from the root | `Err` — popping past the root is an escape, not a no-op |
| `/etc/passwd` | resolved inside the sandbox as `/workspace/etc/passwd` |
| `C:\windows` or a path containing `\` | `Err` |
| a path containing a NUL byte | `Err` |

`SandboxPath` holds non-empty segments with no `..`, so **holding one is proof the path stayed
inside**. `as_relative()` gives `notes/a.txt`; `as_virtual()` gives `/workspace/notes/a.txt`.

### `Shell`

[`src/dispatch/mod.rs`](./src/dispatch/mod.rs) — a command line, no process.

```rust
impl<'a> Shell<'a> {
    pub fn new(fs: &'a dyn SandboxFs) -> Self;
    pub fn with_cwd(fs: &'a dyn SandboxFs, cwd: impl Into<String>) -> Self;
    pub fn cwd(&self) -> &str;
    pub fn run(&mut self, line: &str) -> CommandOutput;
    pub fn resolve(&self, requested: &str) -> Result<SandboxPath, SandboxError>;
    pub fn supported() -> Vec<&'static str>;
}
```

`run` handles `|`, `&&`, `;`, `>`, `>>` and POSIX quoting. Quoting is quote-aware: a `|` inside
`'...'` is data, not a pipe.

```rust
shell.run("grep TODO src | head -n 5");        // pipeline
shell.run("echo start > log && echo ok >> log"); // chain and both redirects
```

**`cd` mutates the shell, never the process.** There is no `std::env::set_current_dir` anywhere in
the crate — a process-wide `chdir` would be shared by every concurrent session in a multi-threaded
host, which is a cross-session data leak.

#### The command list

30 programs in a full build: 27 base, plus `jq` (feature `jq`), plus `git` and `jj` (feature
`vcs`). `Shell::supported()` returns the real list and a test asserts every name in it is routed.

```
awk  basename  cat  cd  cp  cut  diff  dirname  echo  find  grep  head  ls  mkdir
mktemp  mv  printf  pwd  rm  sed  sort  tail  tee  touch  tr  uniq  wc
```

| Command | Supported | Refused, with a message naming the limitation |
|---|---|---|
| [`sed`](./src/commands/text/mod.rs) | `s/pattern/replacement/[gi]`, `-n`, `-i` | line addressing (`1d`, `/re/p`) |
| [`awk`](./src/commands/text/mod.rs) | `{print}`, `{print $1,$3}`, `-F`, `/re/` and `$N == "v"` guards | arithmetic, `BEGIN`/`END`, variables |
| [`tr`](./src/commands/text/mod.rs) | `a-z` ranges, two-set translate, `-d` | `[:alpha:]` classes, repetition |
| [`cut`](./src/commands/text/mod.rs) | `-d`+`-f`, `-c` ranges | `--complement`, `--output-delimiter` |
| [`grep`](./src/commands/text/mod.rs) | pattern, path, `--include`; truncates at 1000 columns | `-P`, `-r` beyond the default walk |
| [`find`](./src/commands/files.rs) | path + name substring | `-name` globs, `-exec`, `-type` |

Anything else is a typed error, never an empty success:

```
$ curl https://example.com
curl: command not available in the embedded sandbox (no process spawning on any host); run `help` for the list
```

**Why refusals matter:** an `awk` that silently prints nothing looks exactly like one that matched
nothing. Every unsupported form says so.

### `CommandOutput`

```rust
pub struct CommandOutput { pub stdout: String, pub stderr: String, pub status: i32 }
impl CommandOutput {
    pub fn ok(stdout: impl Into<String>) -> Self;
    pub fn fail(stderr: impl Into<String>) -> Self;
    pub fn success(&self) -> bool;  // status == 0
}
```

### `EmbeddedExecutor`

[`src/executor.rs`](./src/executor.rs) — implements `sandbox_core::executor::SandboxExecutor`, the
trait `infinity-host`'s `HostCtx` is parameterised over and the one the fork's Android archetype
demonstrates with `ProcessSandboxExecutor`. **This is the seam most hosts want.**

```rust
impl EmbeddedExecutor {
    pub fn new(fs: Arc<dyn SandboxFs>) -> Self;
    pub fn shell(&self) -> Shell<'_>;
    pub fn fs(&self) -> &Arc<dyn SandboxFs>;
    pub fn read_segments(&self, path: &str) -> Result<Vec<DisplaySegment>, SandboxError>;
    pub fn write_segments(&self, path: &str, contents: &[u8])
        -> Result<Vec<DisplaySegment>, SandboxError>;
}

#[async_trait] // `?Send` on wasm
impl SandboxExecutor for EmbeddedExecutor { /* run, read_file, write_file */ }
```

`run` takes an `ExecRequest` whose `argv` is already split ("no shell wrapping"), re-quotes it with
`shell_words::quote` so the round trip is lossless, and dispatches. `read_segments` and
`write_segments` produce `DisplaySegment::{Text, Image, Diff}` — the producer half of what a UI
renders.

`stdin` and `env` are **refused**, not ignored: the dispatcher has no stream and no environment, and
returning empty output would look like an empty file.

### `EmbeddedBackend`

[`src/backend.rs`](./src/backend.rs) — implements `sandbox_core::sandbox::SandboxBackend`, the trait
the RAP HTTP server drives. Parity of contract with `sandbox-local`, different mechanism.

```rust
let backend = EmbeddedBackend::new(Arc::clone(&fs));
```

Capability predicates answer what this backend can and cannot do. Each exists because a route has to
branch on a fact, and each is a statement rather than a guess:

| Predicate | Here | Effect |
|---|---|---|
| `supports_spawn()` | `false` | `execute_command` is refused up front, with a reason |
| `publishes_on_push()` | `false` | a write route skips the push instead of failing a successful edit |
| `requires_host_directory()` | `false` | the symlink canonicalisation is skipped; `fs::resolve` already refuses escapes |
| `requires_ripgrep()` | `false` | `grep` uses the shell's own, so `rg` need not be installed |

It overrides `read_file`, `write_file`, `create_file`, `file_exists` and `grep` so the RAP file
tools work without a host directory. `push_sandbox` returns an error rather than `Ok(())` — a caller
that asked to publish must not believe it did.

### `EmbeddedMetadataStore`

[`src/metadata.rs`](./src/metadata.rs) — `sandbox_core::metadata::MetadataStore` over `SandboxFs`.

```rust
let store = EmbeddedMetadataStore::new(Arc::clone(&fs));
```

Writes `.infinity/metadata/{group_id}.json` in the same `RepoState` shape `sandbox-local`'s
`FileMetadataStore` uses, so either backend can read the other's state.

### `Snapshot`

[`src/snapshot/`](./src/snapshot/) — the browser's working copy lives in memory and is lost when the
worker stops. This is the portable half of persisting it.

```rust
impl Snapshot {
    pub fn capture(fs: &dyn SandboxFs) -> Result<Self, SandboxError>;
    pub fn capture_with_limits(fs: &dyn SandboxFs, limits: SnapshotLimits) -> Result<Self, SandboxError>;
    pub fn encode(&self) -> Result<Vec<u8>, SandboxError>;
    pub fn decode(bytes: &[u8]) -> Result<Self, SandboxError>;
    pub fn len(&self) -> usize;
    pub fn directory_len(&self) -> usize;
    pub fn is_empty(&self) -> bool;
}
```

`SnapshotStream` emits bounded chunks from a live filesystem without materialising the tree, and
`SnapshotDecoder` accepts those chunks incrementally. The `EDSNAP2` format is a versioned,
length-prefixed stream with per-file CRC32 values, an archive CRC32, explicit file and empty-directory
records, and configured count/depth/path/file/total/chunk limits. Legacy `EDSNAP1` archives remain
readable. Truncated, trailing, duplicate-path, traversal, and corrupt buffers are refused.
Capture holds a per-workspace read lease across the walk, while mutations take the write lease.

### `opfs`

[`src/opfs.rs`](./src/opfs.rs) — the only asynchronous part of persistence.

```rust
pub const SNAPSHOT_FILE: &str = "sandbox-v1.snap";
pub async fn read() -> Result<Option<Snapshot>, SandboxError>;
pub async fn read_workspace_with_limits(workspace: &str, limits: SnapshotLimits)
    -> Result<Option<Snapshot>, SandboxError>;
pub async fn write(snapshot: &Snapshot) -> Result<(), SandboxError>;
pub async fn write_incremental_workspace(workspace: &str, fs: &MemoryFs, limits: SnapshotLimits)
    -> Result<IncrementalCommit, SandboxError>;
pub async fn clear_workspace(workspace: &str) -> Result<(), SandboxError>;
pub async fn with_workspace_lock<T, F>(workspace: &str, operation: F) -> Result<T, SandboxError>;
pub async fn storage_health() -> Result<StorageHealth, SandboxError>;
pub async fn request_persistence() -> Result<bool, SandboxError>;
```

`wasm` reads and writes through `navigator.storage.getDirectory()`. Workspaces are validated and
physically namespaced under `sandbox-v2/workspaces/<id>`; the unnamespaced API retains the historical
default layout for migration. Incremental commits reuse content-addressed blobs, publish the manifest
last, and run under application Web Locks. File writers request exclusive mode. The previous manifest
is retained as a fallback until the next successful commit rotates it, and its blobs are retained for
the same generation. A quota failure returns `SandboxError::StorageQuota` and leaves the prior
readable generation intact; partial new blobs are removed.

`storage_health()` exposes the origin's approximate `usage`/`quota` and `persisted` state.
`request_persistence()` asks for best-effort persistent storage and returns a typed error where the
host does not expose the API. **A native build returns a typed error for all OPFS operations** — a
desktop host has a real filesystem, and a silent `Ok(())` would hide a wiring mistake.

`read()` returns `None` when nothing has been written yet, because a first run must not look like a
failure. Non-`NotFound` DOM/cast/removal failures propagate.

### `segments`

[`src/segments.rs`](./src/segments.rs) — what a caller renders, rather than what a tool returns.

```rust
pub fn diff(path: &str, before: &str, after: &str) -> Option<DisplaySegment>;
pub fn read_segments(path: &str, bytes: &[u8]) -> Vec<DisplaySegment>;
pub fn render_file(fs: &dyn SandboxFs, path: &SandboxPath)
    -> Result<Vec<DisplaySegment>, SandboxError>;
pub fn base64(bytes: &[u8]) -> String;

pub enum ImageKind { Png, Jpeg, Gif, WebP }
impl ImageKind {
    pub fn detect(bytes: &[u8]) -> Option<Self>;
    pub fn media_type(self) -> &'static str;
}
```

Images are detected by **magic bytes, never extension** — a `.txt` holding a PNG is a PNG. `diff`
returns `None` for an unchanged file rather than an empty patch.

`base64` is twenty lines here rather than a dependency: one crate for that would be the wrong trade
in a crate measured against a byte budget.

### `js`

[`src/js.rs`](./src/js.rs) — feature `js`. Model-written JavaScript over the same sandbox.

```rust
pub struct RuntimeLimits { pub max_loop_iterations: u64, pub max_recursion_depth: usize }
pub struct ScriptOutput { pub value: String, pub transcript: String }

pub fn execute(fs: Arc<dyn SandboxFs>, cwd: &str, source: &str, limits: RuntimeLimits)
    -> Result<ScriptOutput, SandboxError>;
```

The whole contract is the injected globals — a script can touch nothing else:

| Global | Effect |
|---|---|
| `fs.read(path)` | returns text |
| `fs.write(path, contents)` | writes |
| `fs.ls(path)` | returns an array of names |
| `shell.exec(line)` | runs the dispatcher; throws on failure |

Every call resolves through [`resolve`](#resolve--sandboxpath), so an untrusted script cannot address
anything outside the sandbox. `RuntimeLimits` is what makes `while (true) {}` terminate rather than
stall a worker — a test asserts exactly that.

The contract is deliberately **cooperative trusted code**, published as
`CODE_RUNTIME_ISOLATION = "cooperative-trusted-code"`. Boa has loop/recursion/stack limits but no
per-context heap quota or forced cancellation. A host that must run hostile code needs a separately
supervised worker/process, and must not describe this runtime as a memory sandbox.

### `vcs`

[`src/vcs/`](./src/vcs/) — feature `vcs`. **Real git**, not a lookalike.

```rust
pub use objects::{GIT_DIR, ObjectStore, TreeEntry};
pub use commit::{Signature, write_commit, write_tree_for};
pub use commands::{JjState, JjStore, git, jj};

impl<'a> ObjectStore<'a> {
    pub fn open(fs: &'a dyn SandboxFs, root: &SandboxPath) -> Result<Self, SandboxError>;
    pub fn init(fs: &'a dyn SandboxFs, root: &SandboxPath) -> Result<Self, SandboxError>;
    pub fn is_initialised(&self) -> bool;
    pub fn write_blob(&self, data: &[u8]) -> Result<ObjectId, SandboxError>;
    pub fn write_tree(&self, entries: Vec<TreeEntry>) -> Result<ObjectId, SandboxError>;
    pub fn write_object<T: WriteTo>(&self, object: &T) -> Result<ObjectId, SandboxError>;
    pub fn read_object(&self, id: ObjectId) -> Result<Vec<u8>, SandboxError>;
    pub fn set_ref(&self, name: &str, id: ObjectId) -> Result<(), SandboxError>;
    pub fn get_ref(&self, name: &str) -> Result<Option<ObjectId>, SandboxError>;
    pub fn head_ref(&self) -> Result<Option<String>, SandboxError>;
    pub fn head_commit(&self) -> Result<Option<ObjectId>, SandboxError>;
}
```

| Path | Holds |
|---|---|
| `.git/objects/xx/yyyy…` | `zlib("<type> <len>\0" + body)`, named by its SHA-1 |
| `.git/index` | Git index v2: staged object ids, modes, sizes, name flags and SHA-1 trailer |
| `.git/refs/heads/<name>` | a hex commit id |
| `.git/HEAD` | `ref: refs/heads/main` |
| `.jj/sandbox-v1.json` | change ids, bookmarks, a bounded op log |

`git add` writes the staged blob and records its object id in `.git/index`; `git commit` builds the
tree from those staged ids, so later working-copy edits do not enter the commit. The old private JSON
index is migrated on first use.

**The interop claim is tested, not asserted.** `real_git_reads_what_the_object_store_wrote` builds a
repository through this API, then runs the actual `git` binary against it and asserts it prints the
commit message. `git_commits_only_staged_paths` runs `git status --short` against the sandbox index
and verifies the exact staged/unstaged states; `git_commits_the_staged_blob_not_later_edits` verifies the
committed blob rather than the working copy. A blob of `hello\n` hashes to `ce013625…464a`, git's
published constant.

Commands:

```
git: init  status  add  commit  log  diff
jj:  init  st  diff  describe  log  new  bookmark  undo
```

**What `jj` is not:** `jj-lib` is `std::fs`-coupled and far too heavy for a browser, so this models
the part people use — a change id that survives `describe`, a bounded op log, bookmarks. It is not a
jujutsu implementation. **What git is not:** `checkout`, `push`, `rebase`, `merge` and `branch` are
absent, and `diff` reports untracked files rather than a tree diff. Everything absent returns a
typed error naming what is supported.

---

## Host integration

### Browser (WASM)

`infinity-wasm` exports the browser host directly:

```rust
let sandbox = infinity_wasm::BrowserSandbox::open("workspace-id".to_owned()).await?;
let output = sandbox.run_command("echo hello > note.txt; cat note.txt".to_owned())?;
sandbox.write_file("note.txt".to_owned(), b"updated".to_vec()).await?;
sandbox.persist().await?; // manifest-last incremental OPFS commit
```

`BrowserSandbox` restores a namespaced workspace, roots the embedded executor at that workspace,
routes create/read/write/grep/diff through `EmbeddedBackend`, publishes data-derived capabilities,
and exposes `persist`/`clear`. Build `infinity-wasm` with `sandbox-embedded` default features off;
`execute_code` returns a typed error when its build omits JavaScript, and `jq` likewise names the
missing feature.

### Desktop / Android (Tauri)

```rust
let data_dir = app.path().app_local_data_dir()?;
let fs: Arc<dyn SandboxFs> = Arc::new(CapFs::open_in(data_dir)?);
let backend = EmbeddedBackend::new(Arc::clone(&fs));
let metadata = EmbeddedMetadataStore::new(Arc::clone(&fs));
let (router, tracker) = sandbox_core::server::build_router(
    backend, metadata, callback_client, false, None,
);
```

The directory is `<local data>/agent_workspace`. Isolation comes from the `cap-std` descriptor: a
relative path cannot address anything outside it, so `..` is refused by the OS and not only by a
string check.

---

## Testing

```bash
cargo test  -p sandbox-embedded                          # 158 unit tests + integration suites
cargo test  -p sandbox-embedded --no-default-features    # the browser build, 126 unit tests
cargo clippy -p sandbox-embedded --all-targets -- -D warnings
cargo check -p sandbox-embedded --target wasm32-unknown-unknown --no-default-features
cargo check -p sandbox-embedded --target aarch64-linux-android --lib
crates/sandbox-embedded/examples/api_scenarios/scripts/run-desktop.bash
SANDBOX_API_WASM_MODE=matrix \
  crates/sandbox-embedded/examples/api_scenarios/scripts/run-wasm.bash
```

The browser matrix runs the full suite in Chromium and Firefox, the non-OPFS core in WebKit builds
without `StorageManager`, and two-page Web Lock contention in all three. Chromium additionally
proves quota failure preservation through the DevTools quota override. Set
`SANDBOX_ANDROID_SERIAL=<serial>` with `run-android.bash <serial>` for the physical-device leg.

`tests/parity.rs` drives the real RAP HTTP server — the same protocol
[`sandbox-local`'s suite](../sandbox-local/tests) uses — so the assertions are about the contract
rather than a private one. Two of its tests are worth knowing about:

- **`concurrent_creates_cannot_both_win`** runs two real threads behind a barrier. It was verified
  by reverting `CapFs` to check-then-write: the test then failed with `got 2: [Ok(()), Ok(())]`. A
  test that cannot fail is not a test.
- **`real_git_reads_what_the_object_store_wrote`** shells out to `git`, so a wrong zlib stream or
  ref layout fails here rather than on someone's machine.

`tests/harness/mod.rs` seeds a `RepoState` with `SandboxMode::Direct`. Direct mode prompts before a
write, which a test has nobody to answer, so the harness pre-sets `write_orig_granted` — the state a
person's "always allow" produces.

---

## Design decisions that are easy to get wrong

**The filesystem is synchronous, and stays that way.** `SandboxFs` has no `async fn`. The shell runs
inside one turn slice and every backend can serve a synchronous call; making the trait async to suit
OPFS would push `?Send` and `.await` through every command. Persistence is therefore split: `snapshot`
captures synchronously, `MemoryFs::restore` ingests synchronously, and `opfs` moves the bytes
asynchronously.

**`cd` is virtual.** No `std::env::set_current_dir` anywhere. A process-wide `chdir` is shared by
every concurrent session in a multi-threaded host.

**Nothing spawns a process.** Enforced by construction: `sandbox-core` gates `spawn_command` behind
`feature = "native"`, and this crate consumes `sandbox-core` with `default-features = false`.

**`create_new` has no default.** A default would be the racy version. See [`SandboxFs`](#sandboxfs).

**A refusal beats a silent no-op.** `stdin`, `env`, an unsupported `sed` script, a missing `jq`
feature, an absent `git` subcommand — all return an error that names the cause. Empty output that
looks like success is the failure mode this crate is built to avoid.

---

## File map

| File | Lines | Holds |
|---|---|---|
| [`src/lib.rs`](./src/lib.rs) | 100 | wiring, re-exports, backend and isolation capabilities |
| [`src/fs/mod.rs`](./src/fs/mod.rs) | 717 | `SandboxFs`, `resolve`, `SandboxPath`, `CapFs` |
| [`src/fs/wasm.rs`](./src/fs/wasm.rs) | 461 | `MemoryFs`, dirty tracking, staged restore |
| [`src/dispatch/mod.rs`](./src/dispatch/mod.rs) | 467 | `Shell`, `CommandOutput`, pipeline and redirect |
| [`src/dispatch/parse.rs`](./src/dispatch/parse.rs) | 380 | quote/escape-aware splitting, option and redirect parsing |
| [`src/dispatch/commands.rs`](./src/dispatch/commands.rs) | 758 | the command table and `supported()` |
| [`src/commands/files.rs`](./src/commands/files.rs) | 337 | `ls cat find mkdir rm cp mv touch basename dirname mktemp diff` |
| [`src/commands/text/mod.rs`](./src/commands/text/mod.rs) | 692 | `grep head tail wc sort uniq cut tr sed printf awk jq` |
| [`src/commands/text/transforms.rs`](./src/commands/text/transforms.rs) | 162 | tests for the transforms above |
| [`src/executor.rs`](./src/executor.rs) | 377 | `SandboxExecutor`, `read_segments`, `write_segments` |
| [`src/backend.rs`](./src/backend.rs) | 442 | `SandboxBackend` and its capability predicates |
| [`src/metadata.rs`](./src/metadata.rs) | 207 | `MetadataStore` over `SandboxFs` |
| [`src/limits.rs`](./src/limits.rs) | 18 | shell/script resource budgets |
| [`src/snapshot/mod.rs`](./src/snapshot/mod.rs) | 365 | snapshot model, limits, bounded capture |
| [`src/snapshot/codec.rs`](./src/snapshot/codec.rs) | 904 | v2 streaming codec, CRC, incremental decoder |
| [`src/opfs.rs`](./src/opfs.rs) | 1228 | async transport, health/quota, namespaces, Web Locks, incremental commits |
| [`src/segments.rs`](./src/segments.rs) | 206 | `DisplaySegment` producers, base64, image/binary detection |
| [`src/js.rs`](./src/js.rs) | 461 | `boa_engine`, cooperative `RuntimeLimits`, host globals |
| [`src/vcs/objects.rs`](./src/vcs/objects.rs) | 394 | loose objects, validated refs, trees |
| [`src/vcs/commit.rs`](./src/vcs/commit.rs) | 248 | tree walk, staged-id trees, commit object |
| [`src/vcs/commands.rs`](./src/vcs/commands.rs) | 1282 | Git index v2, staging, commits and jj views |
| [`tests/parity.rs`](./tests/parity.rs) | 454 | the contract, driven through RAP and real `git` |
| [`tests/harness/mod.rs`](./tests/harness/mod.rs) | 314 | owned server, callback channel, fixture |
| [`PARITY.md`](./PARITY.md) | 306 | contract-by-contract comparison with `sandbox-local` |

The four largest modules are the OPFS transport, snapshot codec, VCS command table, and command
router; each is grouped by responsibility rather than split into artificial files.

---

## Related

- [`sandbox-core`](../sandbox-core/src/lib.rs) — the traits this implements and the RAP server.
- [`sandbox-local`](../sandbox-local/src/backend.rs) — the process-spawning sibling.
- [`sandbox-remote`](../sandbox-remote/src/lib.rs) — the remote-EFS sibling.
- `infinity-agent-core` — the agent loop that registers these tools.
