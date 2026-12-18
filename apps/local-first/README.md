> **Local-first Infinity harness blueprint for external consumer apps.**
> Documents the crate and protocol seams for browser, Android, and desktop, with no required server.
> Target apps live outside this repository; prototype applications are explicitly out of scope and are not used as evidence.

## Documents

| Order | Document | What it answers |
|---|---|---|
| 1 | [Feature inventory](docs/01-feature-inventory.md) | What the crate surface provides, per platform, and what a consumer must build |
| 2 | [Tool inventory](docs/02-tool-inventory.md) | Every model-callable tool, its contract, and its local execution path |
| 3 | [Turn lifecycle](docs/03-turn-lifecycle.md) | The exact event-by-event state machine, cancellation, deferral, subscriptions, and compaction |
| 4 | [Token accounting](docs/04-token-accounting.md) | What usage exists, where it is lost, and the ledger needed per turn and thread |
| 5 | [Platform architecture](docs/05-platform-architecture.md) | Native versus WASM hosts, worker topology, and the pluggable FS boundary |
| 6 | [Storage and sync](docs/06-storage-and-sync.md) | Canonical local schema, projections, snapshots, ordering, and optional sync |
| 7 | [Roadmap](docs/07-roadmap.md) | Dependency-ordered crate and consumer work with acceptance criteria |

## Status vocabulary

| Mark | Meaning |
|---|---|
| ✅ | Crate capability implemented and exercised by tests or a documented device/browser run |
| ◐ | Code exists, but it is disconnected, incomplete, platform-limited, or requires a consumer host store |
| — | Absent from that platform or not implemented |

Platform means the execution target an external consumer builds:

- **Browser:** `wasm32-unknown-unknown`, a dedicated worker, IndexedDB/OPFS, Web Locks; no processes.
- **Android:** native Rust, app-private storage, portable TLS, `CapFs`; no arbitrary `exec` from app data.
- **Desktop:** native Rust and `CapFs`; Windows/macOS/Linux process/tool policy.

Android and desktop share the same agent runtime, provider protocol, sandbox filesystem abstraction, and most tools. Their differences are platform adapters, not agent logic.

## What exists in the crate surface

- The portable agent runtime is implemented: `AgentSystemBuilder::new_local`, the local driver/router, thread state, dedup, streaming events, sync/async tools, subscriptions, deferral, compaction, replay, and usage events in [`crates/infinity-agent-core`](../../crates/infinity-agent-core/src/lib.rs).
- Browser durable stores exist as `IndexedDbConversationStore` and `IndexedDbStateStore` in [`crates/infinity-wasm`](../../crates/infinity-wasm/src/lib.rs).
- The embedded sandbox exists across browser, Android, and desktop in [`crates/sandbox-embedded`](../../crates/sandbox-embedded/src/lib.rs).
- Provider/RAP/MCP protocols and adapters exist in the workspace crates, with native and WASM feature gates.
- No supported external consumer host exists in this repository. The target consumer must own UI, stable session identity, durable host storage, credentials, packaging, and platform permissions.

The central gap is host integration:

```text
agent runtime ──✗── stable consumer API
sandbox       ──✗── model-callable local tools
durable store ──✗── canonical cross-platform schema
token usage   ──✗── durable per-round ledger
browser crate ──✗── full native-equivalent surface
```

## `infinity-wasm` is not a full native-equivalent host

The native-parity audit is [`docs/docs/WASM/infinity-wasm-gap-audit.md`](../../docs/docs/WASM/infinity-wasm-gap-audit.md). Current limits an external browser consumer must design around:

- No stable thread/session API; exported turns return one final string.
- No serialized `AgentEvent` stream, replay, subscriptions, stop control, choices, or OAuth surface.
- No streaming provider, tool-call transport, images, reasoning, or token usage in the browser adapter.
- No direct sandbox tools or browser callback ingress for RAP.
- IndexedDB appends rewrite the full record; duplicate choices are ignored; stopped state, migrations, delete, and usage persistence are absent.
- `BrowserSandbox` source exists, but the crate package is stale and the sandbox has no agent tool bridge or handle-lifetime workspace lease.
- Browser builds disable `js`, `jq`, and `vcs`; WebKit builds without `StorageManager` cannot use OPFS.

Integration details are in [Feature inventory](docs/01-feature-inventory.md), [Platform architecture](docs/05-platform-architecture.md), and [Roadmap](docs/07-roadmap.md).

## Verification status

| Check | Current result | Proves |
|---|---|---|
| `cargo test -p infinity-agent-core --lib` | 108 passed | Native agent semantics |
| `cargo test -p infinity-wasm --target wasm32-unknown-unknown` | 6 passed in headless Firefox | Browser stores, timer, sandbox persistence |
| `cargo check -p sandbox-embedded --target aarch64-linux-android` | Pass | Sandbox compiles for Android |
| `cargo check -p infinity-agent-core --target aarch64-linux-android` | Pass | Agent core cross-compiles |
| `infinity-conformance` native | 3/3 pass on Linux and physical Android | Streaming + usage, sync tool round-trip, interrupt |
| `infinity-conformance` WASM | 3/3 checks pass in headless Firefox | Same scenarios over IndexedDB stores |
| Durable restart / sandbox tools / sync / UI | Missing | Not yet part of the conformance suite |
| External consumer integration | Missing | No target app exists in this repo |

