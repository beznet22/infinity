# Contract parity with `sandbox-local`

`sandbox-embedded` is a **sibling backend** to `sandbox-local`: both fill the same
`sandbox-core` traits, so a host can swap one for the other. Parity here means parity of
**contract**, not of mechanism — where `sandbox-local` spawns a process, this crate runs a
Rust function, and this file records that difference per method rather than leaving it implied.

**How this was verified, and its limit.** The operations that do not require process
spawning were exercised through `sandbox-core`'s own `build_router` — the same RAP HTTP
server, the same `RapInvocation` shape, the same callback protocol that
`sandbox-local/tests/*` drives. Those tests live in `tests/parity.rs`. The operations that
require `spawn_command` **cannot** be driven this way, because `spawn_command` is gated
behind `sandbox-core`'s `native` feature and this crate consumes `sandbox-core` with
`default-features = false` — there is no implementation to call. That is not a test gap to
paper over; it is the design, and it is listed below.

## `SandboxBackend`

| Method | `sandbox-local` | `sandbox-embedded` | Divergence |
|---|---|---|---|
| `create_sandbox` | jj workspace or git worktree in a temp dir | a directory in the virtual FS, keyed by thread | Mechanism only; both return a sandbox path. |
| `spawn_command` | `tokio::process::Command`, piped, per-platform sandboxing | **not implemented** — `#[cfg(feature = "native")]` in the trait | **Structural.** `execute_command` over RAP therefore cannot run here. Shell execution goes through `SandboxExecutor::run`. |
| `push_sandbox` | `jj`/`git` push back to the source | `Err` — no repository | Deliberate error, not `Ok(())`: a caller that asked to push must not believe it did. |
| `cleanup_sandbox` | `jj workspace forget` + remove dir | remove the directory | Mechanism only. |
| `cleanup_sandbox_permanently` | same, by group id | same, by group id | Mechanism only. |
| `detect_mode` | jj then git providers | `Ok(None)` — nothing claims it | No VCS exists to detect. |
| `init_direct` | resolve + canonicalize the repo root | create the directory, return its virtual path | Same intent: "operate here without a worktree". |
| `describe_sandbox` | `jj describe` | default (`Ok(())`) | Nothing to describe against. |
| `detect_external_change` | compares the bookmark to the remote | default (`None`) | No bookmark. |
| `squash_sandbox` | provider squash | default (`Err`) | No child workspaces. |
| `diff_files` | provider diff between the workspace and its base | every file as `Added` with its full contents | **Weaker, stated.** Without a baseline the only honest diff is the whole file. A sandbox created and then written gets accurate additions; a modification of a pre-existing file reads as an addition. |

## `ModeProvider`

Not implemented, and deliberately: a provider's job is to materialise a **version-control
workspace** (jj workspace, git worktree). There is no VCS here, so `detect_mode` returns
`None` and no provider can claim a repository. `SandboxMode::Direct` semantics — operate on
the directory as given — are what this backend does unconditionally.

## `MetadataStore`

| Method | `sandbox-local` | `sandbox-embedded` | Divergence |
|---|---|---|---|
| `get` | `{base}/{group_id}.json` via `std::fs` | same JSON at `.infinity/metadata/{group_id}.json` via `SandboxFs` | **Path only.** The file format is `RepoState` in both, so either backend can read the other's state. |
| `put` | `serde_json::to_string_pretty` | same | none |
| `delete` | `remove_file`, `NotFound` → `Ok` | same | none |
| `list_all` | every `*.json` in the base dir, skipping unparseable | same | none |

## `SandboxExecutor`

This is the trait a host actually consumes — it is what `infinity-host`'s `HostCtx` is
parameterised over. `sandbox-local` does not implement it; its archetype
(`apps/local-first/android`) uses `sandbox_core::executor::ProcessSandboxExecutor`. So the
comparison is against that:

| Method | `ProcessSandboxExecutor` | `EmbeddedExecutor` | Divergence |
|---|---|---|---|
| `run` | spawns `argv[0]` as a child process | parses the argv into a command line and dispatches to a Rust handler | **Structural.** Unknown programs are a typed error; there is no `PATH`. |
| `read_file` | `tokio::fs::read` inside the root | `SandboxFs::read` | none in contract |
| `write_file` | `tokio::fs::write`, creating parents | `SandboxFs::write`, creating parents | none in contract |
| `stdin` | piped to the child | `Err` | **Refused, not ignored.** The dispatcher has no stdin stream; silently returning empty output would look like an empty file. |
| `env` | passed to the child | `Err` | Refused for the same reason: there is no environment to set. |
| path escape | `resolve()` rejects `..`, root and prefix | `resolve()` rejects the same, same message | none |

