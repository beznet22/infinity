> **Per-platform architecture for external browser, Android, and desktop consumers.**
> Desktop and Android share the native agent runtime and sandbox abstraction; the browser uses a separate WASM host.
> Only crate-level capabilities and clearly labelled consumer work are described.

> **Scope:** the target apps are external. The repository contains no supported consumer host. Android and desktop are native Rust with platform adapters; they are not separate agent implementations.

## Shared versus platform-specific

| Layer | Browser | Android | Desktop | Shared contract |
|---|---|---|---|---|
| Agent runtime | WASM in a worker | Native Rust | Native Rust | `infinity-agent-core` |
| Conversation/state stores | IndexedDB today; consumer SQLite target | Consumer SQLite | Consumer SQLite | `ConversationStore` / `StateStore` |
| Provider stream | Fetch/SSE contract in the consumer | HTTP + portable TLS | HTTP/rig/Bedrock | `infinity-provider-protocol` |
| Tool transport | Direct worker RPC | Direct in-process | Direct in-process; optional RAP | `Tool` |
| Sandbox FS | `MemoryFs` + OPFS | `CapFs` | `CapFs` | `SandboxFs` |
| Sync | Optional | Optional | Optional | Consumer/event contract |
| UI | DOM | Tauri webview | Tauri/native | Consumer-owned |

The agent loop and store/tool traits are portable. A consumer supplies runtime ownership, persistence, transport, credentials, permissions, and UI.

## Native architecture (Android + desktop)

```mermaid
flowchart TB
  UI["External consumer UI"]
  Commands["Host command layer<br/>serialized DTOs"]
  Agent["Native agent host<br/>AgentSystemBuilder::new_local + LocalSet"]
  Provider["Model provider<br/>HTTP/rig/Bedrock"]
  Stores["SQLite<br/>ConversationStore + StateStore + events + usage"]
  Tools["Tool registry<br/>core + direct sandbox + MCP/RAP"]
  FS["CapFs workspace<br/>descriptor-isolated"]
  Sync["Optional sync<br/>push/pull + lease"]

  UI <--> Commands <--> Agent
  Agent <--> Provider
  Agent <--> Stores
  Agent <--> Tools <--> FS
  Stores <--> Sync
```

Native facts:

- `AgentSystemBuilder::new_local` runs the full local driver: routing, batching, dedup, interrupts, subscriptions, deferral, auto-compaction.
- The system is `!Send`; it must run on a current-thread runtime inside a `tokio::task::LocalSet`.
- The same Rust artifact logic runs on desktop and Android. Only the host adapters differ.
- `CapFs::open_in(data_dir)` uses `<data_dir>/agent_workspace`; descriptor-relative operations keep paths inside the workspace.
- Android uses a named temp file + atomic rename path because `O_TMPFILE` is blocked under SELinux; desktop uses the platform atomic-write path.
- Android needs a portable TLS client (compiled-in roots + `use_preconfigured_tls`) or the JNI/AAR platform verifier.
- Android cannot rely on arbitrary `exec` from app data; use embedded commands, a native library payload, or wasmi for foreign tools.
- Desktop may use process tools only through an explicit capability/approval path, typically `sandbox-local`.

### Native host responsibilities

| Responsibility | Contract |
|---|---|
| Stable thread id | The UI thread and model thread must be the same durable id |
| Durable history/state | Transactional `ConversationStore`/`StateStore`; not in-memory |
| Provider | Streaming `ModelProvider` with error classes and usage |
| Tool registry | Explicit names/schemas and capability checks before registration |
| Sandbox | One writable owner per workspace; commit/atomicity where required |
| Cancellation | User-text interrupt plus a durable stop path |
| Recovery | Settle unanswered tool calls and pending choices on restart |
| Event DTO | Serialize `AgentEvent`/`ReplaySnapshot` for the UI |
| Credentials | OS keychain/Keystore or runtime-provided secret; never bundled |
| Background | Foreground service/timer policy for long turns |

Desktop and Android have the same agent semantics. Do not fork the runtime per platform.

## Browser architecture

### Crate surface today

`infinity-wasm` exports four turn/probe functions and one sandbox class; it does not export a live agent/session handle.

