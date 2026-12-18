> **Gap audit of `infinity-wasm` against the full native Infinity harness.**
> Verdict: it is a browser adapter/host seed, not a full-featured browser Infinity.
> Lists what compiles, what executes, what is a probe, and what an external consumer must build.

## Scope and method

Compared surfaces:

- `infinity-wasm`: [`crates/infinity-wasm/src`](../../../crates/infinity-wasm/src) and tests.
- Native agent core: [`infinity-agent-core`](../../../crates/infinity-agent-core/src/lib.rs).
- Native daemon/protocol: [`infinity-daemon`](../../../crates/infinity-daemon/src), [`infinity-protocol`](../../../crates/infinity-protocol/src/lib.rs).
- RAP/MCP/providers: [`rap-client`](../../../crates/rap-client/src/lib.rs), [`infinity-mcp-bridge`](../../../crates/infinity-mcp-bridge/src/lib.rs), [`infinity-provider-protocol`](../../../crates/infinity-provider-protocol/src/lib.rs), [`infinity-provider-rig`](../../../crates/infinity-provider-rig/src/lib.rs).
- Sandbox: [`sandbox-embedded`](../../../crates/sandbox-embedded/src/lib.rs).

Method: read every `infinity-wasm` source file, its browser tests, the core local driver/tool/store contracts, and the native daemon surfaces that the browser lacks. This is an integration-parity audit, distinct from the crate-local defect list in [`crates/infinity-wasm/AUDIT.md`](../../../crates/infinity-wasm/AUDIT.md).

Verdict vocabulary:

- **Works** — exercised in a browser or by the native store tests.
- **Compiles only** — code exists but has no consumer or no browser execution.
- **Missing** — no implementation path.
- **Host-owned** — expected to be implemented by an external consumer app rather than this crate.

Companion integration blueprint: [`apps/local-first/README.md`](../../../apps/local-first/README.md).

## Executive verdict

`infinity-wasm` currently provides:

1. A one-shot mock turn and a one-shot OpenAI-compatible text turn.
2. Two durable IndexedDB stores implementing the core traits.
3. A `BrowserSandbox` source surface over `sandbox-embedded` + OPFS.
4. A browser timer trait with no runtime consumer.

It does **not** provide a full browser Infinity host: no stable session/thread API, no serialized event stream, no tool-call event loop, no streaming provider, no usage accounting, no RAP callback ingest, no MCP integration, no user-choice/OAuth UI path, no compaction control, no token persistence, and no workspace lease across calls. An external consumer app must own those layers.

## Native feature parity matrix

