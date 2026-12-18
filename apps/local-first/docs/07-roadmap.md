> **Dependency-ordered roadmap for external local-first consumers.**
> Maps crate and host gaps to work packages with acceptance tests.
> No prototype application is a deliverable; Android and desktop share the native runtime, browser is the separate WASM path.

## Ownership

| Owner | Scope |
|---|---|
| **Fork** | Portable runtime, traits, protocols, sandbox, browser adapter surface, contracts/tests |
| **Consumer** | UI, packaging, stable host, durable database, credentials, platform permissions, workers |

The target apps are outside this repository.

## Principles

1. One agent loop: `infinity-agent-core`; consumers only integrate.
2. One local database and one writer per resource.
3. One event DTO across browser/Android/desktop.
4. Local tools direct; RAP only for remote/process toolsets.
5. No required server; sync is optional.
6. Every durable operation is transactional and restart-tested.
7. Capability gaps are explicit, never silently emulated.
8. No platform is marked complete without an integration run.

## Dependency graph

```mermaid
flowchart TB
  P0["Phase 0<br/>contracts + portable integration harness"]
  P1["Phase 1<br/>canonical store + DTOs"]
  P2["Phase 2<br/>stable host + streaming"]
  P3["Phase 3<br/>local sandbox tools"]
  P4["Phase 4<br/>optional sync"]
  P5["Phase 5<br/>MCP + provider auth"]
  P6["Phase 6<br/>usage + compaction"]
  P7["Phase 7<br/>consumer packaging + hardening"]

  P0 --> P1 --> P2 --> P3
  P1 --> P4
  P2 --> P5
  P2 --> P6
  P3 --> P7
  P4 --> P7
  P5 --> P7
  P6 --> P7
```

## Phase 0 — contracts and integration baseline

Goal: freeze the interfaces and prove the shared native path before building UI.

| ID | Owner | Work item | Acceptance |
|---|---|---|---|
| P0.1 | Fork | Define `AgentEventDto`, `ReplaySnapshotDto`, `UserChoiceDto`, `UsageDto`, capability DTO. | Serde round-trip; no trait objects in WASM returns |
| P0.2 | Fork | Define stable host operations: open/create thread, send, subscribe, stop, answer choice, select model, compact. | Compile-level contract; consumer can implement without inventing APIs |
| P0.3 | Fork | Freeze sync payloads for tool calls/results, chunks, state changes, usage, choices, subscriptions. | Versioned payload table; unknown version rejected |
| P0.4 | Fork | Fix `infinity-wasm` store semantics: replace choice, stopped state, bounds, append-only rows, migrations. | Browser tests match in-memory semantics |
| P0.5 | Fork | Rebuild/publish current wasm package; add artifact export test. | Artifact test fails on stale package |
| P0.6 | Fork | Add a portable integration harness: mock streaming turn, usage, direct tool, cancellation. **Implemented** in `crates/infinity-conformance`. | 3/3 pass on Linux, physical Android, and Firefox/WASM |
| P0.7 | Fork | Add versioned `wasm-bindgen` tooling to the test gate. | Browser tests execute from a clean checkout |
| P0.8 | Consumer | Establish one native host runtime + one SQLite database. | Force-stop/reload preserves agent state |
| P0.9 | Fork | Extend conformance with durable restart once a portable native store exists. | Native and browser restart preserve history, choices, usage |

**Exit:** shared native path is exercised once on desktop and Android; browser path has a real host contract and passing tests. Restart, sandbox tools, sync, and UI remain separate phases.

## Phase 1 — canonical local store

