> **Feature inventory for a complete local Infinity harness.**
> Derived from the crate and protocol surface, not from prototype applications.
> Marks what is implemented, what is platform-limited, and what a consumer host must still build.

> **Scope:** desktop and Android are one native Rust path with platform-specific storage/TLS/process adapters. Browser/WASM is the separate path. The target consumer is an external app outside this repository; no prototype app is treated as shipped evidence.

## Status summary

- The complete agent turn runtime — driver, threads, dedup, tools, subscriptions, compaction, replay, usage events — exists in `infinity-agent-core`.
- Desktop and Android share that runtime. Differences are platform adapters, not agent logic.
- The browser crate is not native-equivalent: it has one-shot turn probes and durable IndexedDB stores, but no stable host API, streaming provider, tool bridge, callback ingress, usage persistence, or MCP consumer.
- No external consumer host exists yet, so “crate capability exists” is not the same as “consumer feature works”.

## Platform model

| Platform | Execution | Shared with | Platform-specific work |
|---|---|---|---|
| Desktop | Native Rust | Agent core, protocols, sandbox | Windows/macOS/Linux FS, process tools, packaging |
| Android | Native Rust | Agent core, protocols, sandbox | `CapFs` atomic path, portable TLS, foreground service, no arbitrary exec |
| Browser | `wasm32-unknown-unknown` | Agent core semantics, provider protocol, sandbox FS traits | Workers, OPFS/IndexedDB, Web Locks, fetch, no process, no tokio timers |