| Native surface | Native evidence | `infinity-wasm` status | Severity |
|---|---|---|---|
| Local driver/router and per-thread actors | `system/local/{driver,router,launch,handle}.rs` | **Works inside one call**; no long-lived handle/API | P0 |
| Streaming `AgentEvent` output | `system/events.rs` | **Compiles/internal only**; wasm-bindgen functions return a final string | P0 |
| Stable session/thread identity | daemon/reference threads | **Missing**; every `run_*` launches a new random thread | P0 |
| Conversation/state stores | `traits.rs` | **Works** but with contract deviations below | P0 |
| Dedup/metadata/choices/subscriptions | core + stores | **Compiles**; not exposed in JS; choice replace bug | P0 |
| User text interrupt | local driver | **Missing** from JS API | P0 |
| Explicit stop/cancel | daemon/session policy | **Missing**; no `stopped` state in wasm store | P0 |
| Sync/async tool execution | core `Tool` | **Missing**; no tool registration path from JS | P0 |
| Built-in thread tools | `tools/thread.rs` | **Registered** by the builder if a system is started, but no UI/event subscription exposes their effects | P1 |
| Sandbox tools (`read_file`, `edit_file`, grep, execute) | `sandbox-core` RAP server | **Missing**; no direct adapter or RAP server in browser | P0 |
| RAP callback ingestion | native `rap-client::callback_server` | **Missing**; module is native-gated; no in-page callback seam | P0 |
| MCP stdio | native `infinity-mcp-bridge` | **Not possible**; feature-gated | Host-owned |
| MCP HTTP | bridge HTTP transport | **Compiles**, but no consumer/config/tool registration in `infinity-wasm` | P1 |
| Provider tool calls | provider protocol | **Missing** in browser provider | P0 |
| Provider images | provider protocol | **Missing**; `render_user` drops images | P1 |
| Provider reasoning deltas | provider protocol | **Missing** in browser provider | P1 |
| Provider token usage | `Usage`/`FinalResponse` | **Missing**; browser always sends `usage: None` | P0 |
| Provider streaming | `StreamChunk` | **Missing**; one buffered HTTP response is converted to one text chunk | P0 |
| Provider catalog/model switching | daemon `ModelCatalog` | **Missing** | P1 |
| Provider auth/key storage | host/provider | **Missing**; key is a per-call string in memory | P0 |
| Bedrock/rig providers | native provider crates | **Not available** in browser; only hand-written OpenAI-compatible provider | P1 |
| Compaction trigger/storage | core + stores | **Compiles**; no command/UI; usage absent disables auto-compaction | P1 |
| Compaction summaries | conversation store | **Works** at trait level, untested in browser | P1 |
| Replay snapshot on attach | `ReplaySnapshot` | **Missing** from JS API | P0 |
| User choices | `AgentEvent::UserChoiceRequired` | **Missing** from JS API | P1 |
| Tool OAuth | `OAuthRequired` | **Missing** from JS API | P1 |
| MCP config/toolset registry | daemon `ToolSetConfig` | **Missing** | P1 |
| Session title/model metadata | daemon store | **Missing** | P2 |
| Migration/import/export | daemon | **Missing** | P1 |
| Observability event stream | daemon display | **Missing**; only console panic hook | P2 |
| Background/notifications | platform host | **Not browser-applicable**; host-owned | Host-owned |
| Sandbox persistence | `BrowserSandbox::persist` | **Works**; not automatic, not connected to agent turn | P0 |
| Workspace lease | OPFS locks | **Per-operation only**; no handle-lifetime lease | P0 |
| Code execution | Boa `js` feature | **Disabled** in browser build; cooperative if enabled | P1 |
| VCS/jq command tools | sandbox features | **Disabled** in browser build (`default-features=false`, no features) | P1 |
| File attachments/images in UI | renderer/provider | **Missing** | P2 |
| WebKit persistence | OPFS capability | **Unavailable** in tested WebKit build; capability detection needed | P1 |
| Full `HostCtx` assembly | `infinity-host` | **Not used** by `infinity-wasm` | P1 |

## `infinity-wasm` public surface

`src/lib.rs`:

```rust
pub const IS_BROWSER_BUILD: bool;
pub fn sandbox_backend() -> &'static str; // "embedded"
pub use timer::{SliceTimer, browser_timer};
pub use conversation_store::IndexedDbConversationStore;
pub use state_store::IndexedDbStateStore;
pub use sandbox::BrowserSandbox;
```

`src/browser.rs` exports:

```rust
run_smoke_turn(prompt) -> Result<String, JsValue>;
run_openai_compatible_turn(base_url, api_key, model, prompt, context_window?) -> Result<String, JsValue>;
state_probe() -> Result<String, JsValue>;
history_probe() -> Result<String, JsValue>;
```

`src/sandbox.rs` exports:

```rust
sandbox_capabilities() -> JsValue;
BrowserSandbox::open(workspace);
workspace(); root(); capabilities();
run_command(line); read_file(path); write_file(path, bytes); create_file(path, bytes);
grep(pattern, path, include?); diff_files();
execute_code(source);
persist(); storage_health(); request_persistence(); clear();
```

Not in the wasm-bindgen block: `BrowserSandbox::run_argv` (Rust-only).

There is no exported type for a live agent system, thread handle, subscription, event stream, stop control, or tool registry.

## One-shot turn audit

`run_turn` in [`browser.rs`](../../../crates/infinity-wasm/src/browser.rs):

1. Opens a new `IndexedDbStateStore` and `IndexedDbConversationStore`.
2. Builds `AgentSystemBuilder::new_local(...).start()`.
3. Calls `system.thread_builder().launch().await`, allocating a new random thread id.
4. Sends one prompt.
5. Reads events until `CompletionFinished`, concatenating `TextChunk` only.
6. Returns the string; the system/handle are dropped.

Consequences:

- No caller-controlled thread id; every call leaves an orphan thread record.
- Tool calls are not surfaced or executed through a JS registry. Builtins exist inside the system, but no external tool is registered.
- `ToolCall`, `ToolResult`, subscriptions, choices, OAuth, compaction, usage, errors, and thinking events are ignored by the JS result.
- There is no subscription/replay API and no cross-call cancellation.
- A long turn cannot be interrupted from JS.
- A process/page reload loses the live turn; only committed messages survive.

## Provider audit

Browser provider in `browser.rs`:

