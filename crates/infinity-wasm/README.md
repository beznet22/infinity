# `infinity-wasm`

Browser runtime (`wasm32-unknown-unknown`) for the Infinity hybrid fork. The
browser has no processes, no filesystem and no OS trust store, so this crate
supplies the capabilities a browser actually has and `infinity-agent-core`
needs to run a real turn in a page:

| Capability | Browser implementation here |
|---|---|
| Durable conversation history | `IndexedDbConversationStore` (IndexedDB, `ConversationStore`) |
| Durable execution state | `IndexedDbStateStore` (IndexedDB, `StateStore`) |
| Sleeps / retry backoff | `browser_timer()` over `wasmtimer` (never `tokio::time`) |
| Provider turns | `browser::run_smoke_turn`, `browser::run_openai_compatible_turn` |
| Persistence probes | `browser::state_probe`, `browser::history_probe` |
| Sandbox | **not provided** — the host/consumer injects a `SandboxExecutor` (e.g. an adapter over `edapex-sandbox`) |

The in-process sandbox that briefly lived in the fork as `crates/sandbox-embedded`
now lives in the consumer repository (EdApex vendors it as `edapex-sandbox`).
`infinity-wasm` carries no sandbox code, no `js` feature and no `sandbox-core`
dependency.

| | |
|---|---|
| Crate | `infinity-wasm` (`crates/infinity-wasm`) |
| Targets | `wasm32-unknown-unknown` (the stores, browser module and tests) + native (timer only) |
| Crate types | `cdylib`, `rlib` |
| Published | no (`publish = false`) |
| Licence | Apache-2.0 |

---

## Contents

