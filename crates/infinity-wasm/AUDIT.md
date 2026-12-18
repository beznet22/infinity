# `infinity-wasm` audit

**Date:** 2026-11-19 · **Branch:** `feat/wasm-android-hybrid` · **Crate:** 1,386 lines across five
source files.

Method: every file read in full, then each claim checked against the code or the in-memory
reference in `infinity-agent-core/src/stores.rs`. Nothing here is inferred from a comment.

## Status after remediation

Items 1–5 and 8 of the work order below are **done and verified**; 6–7 remain.

| # | Item | State |
|---|---|---|
| 1 | Remove `infinity-host` | ✅ removed; wasm build still passes |
| 2 | Add a wasm test harness | ✅ **5 tests run in a real browser and pass** |
| 3 | `sandbox_backend()` / `BrowserSandbox` | ✅ **removed** — the sandbox is the host/consumer's (e.g. `edapex-sandbox`), not this crate's |
| 4 | Report `context_window` instead of fabricating it | ✅ caller-supplied; `0` when unknown |
| 5 | `Op::Exists` via `count` | ✅ no longer deserialises the record |
| 6 | Append-only message rows | ⬜ schema change, not started |
| 7 | `spawn_thread` cleanup + one-transaction ancestor walk | ⬜ not started |
| 8 | Error on a malformed provider body | ⬜ not started |

The harness is the item that mattered. Before it, `cargo test -p infinity-wasm` compiled a
near-empty crate and reported success — the `wasmtimer` branch and both IndexedDB stores were never
executed. It now runs under `wasm-bindgen-test-runner` against a headless browser:

```
running 5 tests
test the_timer_can_be_used_repeatedly ... ok
test the_state_store_survives_a_reopen ... ok
test the_conversation_store_round_trips_history ... ok
test the_browser_timer_sleeps_and_resolves ... ok
test an_unknown_thread_does_not_exist ... ok
test result: ok. 5 passed; 0 failed
```

(The sixth test in that run, `the_browser_host_runs_and_persists_a_sandbox`, went with the
sandbox when the fork dropped `crates/sandbox-embedded`; see item 6 below.)

The timer test was verified by **deliberately replacing the wasm sleep with a no-op** — it then
failed, which is the only thing that distinguishes a real test from a passing formality.

Running the tests required aligning `wasm-bindgen-cli` to the crate's locked `0.2.126`; a version
skew between the CLI and the crate fails with a long warning that reads like a warning but is fatal.

---

**Overall:** the crate is **sound where it runs**. Both IndexedDB stores are well-designed — the
`mpsc`-actor pattern that keeps a `!Send` handle behind a `Send + Sync` sender is the right answer
to D27, and the alternatives (an `unsafe impl Send`) would have been unsound. The defects below are
hygiene and semantics, not architecture. None is currently reachable in production, because
**nothing outside this crate consumes it** (verified: no `infinity_wasm::` path exists elsewhere in
the workspace).

---

## Defects, ordered by what they cost

### 1. `infinity-host` is an unused dependency

`Cargo.toml:12` declares `infinity-host`, and `grep infinity_host src/` returns **zero** matches.

**Correction to a first reading:** with `default-features = false` (`Cargo.toml:13`), it does *not*
drag in `axum`, `nix`, `which` or `tempfile` — verified with `cargo tree -p infinity-wasm --target
wasm32-unknown-unknown`, which shows none of them. The cost is smaller than the dependency's own
manifest suggests. What it does still bring is `infinity-mcp-bridge` and a duplicate path to
`infinity-agent-core`:

```
infinity-wasm → infinity-host → infinity-mcp-bridge
                             → infinity-agent-core (already a direct dependency)
```

So the reason to remove it is correctness rather than size: `infinity-host` is the crate
`ARCHITECTURE-v9` §2 says is "not on any production path and must not be reintroduced", and this is
the only place in the workspace that still depends on it. An unused dependency on a crate the fork
plans to delete is a trap for whoever does the deleting.

**Fix:** delete `Cargo.toml:12`. Verify with `cargo tree -p infinity-wasm --target
wasm32-unknown-unknown`.

### 2. There is no wasm test harness, so the wasm half is never executed

- No `tests/` directory.
- No `#[wasm_bindgen_test]` anywhere.
- No `dev-dependencies`.

`timer.rs`'s two tests run **only** off-wasm, where `SliceTimer` dispatches to `tokio::time`. The
`wasmtimer` branch at `timer.rs:44` — the one that exists specifically because `tokio::time` panics
in a browser — has **never been run by any test in this repository**. Same for both IndexedDB
stores: `state_store.rs` and `conversation_store.rs` are `#[cfg(target_family = "wasm")]`, so
`cargo test -p infinity-wasm` compiles a near-empty crate and reports success.