| Export | Current behavior |
|---|---|
| `run_smoke_turn(prompt)` | Runs one full local system with a mock provider and returns the final text |
| `run_openai_compatible_turn(...)` | One buffered OpenAI-compatible text request; no stream/tools/usage |
| `state_probe()` / `history_probe()` | IndexedDB round-trip proofs |
| `sandbox_capabilities()` | Backend/code/command capabilities |
| `BrowserSandbox` | OPFS snapshot restore, shell/files, persist, quota health |

Native-parity gaps, evidence, and priorities are in [`docs/docs/WASM/infinity-wasm-gap-audit.md`](../../../docs/docs/WASM/infinity-wasm-gap-audit.md).

### Target browser topology

**LF-D4:** one writer per durable resource. This is the external consumer topology.

```mermaid
flowchart LR
  UI["External browser UI"]
  Agent["Agent worker<br/>WASM agent core"]
  DB["DB worker<br/>sole SQLite/OPFS writer"]
  Sandbox["Sandbox worker<br/>MemoryFs + OPFS workspace"]
  Tool["Tool worker(s)<br/>bounded WASM"]
  Provider["Model provider"]
  Sync["Optional sync coordinator"]
  Relay["Optional relay"]

  UI <-->|commands / AgentEventDto| Agent
  Agent <-->|SQLite RPC| DB
  Agent <-->|FS RPC| Sandbox
  Agent <-->|execute/result| Tool
  Agent <-->|streaming HTTP| Provider
  Agent --> Sync
  Sync <-->|cursors / events| DB
  Sync -. optional .-> Relay
```

Responsibilities:

| Component | Owns | Must not do |
|---|---|---|
| UI | DOM, rendering, commands | Open OPFS or own conversation truth |
| Agent worker | Turn loop, provider, tool dispatch, cancellation | Open SQLite/OPFS handles |
| DB worker | SQLite connection, migrations, cursors | Run model turns |
| Sandbox worker | One workspace, `MemoryFs`, Web Lock, persist | Serve two writers for one workspace |
| Tool worker | Foreign WASM execution with memory/fuel/time caps | Access host FS/network directly |
| Sync coordinator | Push/pull/lease/backoff | Write DB directly |

### Required browser host API

The consumer must add the layer that `infinity-wasm` does not provide:

| Operation | Required semantics |
|---|---|
| `openThread(id)` | Load durable thread or create with caller-supplied id |
| `subscribe(thread)` | Register fan-out + return `ReplaySnapshot` atomically |
| `send(thread, text)` | Enqueue input with dedup id; return after acceptance |
| `stop(thread)` | Durable stop; settle pending calls; cancel stream |
| `answerChoice(choiceId, index)` | Persist/route response |
| `cancelSubscription(toolCallId)` | Verify ownership and remove |
| `compact(thread)` | Enqueue manual compaction |
| `event DTO` | Serialize text/thinking/tool/choice/usage/errors, not trait objects |

### WASM boundary rules

- Use a serde DTO; never return `AgentEvent` or trait objects from wasm-bindgen.
- Use JSON-compatible maps/objects or generated TypeScript types; verify `serde_wasm_bindgen` output shape.
- Use `Uint8Array`/transferables for bytes.
- Every RPC has request id, timeout, bounded queue, and typed error.
- Subscribe/replay registration must be atomic to avoid a gap between snapshot and stream.
- No direct SQLite/OPFS handles outside the DB worker.

### Browser worker startup

1. DB worker opens/migrates.
2. Agent worker loads the thread and tool config.
3. Sandbox worker opens/restores the workspace under its Web Lock.
4. UI subscribes and receives `ReplaySnapshot`.
5. Turn commit writes history + event + usage in one DB transaction.
6. Sandbox persists at a boundary and reports quota/generation.
7. Restart recovery runs before accepting new input.

## infinity-wasm gap register