- OpenAI-compatible `/chat/completions` only.
- `response.text()` buffers the entire response; no SSE or chunk parsing.
- Converts the final string into one `StreamChunk::Text` + `Final { usage: None }`.
- Drops `UserContent::Image`; Debug-formats tool results.
- Ignores `AssistantContent::ToolCall` and `Reasoning` when rendering history.
- Does not send `tools` or `tool_choice` in the request.
- Parses `choices[0].message.content` with `unwrap_or_default()`; a malformed 200 body becomes an empty success.
- Hardcodes `max_output_tokens: 1_024` and `supports_image_input: false`.
- `context_window` is caller-supplied; `None` becomes 0 (“unknown, do not compact”).
- API key is passed per call and kept only in page memory; no storage, refresh, or redaction.
- CORS is the caller’s responsibility; no relay is bundled.

This is enough for a text-only demo, not for the native agent loop.

## Store audit

Both stores use the actor-handle pattern: an `mpsc::Sender` in the public struct, `idb::Database` in a LocalSet task. That is the right `!Send` solution and should be preserved.

### Conversation store (`IndexedDbConversationStore`)

| Contract | Current behavior | Gap |
|---|---|---|
| `thread_exists` | `count` by key | Fixed; good |
| `load_history_up_to` | loads full record, slices array | O(history) read; no append-only row |
| `append_messages` | load full record, push both vectors, rewrite | O(history) write and serde; creates record for unknown thread |
| `is_thread_closed`, subscription/fresh/compaction/spawn order | full record load + serde | O(history) for a boolean |
| `close_thread` / mark compaction | creates a record for an unknown thread | Diverges from in-memory no-op |
| negative bounds | clamps differently from in-memory | Contract ambiguity |
| `thread_exists` after append | append creates record | In-memory keeps message/thread maps separate |
| parent info | returns only when both parent and tool call set | Matches in-memory |
| ancestor chain | one load per ancestor | N transactions |
| compaction summaries | append + full rewrite | Unbounded; no retention |
| delete/retention | none | Orphan threads grow forever |
| migrations | DB version 1, errors swallowed | Upgrade failure silently breaks operations |
| usage | none | No token context/occupancy across reload |

### State store (`IndexedDbStateStore`)

| Contract | Current behavior | Gap |
|---|---|---|
| processed ids | full set load/copy per call | O(n) per input |
| metadata | whole-value rewrite | acceptable but no event/audit |
| subscriptions | insertion-order Vec | differs from in-memory set order |
| `add_pending_user_choice` | ignores duplicate id | violates “add or replace” trait contract |
| `is_thread_stopped` | default false | no durable stop |
| delete | none | state cannot be removed with thread |

### Cross-store consistency

The two IndexedDB databases are not transactional with each other. A crash can persist messages without processed ids, or vice versa. The native daemon has the same class of issue across JSON files. A canonical SQLite schema is recommended in the local-first integration docs.

## Sandbox audit

Source capabilities:

- `BrowserSandbox` restores/saves per-workspace OPFS snapshots.
- Shell is in-process; no process spawning.
- `js`/`vcs`/`jq` are off in the browser build.
- `execute_code` returns a typed unavailable error.
- `persist` is explicit.
- `storage_health`/`request_persistence` are exposed.
- Web Locks protect read/write/clear operations.

Integration gaps:

1. **Not in the shipped package.** The checked-in `pkg` in the app reference is stale and has no `BrowserSandbox`; `wasm-turn/index.html` still calls the old four-function API.
2. **No agent tool bridge.** Nothing converts `BrowserSandbox` into `Tool` implementations.
3. **No handle-lifetime workspace lease.** Opening does not reserve the workspace; two handles can diverge and last persist wins.
4. **No generation check.** `persist` increments a generation but does not compare it with the generation loaded at open.
5. **No automatic persistence.** A turn that edits files and crashes loses changes unless the host persists.
6. **No quota UX.** Typed quota exists, but no host policy or UI.
7. **No symlink/metadata surface.** `SandboxFs` has no stat/chmod/mtime; tools must not assume them.
8. **No path mount or host-directory access.** Browser workspace only.
9. **No process tools.** `sandbox-local` and shell process spawning are unavailable.
10. **No `help` command** despite the unknown-command hint.

## Timer and runtime audit