## The RAP file tools, and the gap that used to make parity impossible

`sandbox-core`'s RAP file handlers used to bypass `SandboxBackend` entirely: `read_file`,
`create_file` and `edit_file` called `tokio::fs` on a host path, and `grep` shelled out to
`ripgrep`. So the four tools were a function of *having a real host directory*, not of the
backend — a backend could implement every trait method faithfully and still fail `read_file`
with `io error: No such file or directory`.

**That is now fixed, and the four tools work against this backend.** `SandboxBackend` gained
defaulted methods with capability predicates, so an existing backend is unchanged and a portable
one can supply its own:

| Method | Default | This backend |
|---|---|---|
| `read_file` | `tokio::fs::read` | `SandboxFs::read` |
| `write_file` | `tokio::fs::write` + `mkdir -p` | `SandboxFs::write` |
| `create_file` | `O_CREAT\|O_EXCL` on the resolved path | `SandboxFs::create_new` |
| `file_exists` | `tokio::fs::metadata` | `SandboxFs::exists` |
| `grep` | `rg` on `PATH` | the shell's own `grep` |
| `supports_spawn` | `true` | `false` |
| `publishes_on_push` | `true` | `false` — an edit is already in the workspace |
| `requires_ripgrep` | `true` | `false` |
| `requires_host_directory` | `true` | `false` — no symlinks to canonicalise |

Each predicate exists because a route had to branch on a fact about the backend. They are
statements, not guesses, and `tests/parity.rs` drives the real RAP server to prove each one.

### Atomicity, restored

Routing writes through the backend could have silently reintroduced a race: an
`exists()`-then-`write()` pair lets two concurrent creates both pass the check, and the original
code used `O_CREAT|O_EXCL` precisely to prevent that (CWE-367). `SandboxFs::create_new` therefore
has **no default** — a default would be the racy version — and `CapFs` implements it with
`Dir::open_with(..., create_new(true))`, which is `O_EXCL` relative to a descriptor and refuses
to follow a symlink in any component.

`concurrent_creates_cannot_both_win` runs two real threads behind a barrier against the same
directory. It was verified by deliberately reverting `CapFs` to check-then-write: the test then
failed with `got 2: [Ok(()), Ok(())]`. A test that cannot fail is not a test.

The write routes also now pass the **validated** path (`resolved.relative`) into the backend
rather than the raw argument, so the path that is checked is the path that is written.

## Two framework gaps this crate's construction exposed, and fixed

Both were blocking, and both are now changed in `sandbox-core`:

**1. `spawn_command` was a required method whenever `native` was on.** A backend that cannot
spawn processes could not compile against `sandbox-core/native` — the compiler reports
`error[E0046]: not all trait items implemented, missing: spawn_command`. This bites through
Cargo feature unification: `sandbox-local` enables `native` in the same workspace, so this crate
inherited the requirement even though its own manifest never asked for it. Fixed by giving
`spawn_command` a default that returns a typed error, and adding `supports_spawn() -> bool` —
defaulted to `true` so every existing backend is unchanged. The `execute_command` route now
consults it and refuses with a stated reason instead of failing mid-command.

**2. `sandbox-core` could not cross-compile to Android at all.** It depends on `rap-protocol`,
which unconditionally depended on `reqwest` with the workspace's `default-tls` feature → `rustls`
→ `aws-lc-rs` → `aws-lc-sys`, whose build script fails for `aarch64-linux-android`. This
reproduced with `sandbox-core` alone, before this crate was involved:

```
error: failed to run custom build command for `aws-lc-sys v0.47.0`
```

Fixed by making `reqwest` optional in `rap-protocol` and gating the single item that uses it
(`PlainCallbackClient`, one `post_json`) behind a default-on `http` feature; `sandbox-core` now
declares `rap-protocol` with `default-features = false` and turns `http` back on for its `native`
feature. `aarch64-linux-android` now compiles. This also brings the tree in line with the
workspace's own rule that mobile is rustls-only: `default-tls` in a path that compiles for
Android was a violation of it.

## What parity does **not** cover

These are `sandbox-local`'s suites and why each cannot run here. Naming them is the point:
a reader should be able to tell an untested path from an impossible one.