| ID | Owner | Work item | Acceptance |
|---|---|---|---|
| P1.1 | Fork | Validate canonical schema and migration fixtures from [Storage](06-storage-and-sync.md#canonical-local-schema). | Native/browser DDL equivalent |
| P1.2 | Consumer | Implement SQLite projections and event log. | Same tables/version on all platforms |
| P1.3 | Consumer | Implement `ConversationStore`/`StateStore` transactionally. | Core trait tests pass; O(new rows) append |
| P1.4 | Consumer | Migrate existing IndexedDB/JSON/event data. | Counts, ids, summaries, choices checksum match |
| P1.5 | Consumer | Add delete, retention, stopped state. | Delete leaves no orphan projections |
| P1.6 | Consumer | Persist per-round usage in the same turn transaction. | No history/usage split on crash |

**Exit:** a turn survives restart on every platform with one source of truth.

## Phase 2 — stable host and streaming provider

| ID | Owner | Work item | Acceptance |
|---|---|---|---|
| P2.1 | Fork | Add stable browser host API: open, subscribe, send, stop, replay, choice. | One named thread survives multiple calls/reload |
| P2.2 | Fork | Implement streaming browser provider: SSE, tool calls, images, reasoning, usage, errors, model metadata. | Mock and real endpoint emit multiple chunks/tool calls |
| P2.3 | Fork | Add tool registration and direct execution from the browser host. | Tool result reaches history and UI |
| P2.4 | Consumer | Native Android host: current-thread runtime + LocalSet + SQLite + Tauri DTOs. | Streaming chat survives force-stop |
| P2.5 | Consumer | Native desktop host with the same renderer/DTO; daemon optional. | Same turn as Android |
| P2.6 | Fork/Consumer | Subscription fan-out + atomic `ReplaySnapshot`. | Late subscriber sees partial turn and choices |
| P2.7 | Fork/Consumer | Stop/cancel + startup recovery. | Pending calls settle; restart offers retry/discard |
| P2.8 | Fork | Persist input batch before model invocation or add deterministic retry. | Provider failure cannot lose input |

**Exit:** streaming, durable, cancellable turns on browser, Android, desktop.

## Phase 3 — local sandbox tools

| ID | Owner | Work item | Acceptance |
|---|---|---|---|
| P3.1 | Fork | Direct `LocalSandboxTool` adapters matching `sandbox-tools` names/schemas. | No RAP callback required |
| P3.2 | Fork | Exact-once `edit_file`, capability flags, typed unsupported results. | Repo tools absent on embedded backend |
| P3.3 | Fork | Preserve display segments/images and bound result size. | Diff/image survives replay |
| P3.4 | Consumer | Browser sandbox worker + handle-lifetime lease + generation-checked persist. | Two tabs cannot overwrite; reload restores files |
| P3.5 | Consumer | Android `CapFs` + optional wasmi; desktop `CapFs`/process policy. | Tools work; hostile code bounded |
| P3.6 | Consumer | Quota/persistence UX. | Failure preserves previous generation and warns |

**Exit:** model can read/write/search/execute on all platforms with explicit capabilities.

## Phase 4 — optional cross-device sync

| ID | Owner | Work item | Acceptance |
|---|---|---|---|
| P4.1 | Fork | HLC + deterministic ordering; relay position retained for cursors. | Clock skew cannot reorder causal events |
| P4.2 | Fork/Consumer | Unified event schema; cursor transactions; outbox/backoff. | Same row shape; no full-log re-push |
| P4.3 | Consumer | Browser sync through DB worker with auth/fence. | Stale fence surfaced; no direct DB writes |
| P4.4 | Consumer | Local + relay lease enforcement. | Superseded device stops writing |
| P4.5 | Consumer | Pagination, snapshot apply, migration. | New device resumes from snapshot + tail |
| P4.6 | Fork | Relay auth/CORS/version/fence tests. | Unauthenticated/stale push rejected |

**Exit:** two devices share a session with a lease; one device works offline.

## Phase 5 — MCP and provider auth

| ID | Owner | Work item | Acceptance |
|---|---|---|---|
| P5.1 | Fork | Injectable MCP HTTP/tls and browser-safe transport. | HTTP MCP list/invoke on all platforms |
| P5.2 | Consumer | MCP config + toolset registry. | Per-thread tools resolved and cached |
| P5.3 | Consumer | Credentials: OS keychain/Keystore or session-only browser. | No keys in logs/persisted page state |
| P5.4 | Consumer | Provider auth UX (API key first; OAuth only where defined). | Refresh/logout errors surfaced |
| P5.5 | Consumer | Tool OAuth/user-choice callback path. | Response reaches server |
| P5.6 | Fork | Replace silent empty provider success with structured errors. | Malformed 200 fails visibly |

**Exit:** provider/MCP parity with explicit credential and callback contracts.

## Phase 6 — usage and compaction

| ID | Owner | Work item | Acceptance |
|---|---|---|---|
| P6.1 | Fork | Add reasoning tokens and preserve cached tokens to clients. | Round-trip tests |
| P6.2 | Fork | Per-round usage + per-step aggregate DTO. | Sync-tool rounds are distinct |
| P6.3 | Consumer | Persist ledger + context occupancy. | Restart preserves both |
| P6.4 | Consumer | Manual compact + context-percentage UI. | 75% uses latest occupancy, not sum |
| P6.5 | Consumer | Export/import conversation/state/usage. | No model replay |
| P6.6 | Consumer | Retention/GC for usage and stale threads. | Bounded DB growth |

**Exit:** context and spend trustworthy across restart, platform, and compaction.

## Phase 7 — packaging and hardening

| ID | Owner | Work item | Acceptance |
|---|---|---|---|
| P7.1 | Consumer | Browser packaging/update/persistence request. | Reload/update preserves data |
| P7.2 | Consumer | Android foreground service, durable timers, notifications. | Screen-off turn survives |
| P7.3 | Consumer | Desktop packaging. | No required daemon |
| P7.4 | Consumer | Security: tool capabilities, paths, credentials, CSP. | No ambient FS/network from untrusted tools |
| P7.5 | Consumer | Performance: pagination, indexes, batching, backpressure. | 10k-message thread responsive |
| P7.6 | Fork/Consumer | Chaos tests at every commit boundary. | No lost input or duplicate turn |
| P7.7 | Fork/Consumer | Cross-platform conformance suite. | Same view/transcript/token output |
| P7.8 | Fork | Docs/decision audit. | Every feature shipped or explicitly unsupported |

## Gap-to-phase map

| Gap | Phase |
|---|---|
| No stable session/event API | P0/P2 |
| Browser provider not streaming/tool-aware | P2 |
| Store contract deviations and O(n) append | P0/P1 |
| No portable native durable store | P1 |
| No local sandbox tool bridge | P3 |
| No workspace lease/generation | P3 |
| No sync HLC/auth/fence/pagination | P4 |
| No MCP browser path | P5 |
| No provider credential storage | P5 |
| No per-round usage/compaction | P6 |
| No cross-platform conformance | P0/P7 |
| WebKit OPFS capability | P0/P7 |
| No durable background/timers | P7 |
| Stale wasm package | P0 |

## Critical path

```text
P0 contracts + portable integration harness
  → P1 canonical store
  → P2 stable host + streaming
  → P3 local tools
  → P4 sync
  → P5 MCP/auth
  → P6 usage/compaction
  → P7 consumer packaging
```

Do not add sync before the store is durable. Do not add sandbox tools before the host can stream calls and append results.

## Verification gate

A platform is not done until the [portable integration matrix](01-feature-inventory.md#recommended-portable-integration-matrix) passes there:

- Desktop and Android: same native artifact, plus Android-specific storage/TLS/process adapters on a device.
- Browser: WASM variant in Chromium/Firefox; WebKit only with capability detection.
- Every scenario survives process/page restart.
- A tool call is durable before dispatch.
- Usage/context survives reload.
- Unsupported features report a typed error.

## Risks and mitigations

| Risk | Mitigation |
|---|---|
| Two stores diverge | One transaction for messages + event + usage |
| WASM host gaps hidden by a demo | Contract tests + parity audit |
| Browser OOM | Dedicated workers, bounded snapshots, incremental history |
| OPFS quota/eviction | Typed quota, backup manifest, persistence request, UI warning |
| Android process death | Durable input batch, recovery pass, foreground service |
| Duplicate execution after retry | Dedup ids + lease/fence + idempotent event ids |
| Missing provider usage | Mark unmetered; never invent zero |
| Sandbox escape | Path confinement only; supervised runtime for hostile code |
| MCP/TLS differences | Inject host client; capability-gate stdio |
| Schema migration loss | Versioned migrations, backup, read-only old DB |

## Definition of done

| Consumer | Done means |
|---|---|
| Browser | Named thread, streamed turn, tool execution, reload with history/usage/choices, optional sync |
| Android | Same without server; force-stop preserves state; native tools; background turn |
| Desktop | Same with packaged UI; process tools explicit; daemon optional |

## First sprint

1. P0.1–P0.3: freeze DTO/host/payload contracts.
2. P0.6: portable integration harness for a mock turn, tool, and cancellation. P0.9 adds restart after the native store exists.
3. P0.4/P0.5: fix store semantics and publish the wasm package.
4. P1.1/P1.3: canonical schema and transactional projections.
5. P2.1/P2.2: stable browser host and streaming provider.

The agent runtime is capable. The work is making the host contracts honest and proving them on native and WASM.