- `SliceTimer` over `wasmtimer` is correct, tested, and **unused** by any runtime path.
- `event_processor::retry_delay` correctly switches to `wasmtimer` on wasm. This is the important agent retry path.
- `TokioSleepTool`/`TokioSleepUntilTool` use `tokio::time::sleep` and must not be registered in a browser unless the timer seam is wired.
- `system/local/handle.rs`, `launch.rs`, and `router.rs` contain `tokio::time::timeout` only in tests; no runtime browser call sites were found.
- `std::thread`, sockets, and process APIs are unavailable; `LocalSet` is mandatory.

## Build and packaging audit

- `crates/infinity-wasm/pkg/` is gitignored and stale; its `.d.ts` has no `BrowserSandbox`.
- The crate has six browser tests: sandbox persistence, unknown-thread absence, timer sleep, timer reuse, state-store reopen, conversation-store round-trip.
- It has no test for the browser provider, tool calls, event streaming, stable thread reuse, compaction, usage, or subscriptions.
- The crate’s `reqwest` workspace features include `default-tls` on a wasm target. It does not currently break, but the browser backend uses fetch and should not rely on TLS providers; treat as configuration debt.
- There is no published npm package or generated TypeScript DTO contract. `serde_wasm_bindgen::to_value` map values need an explicit JS-compatible DTO policy before publication.

## Security and correctness risks

| Risk | Evidence | Required action |
|---|---|---|
| API key exposure | per-call string; no redaction | Host-owned secure credential input; never log request bodies |
| Empty success on malformed provider body | `unwrap_or_default()` | Return `CompletionError::JsonError` for missing content |
| Prompt injection through tool text | core treats tool text as content | Keep tool result framing and policy at host level |
| Hostile JS in `execute_code` | Boa cooperative limits only | Do not enable `js` for untrusted code; use supervised runtime |
| Untrusted WASM tool escape | host must enforce imports/memory/fuel | Keep wasm sandbox separate and bounded |
| Lost updates in OPFS | per-operation lock | Lease workspace for handle lifetime or generation-check persist |
| Sync without fence/auth | reference sync worker | Do not ship; use host transport with auth and lease |
| XSS stealing provider key | page-held key | Store only in memory with CSP, or host-side credential broker |

## Required work for a full browser Infinity

Priority order:

1. **Stable host API:** create/open/load a thread, subscribe to serialized events, send input, stop, answer choice, cancel subscription.
2. **Streaming provider adapter:** SSE/tool calls/images/usage/reasoning; proper model metadata; JSON errors.
3. **Local tool registry:** direct sandbox tools plus wasmi tool adapter; no loopback RAP requirement.
4. **Durable store rewrite:** append-only messages, scalar-only metadata reads, replace-choice semantics, stopped state, delete, migrations, usage ledger.
5. **Sandbox lease/persistence:** handle-lifetime workspace lease, generation-checked commit, persist-at-turn-boundary, quota policy.
6. **Event DTO:** serde contract and generated TS types; `ReplaySnapshot`, `UserChoice`, usage, errors.
7. **Compaction/usage integration:** expose context occupancy, manual compact, persist token rows.
8. **RAP/MCP host seams:** native callback equivalents for browser; HTTP MCP using host client; RAP only if an in-page transport is designed.
9. **Packaging:** rebuild/publish pkg; browser test matrix including WebKit capability detection; size budget.
10. **Security:** credential handling, CSP, untrusted tool isolation, no silent empty success.

## What is genuinely reusable

- `AgentSystemBuilder::new_local` and the whole local driver.
- `ConversationStore`/`StateStore` traits and their semantics (repair the wasm impls).
- `BrowserSandbox`/`sandbox-embedded` FS, snapshots, quota handling.
- `SliceTimer`/`wasmtimer` seam and `retry_delay`.
- IndexedDB actor pattern.
- The external consumer can reuse the native `infinity-agent-core` unchanged; it should not fork the loop.

## Acceptance test for “full-featured browser Infinity”

- Open a named thread, reload, and resume it with the same id.
- Send a message, receive streamed text, thinking, tool calls, tool results, and usage.
- Cancel mid-stream and stop a thread durably.
- Answer a user choice and complete a tool OAuth flow through host callbacks.
- Read/write/grep/execute in a leased sandbox workspace; persist and reload.
- Trigger compaction and observe summary + tail plus token reset semantics.
- Invoke an MCP HTTP tool and a RAP-compatible local tool without a native server.
- Persist usage rows and show context occupancy after reload.
- Run on Chromium/Firefox and report persistence unavailable on a WebKit build lacking OPFS.

Until these pass, `infinity-wasm` is an integration substrate, not a full local Infinity.