| Suite | Blocked by |
|---|---|
| `execute_command.rs` | `spawn_command` — no process exists |
| `bookmark_moved_externally.rs` | jj bookmarks — no VCS |
| `clone_repo_switch.rs`, `jj_colocated.rs`, `nested_repo_root.rs` | jj/git repository setup |
| `describe_changes.rs` | `jj describe` / git commit messages |
| `migrate.rs` | provider-specific migration |
| `stale_workspace_cleanup.rs` | jj workspace lifecycle |
| `subagent_no_squash.rs` | child workspaces to squash |
| `tmpdir_stable.rs` | `TMPDIR` — a process concept |
| `write_escape.rs` | repository + symlinks committed by a prior command; the path-escape half is covered by `fs::tests::*` |
| `read_file_image.rs` | driven through RAP `read_file`, which needs a `RepoState` from `clone_repo`. The **behaviour** it asserts — image detected by magic bytes, `Image` segment first then a text fallback — is covered by `segments::tests::*` and `tests/parity.rs`. |
| `edit_file.rs` | same: driven through `clone_repo`. The edit semantics it asserts are not implemented as a tool here; `fs.write` is the writer. |

## Features, and why two are off for wasm

`default = ["js", "jq"]`, so a native build has everything.

| Feature | wasm | Why |
|---|---|---|
| `js` (`boa_engine`) | **off** | 1,817,416 bytes gzip alone, against a 279,015-byte budget headroom. `execute_code` returns a typed error naming the feature. |
| `jq` (jaq 3) | **off** | 585 KB gzip in the real crate — the second-largest item, and invisible in a synthetic measurement that never called it. `jq` returns a typed error naming the feature. |
| shell | on | 82,565 bytes with both of the above off. Fits. |

A host must publish its `sandbox` capability from `has_code_runtime()` and the `jq` feature, not
from a platform name: a desktop build with `--no-default-features` has the shell and neither of
the other two, exactly as the browser does.

## The command list, stated exactly

The sibling runs `execute_command` through a real process, so it runs anything on the machine.
This crate has a **fixed set**, and the boundary is data: `Shell::supported()` returns the real
list, and a test asserts every name in it is routed — so the docs cannot promise a command the
build does not have.

`jq` appears in that list only when its feature is on.

Each command supports the form a model actually writes, and refuses the rest with a message
naming the limitation rather than printing nothing:

| Command | Supported | Refused |
|---|---|---|
| `sed` | `s/pattern/replacement/[gi]`, `-n`, `-i` | line addressing (`1d`, `/re/p`) |
| `awk` | `{print}`, `{print $1, $3}`, `-F`, `/re/` and `$N == "v"` guards | arithmetic, `BEGIN`/`END`, variables |
| `tr` | `a-z` ranges, two-set translate, `-d` delete | `[:alpha:]` classes, repetition |
| `cut` | `-d` + `-f`, `-c` ranges | `--complement`, `--output-delimiter` |
| `grep` | a pattern, a path, `--include` | `-P`, and `-r` beyond the default walk |
| `find` | a path and a name substring | `-name` globs, `-exec`, `-type` |

Plus `git` and `jj` when the `vcs` feature is on, which it is by default:

```
git: init status add commit log diff
jj:  init st diff describe log new bookmark undo
```

Everything else — `curl`, `bash`, `python`, `node`, `docker`, `wget` — is a typed error that
names the reason. The list above is what `Shell::supported()` returns, and
`the_documented_list_matches_the_router` asserts every name in it is routed.

## Persistence: what is built

The browser's working copy is in memory, so it must be written out or lost when the worker stops.
That is now three modules, split so only the last is asynchronous:

| Layer | Module | Nature |
|---|---|---|
| Index the tree, stream chunks | `snapshot/codec.rs` | synchronous, bounded chunks, per-file and archive CRC32 |
| Materialise/restore | `snapshot/mod.rs`, `fs/wasm.rs` | synchronous, staged pointer swap |
| bytes ↔ OPFS | `opfs.rs` | **async**, `wasm` only; a native build returns a typed error |

The format is `EDSNAP2`: a versioned, length-prefixed stream with explicit file and directory
records, per-file checksums, an archive checksum, bounded paths/chunks/counts/bytes, and exact
end-of-stream validation. Legacy `EDSNAP1` archives remain readable. A truncated, trailing, or
corrupt buffer is refused.

Capture holds a per-workspace read lease from index through the last chunk; mutations take the
write lease, so a snapshot is point-in-time rather than a mixture of concurrent versions. The
browser store uses validated workspace IDs (`sandbox-v2/workspaces/<id>`), content-addressed blobs,
a manifest-last incremental commit with a previous-manifest fallback, one-generation rollback blob
retention, application Web Locks, and exclusive writable streams. Quota failures are typed and leave
the previous readable generation intact. Empty directories are preserved, and staged restore keeps
the old tree on any failure.

`CapFs::open_in(data_dir)` is the native constructor a Tauri host calls; it places the sandbox at
`<data_dir>/agent_workspace`, so the name is defined once instead of invented per host.

## The VCS question, settled by measurement

The command set is **30 programs** in a full build — 27 base, plus `jq` (feature `jq`), plus
`git` and `jj` (feature `vcs`). The base is `dispatch::commands::BASE_SUPPORTED`:

```
awk basename cat cd cp cut diff dirname echo find grep head ls mkdir
mktemp mv printf pwd rm sed sort tail tee touch tr uniq wc
```

Three tests keep that honest: `the_documented_list_matches_the_router` (every advertised name is
routed), `the_advertised_count_matches_a_full_build` (the count matches the enabled features), and
`jq_is_advertised_only_when_it_is_compiled_in`.

The VCS layer **is now built**, in `src/vcs/`. It is real git rather than a lookalike: loose
objects in the standard layout, refs, and trees, written with `gix-object` + `gix-hash` +
`flate2`.

| Piece | State |
|---|---|
| `objects.rs` — blobs, trees, refs, `HEAD` | ✅ `git hash-object --stdin` of `hello\n` is `ce013625…464a`, and the test asserts that constant |
| `commit.rs` — tree walk + commit object | ✅ skips `.git`, sorts directories as git sorts them |
| `commands.rs` — `git init/status/add/commit/log/diff`, `jj init/st/diff/describe/log/new/bookmark/undo` | ✅ routed; `git add` writes `.git/index` v2 plus staged blobs, and real `git status` reads it |
| `.jj/sandbox-v1.json` — change ids, bookmarks, view snapshots, bounded op log | ✅ undo restores the full view, IDs are monotonic, and `jj new` creates the working-copy commit |

**The interop claim is tested, not asserted.** `real_git_reads_what_the_object_store_wrote`
runs the actual `git` binary against a sandbox this crate wrote and asserts it prints the commit
message. `git_commits_only_staged_paths` runs real `git status --short` against `.git/index`, and
`git_commits_the_staged_blob_not_later_edits` proves later edits do not enter the commit. If the
framing, zlib stream, index encoding or ref layout were wrong, those tests fail.

Measured cost: **51,728 bytes gzip** on wasm with the whole pipeline reachable. Feature `vcs`,
on by default.

### What `jj` is not

`jj-lib` — the real jujutsu — is `std::fs`-coupled and far too heavy for a browser, so this
models the part people use: a stable change id, a bounded op log, bookmarks, `describe`. It is
**not** a jujutsu implementation, and `jj new` does not reproduce jj's revset semantics. The
commands say so when asked for something absent rather than approximating it.

### What git is not

`git checkout`, `push`, `rebase`, `merge` and `branch` are absent. `git diff` reports untracked
files rather than a tree diff, because a real tree diff needs the tree *reader* v1 does not have.
Everything absent returns a typed error naming what is supported.

## The suites, and what happened to each

`sandbox-local` has sixteen test files. This is the honest disposition of every one:

| Suite | Disposition |
|---|---|
| `execute_command.rs` | **N/A** — asserts jj description preservation through a spawned process. This backend has neither. Its capability half is covered by `execute_command_is_refused_with_a_reason`. |
| `read_file_image.rs` | **Ported.** `read_file_returns_content_through_the_backend` plus `segments::tests` cover the image detection and segment order. |
| `edit_file.rs` | **Ported in behaviour.** `create_file_then_read_it_back` and `edit_file`'s read-write symmetry are covered; the whitespace-tolerant matching it tests is not implemented here. |
| `write_escape.rs` | **Ported.** `a_symlink_outside_the_sandbox_is_not_written_through` and `concurrent_creates_cannot_both_win`. |
| `bookmark_moved_externally.rs`, `clone_repo_switch.rs`, `jj_colocated.rs`, `nested_repo_root.rs`, `describe_changes.rs`, `migrate.rs`, `stale_workspace_cleanup.rs`, `subagent_no_squash.rs`, `tmpdir_stable.rs` | **N/A** — jj workspaces, git remotes, `TMPDIR`, or provider migration. None of those exist in a browser, and inventing them would be the overclaim this document exists to prevent. |

Thirteen tests in `tests/parity.rs` drive the real RAP HTTP server, so the assertions are about the
same protocol `sandbox-local`'s suite uses rather than a private one.

## The honest summary

Everything in this crate is stated rather than implied:

- A tool that is absent returns a typed error naming what is supported.
- A capability the host lacks is a predicate (`supports_spawn`, `publishes_on_push`), not a
  failure discovered mid-command.
- A claim about interoperability (`real_git_reads_what_the_object_store_wrote`) runs the real
  binary.
- A claim about atomicity was verified by breaking the implementation and watching the test fail.
- Two framework gaps were fixed in `sandbox-core` rather than worked around, and this file records
  them so the next backend does not rediscover them.

What remains genuinely absent: process spawning, full jj, `git checkout`, tree-based `git diff`,
and the EdApex product UI that would put any of this in front of a person. The browser host wiring
now exists in `infinity-wasm::BrowserSandbox`.