That is the defect that makes the others invisible. A green `cargo test` here means almost nothing.

**Fix:** add `wasm-bindgen-test` as a dev-dependency plus a `tests/` file, and run it under
`wasm-pack test --headless --chrome`. The minimum worth asserting: a `SliceTimer` sleep actually
resolves; the state store round-trips a value across a fresh `open()`; the conversation store
returns what it appended.

### 3. `Op::Exists` deserialises the entire thread record to answer a boolean

`conversation_store.rs:226`:

```rust
Op::Exists => return Ok(Reply::Bool(load(db, thread).await?.is_some())),
```

`load` reads the record and runs `serde_wasm_bindgen::from_value` over it — every message, every
id, every summary — then discards all of it. `thread_exists` is called on paths that decide whether
to create a thread, so this is not a cold path.

The in-memory reference (`stores.rs:218-224`) answers from a `HashMap::contains_key` and does no
work at all.

**Fix:** `idb` 0.6.5 offers both helpers, verified in the vendored source:

```rust
// object_store/mod.rs:116 — returns the key without the value
pub fn get_key(&self, query: impl Into<Query>) -> Result<GetKeyStoreRequest, Error>;

// object_store/mod.rs:184 — counts matching records
pub fn count(&self, query: Option<Query>) -> Result<CountStoreRequest, Error>;
```

Either answers "does this thread exist" without deserialising the record. `count` with a `Query::Key`
is the most direct.

### 4. `append_messages` rewrites the whole record on every append

`conversation_store.rs:281-288`: load the full record, push into `record.messages`, save the full
record. A turn that appends one message therefore rewrites the entire history, and history grows
without bound. The in-memory store is an `extend` on a `Vec` (`stores.rs:250-253`).

Cost per append is O(history). Over a long conversation in a browser — where the whole record is
also serialised in and out of JS — this is the difference between a turn that costs milliseconds
and one that stalls.

**Fix:** either an object store keyed by `(thread, sequence)` for append-only message rows (the
right shape, and it also makes `load_history_up_to` a range query rather than a slice), or an
IndexedDB array-append. This is a schema change, so it belongs with its own fixture.

### 5. `spawn_thread` derives the key twice and cascades a load per ancestor

`conversation_store.rs:403-405`:

```rust
self.request(&new_id.clone(), Op::Spawn { new_id: new_id.clone(), ... })
```

`&new_id.clone()` allocates a second `String` purely to take a reference; `&new_id` is enough. The
inner `new_id` field is then never used by `apply` — `Op::Spawn` writes to `new_id` from the
`Request.thread` and builds the child from the other fields (`:289-311`). It is dead payload.

Separately, `Op::AncestorChain` (`:237-251`) issues one `load` per ancestor inside a loop. A
10-deep subagent chain is 10 round trips through the actor, each its own IndexedDB transaction. The
in-memory reference walks a map in one pass.

**Fix:** drop the redundant clone and the unused `new_id` field; for the chain, read all ancestors
in one transaction (or store the chain on the child at spawn time, since it is immutable once
spawned).

### 6. `sandbox_backend()` returns prose that no one can assert on

`lib.rs:36-38`:

```rust
pub fn sandbox_backend() -> &'static str {
    "none (no process spawning in a browser; Wasm interpreter planned)"
}
```

Three problems. It is a sentence where a caller needs an identifier. It says "planned" — which is
now false: `sandbox-embedded` existed and its `BACKEND_ID` was `"embedded"`. And **nothing read
it** (verified: the only hit in the workspace was a comment in `sandbox-embedded`'s own test).

**Fix (done, by deletion):** `sandbox_backend()`, `BrowserSandbox`, `src/sandbox.rs`, the
`js` feature and the `sandbox-embedded`/`sandbox-core` dependencies are gone. The fork no longer
ships an embedded sandbox — it lives in the consumer repo as `edapex-sandbox` — so this crate has
no sandbox backend to name, and one crate fewer to answer the question twice.

### 7. Capabilities are hardcoded rather than reported

`browser.rs:104-111` returns `context_window: 131_072` and `max_output_tokens: 1_024` for **every**
model, whatever `self.model` is. `browser.rs:109` hardcodes `supports_image_input: false` even for a
vision model.

`crates/agent-wasm`'s `BrowserModelSource` has the same class of defect in EdApex (it reports `0`,
which disables compaction). Both are the pattern `R5` in the EdApex audit names: a capability must
be discovered, not assumed. A wrong `context_window` here is not cosmetic — the core uses it to
decide when to compact, so a fabricated 131,072 tells the agent it has far more room than it does.

**Fix:** either query the endpoint (`GET /models`, which OpenAI-compatible APIs serve) or accept the
window as a parameter and refuse to guess.