| Gap | Consequence | Required work |
|---|---|---|
| No stable session API | Every exported turn creates a new thread | Durable `openThread`/subscribe/send/stop API |
| No serialized event stream | Tool calls, thinking, choices, usage invisible | `AgentEventDto` + replay fan-out |
| Buffered provider | No streaming, tools, images, usage, reasoning | Real SSE/tool provider adapter |
| No callback ingress | RAP async results cannot enter | Direct local tools; RAP only with new seam |
| No sandbox tool bridge | `BrowserSandbox` unreachable by model | Direct `Tool` adapters over worker RPC |
| No workspace lease/generation | Two handles can overwrite | Handle-lifetime lock or generation check |
| Store contract deviations | O(n) append, ignored choice, no stop/migrations | Append-only schema and contract fixes |
| No usage persistence | Context/compaction/spend lost on reload | Per-round usage table |
| No MCP consumer | MCP tools unavailable | Consumer-owned HTTP MCP toolset |
| Stale package | Artifact has no `BrowserSandbox` | Rebuild/publish current package |
| Disabled features | No `js`/`jq`/`vcs` | Capability-gate; explicit builds |
| WebKit OPFS absent | Persistence unavailable | Capability detection, non-OPFS core |

## Pluggable filesystem

| Platform | FS | Construction | Durability | Isolation |
|---|---|---|---|---|
| Browser | `MemoryFs` + OPFS | `MemoryFs::new()` + `restore(snapshot)` | Explicit incremental `persist()`; manifest backup; typed quota | Web Lock per workspace; no process isolation |
| Android | `CapFs` | `CapFs::open_in(app_data_dir)` | Atomic write + `commit()` file/parent fsync | Descriptor isolation + SELinux |
| Desktop | `CapFs` | `CapFs::open_in(data_dir)` | Atomic write + `commit()` | Descriptor isolation; process isolation only with `sandbox-local` |

Rules:

1. One writable owner per workspace.
2. Hold a snapshot lease around capture/persist.
3. Persist at turn/command boundaries, not per write.
4. Surface `StorageQuota` and health to the UI.
5. `MemoryFs::commit()` is not durable; only OPFS persistence is.
6. Do not expose repo/VCS tools on `EmbeddedBackend`; `detect_mode` is `None`, `push_sandbox` errors, squash is unsupported.

## Service topology

| Service | Browser | Android | Desktop |
|---|---|---|---|
| Model HTTPS | Fetch/CORS | Portable TLS | Native TLS/rig/Bedrock |
| Sync relay | Optional | Optional | Optional |
| RAP callback | No native listener | In-process/loopback | Loopback |
| MCP stdio | Not possible | Only with process capability | Yes |
| MCP HTTP | If CORS/TLS permit | Yes with host client | Yes |
| Process tools | No | Explicit native payload only | Explicit capability |

## Verified platform limits

- **WebKit:** some builds expose no `navigator.storage`; OPFS must be capability-detected.
- **Browser:** no processes; `execute_code` is off by default; browser package currently omits `js`/`jq`/`vcs`.
- **Android:** no arbitrary app-data `exec`; platform TLS may require the portable client.
- **Desktop:** process tools require an explicit sandbox policy.
- **All:** `sandbox-embedded` confines paths and commands, not OS capabilities. Hostile code needs a supervised runtime.

## Verification requirement

**Yes, integration tests are required before claiming platform completeness.** The current proof is component plus conformance coverage:

- Native agent semantics: 108 core tests.
- Browser crate: 6 tests for stores/timer/sandbox, not a full host.
- `infinity-conformance`: 3/3 pass on Linux, physical Android, and Firefox/WASM, covering streaming/usage, a sync tool round-trip, and interruption.
- Still absent: durable restart, sandbox execution, real provider HTTP, sync, compaction, MCP, and UI.

The native scenarios are implemented once in `crates/infinity-conformance` and run as the same artifact on desktop and physical Android; the WASM variant uses the same scenario functions with IndexedDB stores. Details and the next matrix are in [Feature inventory](01-feature-inventory.md#verification-baseline) and [Roadmap](07-roadmap.md#phase-0--contract-baseline).

## Acceptance criteria

- Each platform starts the agent with zero network.
- One writer owns the durable store and one writer owns a sandbox workspace.
- Reload/restart restores thread, choices, usage, and dirty sandbox state.
- Desktop and Android produce the same `SessionView` and token aggregates.
- A tool call is durable before dispatch to any executor.
- Unsupported capabilities are reported, not silently emulated.