A native integration test written once can run on desktop and on an Android device. The browser needs a separate WASM integration run. [`infinity-conformance`](../../../crates/infinity-conformance/README.md) now covers the core turn/tool/interrupt path on all three; see [Verification baseline](#verification-baseline).

## Inventory

Legend: ✅ crate capability implemented and exercised; ◐ partial, disconnected, or missing a required platform adapter; — absent.

| # | Feature | Browser | Android | Desktop | Evidence / gap |
|---|---|---|---|---|---|
| 1 | Local agent turn runtime | ◐ | ✅ | ✅ | `AgentSystemBuilder::new_local` + driver implement a full turn. Browser exports only one-shot turn functions, not a stable session API. |
| 2 | Stable thread/session API | ◐ | ◐ | ◐ | Core has `ThreadId` and handles. No portable host API exists; each consumer must own one driver per session. |
| 3 | Root/child thread lifecycle | ◐ | ✅ | ✅ | Core `spawn_thread`, close/report/parent-message tools and store traits are implemented. Browser has no exported control surface. |
| 4 | Conversation history persistence | ✅ | ◐ | ◐ | Browser IndexedDB store passes browser tests. Native has in-memory core + daemon JSON, but no canonical portable SQLite store yet. |
| 5 | Dedup / processed ids | ✅ | ◐ | ◐ | Core semantics implemented; IndexedDB persists them. Native consumer store must persist them. |
| 6 | Metadata | ✅ | ◐ | ◐ | Core updates metadata before dedup/OAuth/choice handling. IndexedDB stores it. No portable native store contract. |
| 7 | Streaming text | ◐ | ✅ | ✅ | `TextChunk` and full local driver are native-complete. Browser provider buffers one HTTP response into one chunk. |
| 8 | Thinking/reasoning stream | ◐ | ✅ | ✅ | `ThinkingStarted/Chunk/Ended`; provider reasoning types exist. Browser adapter does not produce reasoning. |
| 9 | Synchronous tools | ◐ | ✅ | ✅ | In-process `Tool::execute_synchronous`; browser host does not expose tool registration. |
| 10 | Asynchronous RAP tools | ◐ | ✅ | ✅ | Native RAP invocation/callback bridge is implemented; browser has no callback ingress. |
| 11 | Subscriptions | ◐ | ✅ | ✅ | Core tracking, synthetic events, deferral, child spawning. No browser callback/tool producer. |
| 12 | Tool-call cancellation | ◐ | ✅ | ✅ | Core notifier + result injection. Browser has no notifier. |
| 13 | User-text interrupt | ◐ | ✅ | ✅ | Local driver cancels and flushes partial text. No browser control API; no explicit stop without a message anywhere. |
| 14 | Pending tool-call interruption | ◐ | ✅ | ✅ | Core injects an interrupted result and dismisses choices. Consumer UI still needed. |
| 15 | User choices | ◐ | ✅ | ✅ | Core persists choices before emitting. Browser has no exported choice API. |
| 16 | Tool-server OAuth | ◐ | ✅ | ✅ | OAuth input/event types and callback handling exist natively. Browser callback ingress is absent. |
| 17 | Manual compaction | ◐ | ✅ | ✅ | Synthetic compaction is implemented. Browser has no command; consumer UI needed on all platforms. |
| 18 | Auto-compaction | ◐ | ✅ | ✅ | Driver uses latest `Usage.total_tokens` and 75% threshold. Requires reliable usage. |
| 19 | Compaction summaries / ancestor history | ✅ | ✅ | ✅ | `ConversationStore` summary methods and ancestor loading are implemented. |
| 20 | Replay snapshot on subscribe | ◐ | ✅ | ✅ | Core snapshot + attach protocol. Browser API does not expose subscriptions. |
| 21 | Durable export/import | ◐ | ◐ | ◐ | In-memory store exposes parts; daemon JSON exists. No portable cross-platform format. |
| 22 | Token usage to client | ◐ | ◐ | ◐ | `Usage` is emitted; daemon persists last total. No standard per-round ledger or browser usage. |
| 23 | Per-turn/message token attribution | — | — | — | Not implemented. Only the last `Final` per step survives. |
| 24 | Model selection | ◐ | ◐ | ◐ | Daemon catalog exists; core `ModelSource` allows selection. No portable UI/catalog. |
| 25 | Provider streaming with tools/images | ◐ | ✅ | ✅ | Protocol supports all; rig/Bedrock adapters implement them. Browser adapter supports text only. |
| 26 | Provider authentication | ◐ | ◐ | ◐ | No provider auth abstraction. Native uses env/profile clients; browser uses a per-call key. |
| 27 | MCP discovery/invocation | ◐ | ✅ | ✅ | `infinity-mcp-bridge` supports stdio and HTTP; browser has no consumer. |
| 28 | Sandbox filesystem | ✅ | ✅ | ✅ | `BrowserSandbox`/OPFS, native `CapFs`, snapshots and quota. |
| 29 | Sandbox as model tools | — | ◐ | ✅ | Native `sandbox-tools` RAP server exists; embedded backend has no RAP adapter. No browser bridge. |
| 30 | Local shell | ✅ | ✅ | ✅ | Embedded shell, feature-dependent `jq`/`vcs`. |
| 31 | Code execution | — | ✅ | ✅ | Boa behind `js`; browser ships it off. Cooperative limits, not heap isolation. |
| 32 | VCS (`git`/`jj`) | — | ✅ | ✅ | Embedded VCS feature is native-capable; browser build disables it. |
| 33 | Image/content segments | ◐ | ✅ | ✅ | Provider/protocol and display segments support images; browser provider drops them. |
| 34 | Offline event log + sync | ◐ | ◐ | ◐ | Core has no sync implementation. Treat replication as consumer work against the storage/sync contract. |
| 35 | Leases/fencing | ◐ | ◐ | ◐ | No supported lease implementation in the target crate set; design and implementation are consumer work. |
| 36 | Schema migrations | — | — | — | IndexedDB version 1; native stores have no shared migration story. |
| 37 | Host UI | — | — | — | External consumer responsibility. |
| 38 | Background/notifications | — | ◐ | ◐ | Platform host work; Android foreground service is required for long turns. |
| 39 | Observability | ◐ | ◐ | ◐ | `tracing` exists; no portable event/telemetry contract. |
| 40 | Permissions/approvals | ◐ | ◐ | ◐ | RepoState/grant fields exist; consumer UI/policy required. |

## Verification baseline

These are the tests that currently exist. They prove components, not a complete consumer.

| Check | Result | What it actually proves |
|---|---|---|
| `cargo test -p infinity-agent-core --lib` | 108 passed | Native agent runtime semantics: turns, tools, subscriptions, compaction, interruptions |
| `cargo test -p infinity-wasm --target wasm32-unknown-unknown` | 6 passed in headless Firefox | Browser IndexedDB stores, timer, and `BrowserSandbox` persistence — **not** a full agent host |
| `cargo check -p sandbox-embedded --target aarch64-linux-android` | Pass | Embedded sandbox compiles for Android |
| `cargo check -p infinity-agent-core --target aarch64-linux-android` | Pass | Core runtime cross-compiles |
| `infinity-conformance` native | 3/3 passed on Linux and physical Android | Streaming + usage, sync tool round-trip, user interrupt |
| `infinity-conformance` WASM | 3/3 checks passed in headless Firefox | Same scenarios with IndexedDB conversation/state stores |
| Sandbox API scenarios | Desktop, physical Android, Chromium/Firefox/WebKit | Cross-platform sandbox only, not agent/store/UI |
| Durable restart | **Not covered** | Native run uses in-memory stores; browser IndexedDB is not reopened in the harness |
| Full consumer integration | **Absent** | No external host exercises sandbox tools, sync, MCP, or UI |

The wasm runner is version-locked: `wasm-bindgen` in `Cargo.lock` is `0.2.126`; using a different `wasm-bindgen-test-runner` prevents execution. This is a test-environment requirement, not an optional nice-to-have.

## Do we need integration tests now?

Yes, before claiming platform completeness. The correct scope is crate-level integration, not any consumer UI.

### What the conformance harness now proves

`crates/infinity-conformance` runs the same scenarios against the native runtime on desktop and Android, and against IndexedDB stores in Firefox/WASM:

| Scenario | Desktop | Android | Browser |
|---|---|---|---|
| Streaming text + usage + replay snapshot | ✅ | ✅ | ✅ |
| Synchronous tool call + result + second model round + persisted history | ✅ | ✅ | ✅ |
| User text interrupts an active stream | ✅ | ✅ | ✅ |
| Durable reload/restart | — | — | — |
| Compaction summary + tail | — | — | — |
| Local sandbox tool execution | — | — | — |
| Settings/choices/dedup across restart | — | — | — |
| Sync lease/push/pull | — | — | — |
| Provider HTTP/TLS | — | — | — |

The native run is one binary; Android cross-compiles the same source. The WASM test uses the same scenario functions with IndexedDB adapters. It does not exercise `infinity-wasm`'s exported host API, sandbox tools, real provider transport, sync, or a durable native store.

### Still missing

- Native durable store and a true process-restart scenario.
- Browser reload/reopen after the agent turn.
- Sandbox execution as the tool under test.
- Compaction, choices, dedup, MCP, OAuth, and sync.
- WebKit and a browser worker boundary.
- External consumer UI.

### Recommended next integration matrix

| Scenario | Desktop | Android | Browser |
|---|---|---|---|
| Tool call → local sandbox execution → result → second model round | Target | Target | Target |
| Reload/restart with history, dedup, choices | Target | Target | Target |
| Compaction summary + tail | Target | Target | Target |
| Sync lease/push/pull | Native-only target | Native-only target | Browser target |
| Provider HTTP/TLS | Native client | Android portable TLS | fetch/CORS |

Write the native scenarios once and run the same artifact on desktop and a physical Android device. Run the WASM variant in Chromium/Firefox. WebKit without `StorageManager` should run only the non-OPFS scenarios and report the missing capability.

### Integration gate

Do not mark a platform ✅ until:

1. The portable scenario binary/test passes on that platform.
2. Durable state survives restart.
3. The event DTO is consumed by a host-side subscriber.
4. A tool result is persisted before dispatch to the model.
5. Usage/context survives restart.
6. Platform-specific limitations are reported, not silently skipped.

Work items are in [Roadmap](07-roadmap.md#phase-0--contract-baseline) and [Platform architecture](05-platform-architecture.md).

## Server-harness features that must not be dropped

- Thread/child spawning and ancestor-tail history.
- Dedup/metadata before side effects.
- Streamed text/thinking, tool calls/results.
- Sync + async tools and callbacks.
- Subscriptions, reports, parent messages.
- User choices and tool OAuth.
- Compaction summaries and child compaction.
- Replay snapshots.
- Usage events and context-window thresholding.
- Retry classification and cancellation.
- MCP adapters and provider model metadata.