---

## Lower-severity notes

| Where | Observation |
|---|---|
| `Cargo.toml:37` | `reqwest = { workspace = true }` sits in the `cfg(target_family = "wasm")` block, so it resolves to the workspace's `features = ["json", "default-tls", "multipart", "stream"]` (`Cargo.toml:54`). `default-tls` on a wasm target is the wrong configuration — `reqwest`'s browser backend uses the JS `fetch` API and needs no TLS provider. It happens not to break today (the wasm build succeeds), but it is the same shape of mistake that left `sandbox-core` unbuildable for Android via `aws-lc-sys`; see `PARITY.md` §2. Worth checking whether `default-tls` is compiled at all for wasm before treating this as a defect rather than a smell. |
| `lib.rs:3-14` | The module table claimed "Sandbox: a Wasm interpreter". There is none in this crate; `sandbox-embedded` had it. The row now says the host/consumer supplies the sandbox, so it states what the file contains. |
| `conversation_store.rs:43-46` | `message_ids` is documented as "kept here so the shape stays faithful if a backend ever needs them" — but nothing reads it, and `append` pushes to it in lockstep with `messages`. Two parallel `Vec`s that must not diverge is a latent bug with no current benefit. |
| `state_store.rs:22` / `conversation_store.rs:18` | Two separate IndexedDB databases (`infinity-agent-state`, `infinity-agent-history`), each with its own `open()`. Not wrong, but a page reload now depends on two independent upgrade paths succeeding. |
| `browser.rs:173-176` | Parses `choices[0].message.content` with `.as_str().unwrap_or_default()`. A provider returning a malformed body yields an **empty** answer rather than an error — the same "empty looks like success" failure mode the consumer's `edapex-sandbox` is built to avoid. |
| `conversation_store.rs:271-340` | `apply`'s `other =>` arm ends with `_ => Reply::Unit` (`:336`), a wildcard that would silently absorb a future `Op` variant. Exhaustive matching would catch an added variant at compile time. |

---

## What is right, and worth keeping

- **The actor pattern.** `IndexedDbStateStore` and `IndexedDbConversationStore` each hold only an
  `mpsc::Sender` and run the `idb::Database` in a `LocalSet` task. `state_store.rs:1-8` explains
  exactly why (`!Send` handle, `Send + Sync` trait bound, no unsound `unsafe impl Send`). That
  reasoning is correct and the code matches it.
- **The `LocalSet` discipline.** `run_turn` and the `wasm_bindgen` entry points wrap work in
  `LocalSet::run_until` (`browser.rs:238-242`) because the core is `!Send` by design (D15). Consistent
  everywhere it matters.
- **`SliceTimer`.** A boxed `!Send` future is the right return type; `async_trait` would force a
  `Send` bound the browser cannot satisfy. The reasoning in `timer.rs:8-11` is sound.
- **The `!Send` bridge in the provider.** `invoke_model` spawns the `reqwest` call on the
  `LocalSet` and hands the result back through a one-shot channel (`browser.rs:141-185`), so no
  `!Send` future is held across an `await` in the outer `Send` method. That is the correct fix for
  the constraint, and the comment says why.
- **`serde_wasm_bindgen` with `#[serde(default)]` on every field.** Adding a field to `ThreadRecord`
  will not break a record written by an earlier build.

---

## Proposed work order

Each item is independently shippable, in this order:

| # | Item | Why first |
|---|---|---|
| 1 | Remove `infinity-host` from `Cargo.toml` | One line; it is unused, and it is the last dependency in the workspace on a crate the fork plans to delete |
| 2 | Add `wasm-bindgen-test` and a smoke test | Everything after this becomes verifiable instead of inspectable |
| 3 | ~~`sandbox_backend()` → `"embedded"`~~ | Superseded: both the function and the crate it named were removed from the fork |
| 4 | Report `context_window` instead of hardcoding it | The one defect here with a real behavioural consequence |
| 5 | `Op::Exists` via `get_key` | Small, contained, and on a hot path |
| 6 | Append-only message rows | Schema change; needs a fixture and a migration note |
| 7 | `spawn_thread` cleanup + single-transaction ancestor walk | Hygiene plus a real round-trip reduction |
| 8 | Fix `content` parsing to error on a malformed body | Small, and removes a silent-empty path |

Items 1–5 are contained. Items 6–7 change the on-disk shape, so they need the same fixture-plus-test
treatment every other wire change in this repo gets.

**Not proposed:** replacing the two IndexedDB stores with an embedded sandbox's snapshot format (the
consumer's `edapex-sandbox`). They
solve different problems — one is a durable key/value store the core depends on, the other is a file
tree. Merging them would couple the agent loop to the sandbox.