Browser tests require `wasm-bindgen-test-runner` `0.2.126` to match `Cargo.lock`; with it, 6 tests pass in headless Firefox. A newer runner fails before executing the tests. This version alignment belongs in the integration gate.

## Canonical architecture

```mermaid
flowchart LR
  UI["External consumer UI"]
  Host["Agent host<br/>infinity-agent-core local driver"]
  Provider["Model provider<br/>streaming API"]
  Tools["Tool registry<br/>core + sandbox + MCP"]
  Store["Durable local store<br/>event log + projections"]
  Sandbox["Sandbox host<br/>CapFs/MemoryFs + OPFS"]
  Sync["Optional sync<br/>lease + push/pull"]

  UI -->|commands / subscriptions| Host
  Host -->|AgentEvent DTO| UI
  Host <--> Provider
  Host --> Tools
  Tools <--> Sandbox
  Host <--> Store
  Store <--> Sync
  Sync -. optional network .-> Relay["Relay / peer"]
```

The host is native Rust on Android/desktop and Rust-compiled-to-WASM in a browser worker. The UI never owns conversation truth.

## Binding design decisions

These decisions are not settled by the crate surface. The linked documents specify the consumer implementation.

| ID | Decision | Recommendation |
|---|---|---|
| LF-D1 | Source of truth | One append-only event log per local database is authoritative; conversation/state tables are transactional projections for `ConversationStore`/`StateStore`. |
| LF-D2 | Agent events across WASM | Add a serde DTO for `AgentEvent`, `ReplaySnapshot`, `UserChoice`, and usage; do not expose trait objects. |
| LF-D3 | Local tool transport | Direct `Tool` adapters over `SandboxExecutor`/`BrowserSandbox`; RAP only for remote/process toolsets. |
| LF-D4 | Browser worker ownership | One DB worker owns SQLite/OPFS writes; one agent worker owns turns; one sandbox worker owns each writable workspace. |
| LF-D5 | Turn usage | Persist per-model-round usage; expose context occupancy and cumulative spend separately. |
| LF-D6 | Ordering | Keep relay `position` for cursor order; add a deterministic HLC for local events. |
| LF-D7 | Optional server | The harness works with zero network; sync is optional. |
| LF-D8 | Sandbox persistence | Persist after a turn/command boundary, under the workspace lock, and surface quota errors. |
| LF-D9 | Stop/cancel | A durable stopped state must settle or mark dangling calls, not only interrupt a stream. |
| LF-D10 | WebKit coverage | Treat OPFS as a capability; report persistence unavailable when `StorageManager` is missing. |

## Non-goals

- Building or repairing prototype apps as the product.
- Replacing `infinity-agent-core` with a second agent loop.
- Making RAP or HTTP mandatory inside one device.
- Treating `sandbox-embedded` as an OS jail.
- Calling the cooperative Boa runtime a heap sandbox.

## Source map

| Surface | Source |
|---|---|
| Agent system and local driver | [`crates/infinity-agent-core/src/system/mod.rs`](../../crates/infinity-agent-core/src/system/mod.rs), [`system/local/driver.rs`](../../crates/infinity-agent-core/src/system/local/driver.rs) |
| Event processor and history | [`crates/infinity-agent-core/src/event_processor.rs`](../../crates/infinity-agent-core/src/event_processor.rs) |
| Observable events | [`crates/infinity-agent-core/src/system/events.rs`](../../crates/infinity-agent-core/src/system/events.rs) |
| Store traits | [`crates/infinity-agent-core/src/traits.rs`](../../crates/infinity-agent-core/src/traits.rs) |
| Tool trait and built-ins | [`crates/infinity-agent-core/src/tools/mod.rs`](../../crates/infinity-agent-core/src/tools/mod.rs) |
| Browser stores and WASM host | [`crates/infinity-wasm/src/conversation_store.rs`](../../crates/infinity-wasm/src/conversation_store.rs), [`state_store.rs`](../../crates/infinity-wasm/src/state_store.rs), [`sandbox.rs`](../../crates/infinity-wasm/src/sandbox.rs) |
| WASM native-parity audit | [`docs/docs/WASM/infinity-wasm-gap-audit.md`](../../docs/docs/WASM/infinity-wasm-gap-audit.md) |
| Embedded sandbox | [`crates/sandbox-embedded/src/lib.rs`](../../crates/sandbox-embedded/src/lib.rs) |
| Host conformance harness | [`crates/infinity-conformance/README.md`](../../crates/infinity-conformance/README.md) |
| Provider protocol | [`crates/infinity-provider-protocol/src/lib.rs`](../../crates/infinity-provider-protocol/src/lib.rs) |
| RAP protocol | [`crates/rap-protocol/src/lib.rs`](../../crates/rap-protocol/src/lib.rs) |
| MCP bridge | [`crates/infinity-mcp-bridge/src/lib.rs`](../../crates/infinity-mcp-bridge/src/lib.rs) |

The external consumer should start with [Phase 0 and Phase 1](docs/07-roadmap.md#phase-0--contract-baseline), not UI work.