- [Target gating](#target-gating)
- [Browser stores](#browser-stores)
  - [Why they are actor handles](#why-they-are-actor-handles)
  - [Opening and using them](#opening-and-using-them)
  - [Databases and keys](#databases-and-keys)
  - [Implemented trait methods](#implemented-trait-methods)
- [Timer (`SliceTimer`)](#timer-slicetimer)
- [Browser entry points (`browser` module)](#browser-entry-points-browser-module)
- [Usage from JavaScript](#usage-from-javascript)
- [Sandbox: supplied by the host](#sandbox-supplied-by-the-host)
- [Building](#building)
- [Testing](#testing)
- [Notes and pitfalls](#notes-and-pitfalls)
- [Related docs](#related-docs)

---

## Target gating

All browser modules are gated on `target_family = "wasm"`:

```text
#[cfg(target_family = "wasm")] pub mod conversation_store;  // + re-export IndexedDbConversationStore
#[cfg(target_family = "wasm")] pub mod state_store;         // + re-export IndexedDbStateStore
#[cfg(target_family = "wasm")] pub mod browser;             // wasm-bindgen entry points
pub mod timer;                                              // every target (native uses tokio::time)
```

Off-wasm only `timer` compiles (its native branch uses `tokio::time::sleep` for
the unit tests). If a native build fails to find `IndexedDbConversationStore` /
`IndexedDbStateStore`, you are compiling for the wrong target — those types only
exist for `wasm32`.

The crate exposes `IS_BROWSER_BUILD: bool = cfg!(target_family = "wasm")`.

## Browser stores

Both stores implement the core's durable-store contracts
(`infinity_agent_core::traits::{ConversationStore, StateStore}`) with the same
semantics as the in-memory stores, so `infinity-agent-core` cannot tell which
backend it is talking to.

### Why they are actor handles

The core's store traits require `Send + Sync` on **every** target (decision
**D27**), and IndexedDB handles (`idb::Database`) are `!Send` because they wrap
browser objects. Rather than an unsound `unsafe impl Send`, each store is a
type-erased hand-written actor:

- the public type is a `Clone` handle owning only a bounded `tokio::sync::mpsc`
  sender (channel capacity 64) — which is `Send + Sync`;
- the IndexedDB connection lives in a task spawned with
  `wasm_bindgen_futures::spawn_local`, pinned to the page's `LocalSet`;
- every trait method is a request/reply round-trip on that channel, so no
  `!Send` future is ever held across an await in the caller.

Consequences:

- `open()` **must** be awaited where `spawn_local` works (inside a
  `tokio::task::LocalSet` or a `wasm_bindgen_futures` async context). Calling it
  outside a local executor fails with `ActorGone` / a missing executor.
- Dropping every clone closes the channel, which ends the actor task (the DB
  connection is dropped with it). Clone the handle to share it.
- Errors (`ConversationError` / `StoreError`) are `IndexedDb`, `Serde` and
  `ActorGone`; a corrupt stored record is returned as an error, never as an
  empty successful history.

### Opening and using them

```rust
use infinity_agent_core::system::{AgentSystemBuilder, StaticModel};
use infinity_agent_core::traits::{ConversationStore, StateStore}; // trait methods
use infinity_wasm::{IndexedDbConversationStore, IndexedDbStateStore};

// The stores start local actor tasks, so open them inside a LocalSet.
let local = tokio::task::LocalSet::new();
local
    .run_until(async {
        let conversation_store = IndexedDbConversationStore::open().await?;
        let state_store = IndexedDbStateStore::open().await?;

        // They implement the core traits directly:
        let thread = rap_protocol::ThreadId::new("my-stable-thread");
        conversation_store.ensure_root_thread(&thread).await?;
        let history = conversation_store.load_history_up_to(&thread, None, None).await?;
        let processed = state_store.get_processed_ids(&thread).await?;

        // Wire them into the core like any other store:
        let system = AgentSystemBuilder::new_local(conversation_store, state_store, model).start();
        // ...
        Ok::<_, Box<dyn std::error::Error>>(())
    })
    .await
```

`StaticModel` in the sketch stands for your `ModelSource` / `ModelProvider` (the
`crate::browser` module has a mock and an OpenAI-compatible provider for
examples).

### Databases and keys

| Store | IndexedDB database | Object store | Key |
|---|---|---|---|
| `IndexedDbConversationStore` | `infinity-agent-history` (version 1) | `threads` | the thread id string (`ThreadId` as key) |
| `IndexedDbStateStore` | `infinity-agent-state` (version 1) | `thread_state` | the thread id string |

Keep the two databases **separate** — their independent upgrade versions avoid
the missing-object-store hang documented in fork decision **D39**. Do not
rename them or bump versions casually; both open with `on_upgrade_needed` that
creates their object store.

### Implemented trait methods

`ConversationStore` (`infinity-agent-history`): `ensure_root_thread`,
`thread_exists`, `load_history_up_to` (with `start_from` / `up_to` slicing),
`append_messages` (messages + dedup ids), `spawn_thread`, `is_thread_closed`,
`close_thread`, `is_subscription_event_thread`, `is_fresh_context_thread`,
`get_thread_parent_info`, `get_ancestor_chain`, `mark_thread_as_compaction`,
`is_compaction_thread`, `get_thread_spawn_order`, `save_compaction_summary`,
`load_latest_compaction_summary_up_to`.

`StateStore` (`infinity-agent-state`): `get_processed_ids`,
`add_processed_message_ids`, `get_metadata`, `set_metadata`,
`get_active_subscriptions`, `add_active_subscription`,
`remove_active_subscription`, `add_pending_user_choice`,
`remove_pending_user_choice`, `get_pending_user_choices`.

Note: `StateStore::is_thread_stopped` is **not** overridden here, so it inherits
the trait default `false`. A product that stops sessions must persist and answer
that policy in its own store/driver (see `docs/docs/WASM/HANDOFF.md` §3.1).

## Timer (`SliceTimer`)

`tokio::time::sleep` compiles for `wasm32-unknown-unknown` but **panics on the
first poll** — a browser has no tokio timer driver. The core's retry backoff and
sleep tools therefore use this seam instead of calling `tokio::time` directly.

```rust
use std::time::Duration;
use infinity_wasm::{SliceTimer, browser_timer};

let timer = browser_timer();             // Box<dyn SliceTimer>
timer.sleep(Duration::from_millis(25)).await;
```

- `SliceTimer::sleep(&self, duration: Duration) -> Pin<Box<dyn Future<Output = ()> + '_>>`
  returns a boxed future **without** a `Send` bound (browser futures are `!Send`;
  the core's traits are cfg-gated the same way — **D15**).
- On `wasm32` it delegates to `wasmtimer::tokio::sleep` (over `performance.now()`
  + `setTimeout`); on native it uses `tokio::time::sleep` (for the unit tests).
- Do not call `tokio::time::*` anywhere in browser code; use `browser_timer()`.

## Browser entry points (`browser` module)

Wasm-bindgen functions for quickly exercising a real turn in a page:

| Function | What it does |
|---|---|
| `run_smoke_turn(prompt: String) -> Result<String, JsValue>` | One turn with the deterministic in-crate mock provider (`model_id = "mock-echo"`); replies `"infinity-wasm-turn-ok"`; **no network**. |
| `run_openai_compatible_turn(base_url, api_key, model, prompt, context_window: Option<u32>) -> Result<String, JsValue>` | One turn against any OpenAI-compatible `/chat/completions` endpoint. `base_url` has `/chat/completions` appended (trailing `/` normalised), e.g. `https://api.openai.com/v1`. Sends bearer auth and a non-streaming `{model, messages, max_tokens?}` JSON body; returns `choices[0].message.content`. |
| `state_probe() -> Result<String, JsValue>` | Read-modify-read through `IndexedDbStateStore`; returns `before=N after=N` so a reload can prove persistence. |
| `history_probe() -> Result<String, JsValue>` | Append one message to the `history-probe` thread and return the history length before/after; proves conversation history survives a reload. |

Provider notes:

- The key is supplied by the host at call time and lives only in page memory;
  nothing is bundled, logged or persisted.
- The endpoint must allow browser CORS; providers that don't need a relay (see the
  Worker archetype). The OpenAI-compatible provider flattens text messages only
  (tool results rendered as text, images ignored) and does not stream deltas —
  evaluate the handoff guide before relying on it for production providers.
- `context_window` is reported to the core for compaction decisions; `None`
  becomes `0` ("unknown", which the core treats as no compaction) rather than a
  fabricated window.
- These helpers call `thread_builder().launch()`, which **mints a random thread
  id per call**. That is fine for a smoke turn, not for a stable user session —
  for a stable session drive the stores + the core's lower-level `ThreadId`
  seam (`docs/docs/WASM/HANDOFF.md` §4).
- Both turn helpers set `console_error_panic_hook::set_once()` and run the turn
  inside a `tokio::task::LocalSet` (the local system is `!Send` by design,
  **D15**).

## Usage from JavaScript

Build the web package (see [Building](#building)), which produces an ES module
plus wasm in `crates/infinity-wasm/pkg/`:

```js
import init, {
  run_smoke_turn,
  run_openai_compatible_turn,
  state_probe,
  history_probe,
} from "./pkg/infinity_wasm.js";

await init(); // instantiate the wasm module

const smoke = await run_smoke_turn("hello");
// smoke === "infinity-wasm-turn-ok"

const reply = await run_openai_compatible_turn(
  "https://api.openai.com/v1",
  apiKey,
  "gpt-4o-mini",
  "hello",
  128_000, // optional context_window (number | undefined)
);
```

The `state_probe` / `history_probe` exports are for reload tests: call them,
reload the page, call them again and observe the counters persist.

## Sandbox: supplied by the host

This crate no longer exposes a sandbox. A browser cannot spawn a process, so
the sandbox is whatever the consumer injects through
`infinity_host::HostCtx`'s `E: sandbox_core::executor::SandboxExecutor`
(the browser trait is `#[async_trait(?Send)]` with `run`, `read_file`,
`write_file`). In EdApex the in-process browser sandbox is `edapex-sandbox`, and
the consumer writes a small adapter from it to `sandbox_core::executor::SandboxExecutor`.
There is no `BrowserSandbox` type and no `sandbox_backend()` function in this
crate anymore (removed when `crates/sandbox-embedded` was moved out of the fork).

## Building

Prerequisites: `rustup target add wasm32-unknown-unknown`, and
[`wasm-pack`](https://github.com/drager/wasm-pack). The fork's `.cargo/config.toml`
sets the `getrandom_backend = "wasm_js"` cfg for the target; any crate in your
graph that needs randomness must enable its wasm backend (see
`docs/docs/WASM/README.md` §2 — e.g. `uuid`'s `js` feature, already enabled here).

```bash
# from crates/infinity-wasm: builds pkg/ (ES module + .wasm, gitignored)
wasm-pack build --target web --release
```

CI (`.github/workflows/fork-ci.yml`, job `wasm-package`) runs that build and
enforces the size budget (**D58**): `infinity_wasm_bg.wasm` must stay
≤ 4,300,000 bytes raw / ≤ 1,100,000 bytes gzip. Raise the budget only with a
written reason in `docs/docs/WASM/decisions.md`.

Quick compile check without producing a package:

```bash
cargo check -p infinity-wasm --target wasm32-unknown-unknown
bash scripts/check-wasm.bash          # full wasm readiness gate (9 crates)
```

## Testing

```bash
# Native: compiles only the timer; runs its two unit tests.
cargo test -p infinity-wasm

# Browser: runs the wasm-bindgen tests in headless Chrome
wasm-pack test --headless --chrome crates/infinity-wasm
```

`tests/browser.rs` (gated `target_family = "wasm"`) has five browser tests:

1. `the_browser_timer_sleeps_and_resolves` — a 25 ms `browser_timer()` sleep
   actually waits (proves the `wasmtimer` seam; `tokio::time` would panic).
2. `the_timer_can_be_used_repeatedly` — three sequential sleeps resolve.
3. `the_state_store_survives_a_reopen` — pending choices and processed ids
   persist across a second `open()` (fresh actor / DB handle).
4. `the_conversation_store_round_trips_history` — appended messages come back in
   order, including `start_from` slicing.
5. `an_unknown_thread_does_not_exist` — `thread_exists` answers `false` for a
   thread that was never created.

Do not run browser tests with a plain `cargo test` — they require
`wasm-bindgen-test-runner` and a browser driver.

## Notes and pitfalls

- **Separate databases are load-bearing.** `infinity-agent-history` and
  `infinity-agent-state` evolve independently on purpose (D39). Do not merge
  them or share one `on_upgrade_needed` handler.
- **Open inside a `LocalSet`.** `open()` itself spawns the actor with
  `spawn_local`; calling it outside a local executor leaves the actor unstarted.
- **Never `tokio::time`** on wasm — use `browser_timer().sleep(..)`.
- **Store handles are cheap clones**; the actor lives until every clone is
  dropped. All operations return `Result<_, ConversationError | StoreError>`;
  `ActorGone` means the actor ended (e.g. the page is shutting down).
- **Stopped-thread policy is not implemented here** (`is_thread_stopped`
  defaults to `false`); a product that stops sessions must record and enforce
  that itself.
- **No sandbox here.** See [Sandbox: supplied by the host](#sandbox-supplied-by-the-host).
- **No `native` feature.** This crate has no feature flags; its dependencies
  are target-gated (`tokio` timers only native; `wasm-bindgen`, `js-sys`,
  `wasmtimer`, `idb`, `reqwest` JS stack, etc. only on `wasm32`).
- **Siblings must use `default-features = false`.** `infinity-host`,
  `sandbox-core` and `infinity-mcp-bridge` carry a default-on `native` feature;
  browser builds must disable it (`docs/docs/WASM/README.md` §1).

## Related docs

- [`docs/docs/WASM/README.md`](../../docs/docs/WASM/README.md) — target-dependent
  compilation rules, getrandom/uuid, `Send` bounds, verifying a wasm build.
- [`docs/docs/WASM/HANDOFF.md`](../../docs/docs/WASM/HANDOFF.md) — consumer
  integration guide (two persistence layers, stable `ThreadId`, host questions).
- [`docs/docs/WASM/AUDIT.md`](../../docs/docs/WASM/audit.md) and
  [`crates/infinity-wasm/AUDIT.md`](./AUDIT.md) — the wasm audit trail.
- [`crates/infinity-host/README.md`](../infinity-host/README.md) — the
  `HostCtx` bundle these stores plug into.
