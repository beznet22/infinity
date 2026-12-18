# Plan: local-first consumer foundation before the handoff

## Goal

Make the existing desktop/Android/browser archetype a safe, reusable foundation for a consumer app replacing its agent runtime. A session must have a stable caller-owned identity, preserve the agent's actual model context across a runtime restart, drive real model turns from its UI/log, and refuse unauthorized or stale local writes. The result will then get a verified consumer-app handoff in `docs/docs/WASM/HANDOFF.md`.

Scope selected by the user: **Local-first foundation**. No external deployment, Web Push implementation, relay/tenant design, or change to the WhatsApp real-send behavior belongs here.

## Constraints

- Work only in `/home/beznet/Workspace/infinity-hybrid`, branch `feat/wasm-android-hybrid`; keep the root checkout clean on `main`.
- Existing dependencies only: reuse the fork core, rusqlite/serde/uuid/tokio, IndexedDB/OPFS, Tauri, and JS workers. Do not bring `infinity-daemon` into the app or add a fresh storage/model framework.
- Local operation must not need the relay or an API key (use an explicit mock model in the development/test path; no silent fallback to a paid endpoint).
- Native `!Send` agent machinery stays on its own thread/current-thread Tokio runtime + `LocalSet`; browser runs on its worker's `LocalSet`. No unsafe `Send` wrappers.
- Preserve caller/session `ThreadId` across engine restarts using `start_with_observer` and `RunningSystem::{subscribe,send_user_text}`. No generated-thread mapping layer.
- Never log, commit, or bundle provider keys, relay tokens, phone numbers, private conversation transcripts, or local config/credentials.
- Every file read, parse, permission error, storage failure, and lost lease must be returned or logged with context; no silently ignored persistence results. Descriptive `.expect("bug: ...")` instead of `.unwrap()` for invariant failures.
- No UI-only security claims: the renderer is advisory. Writer/lease checks occur in the native command path and browser coordinator.
- Keep verified evidence distinct from compilation checks and tests. Do not claim a desktop GUI/OS matrix or full relay/browser-resume proof without exercising it.
- Conventional commit per chunk, then one push updating PR #1. No switching test devices without asking; no rebuild/restart while WhatsApp pairing is in progress (not part of this work).
- Research and discrepancies are in `.kimchi/docs/consumer-handoff-research.md`. Public APIs verified in `system/local/{router,launch}.rs`, `observer.rs`, `stores.rs`, and `traits.rs`.

## Chunks

### 1. Durable native core-session storage

**Goal:** retain actual model conversation history and core state across a new `AgentSystem`, rather than merely rendering a durable `infinity-sync` log.

**Files Changed:**

- `apps/local-first/Cargo.toml` — add one app-layer workspace crate.
- `apps/local-first/crates/infinity-local-store/Cargo.toml` — existing core, serde, thiserror, async-trait, async-io/tokio, rusqlite and uuid dependencies only.
- `apps/local-first/crates/infinity-local-store/src/lib.rs` — `NativeStore::open(path) -> (SqliteConversationStore, SqliteStateStore, DeviceId)`, one privately owned SQLite connection/schema shared by both persistors.
- `apps/local-first/crates/infinity-local-store/src/conversation.rs` — wrapper around `InMemoryConversationStore`, using its snapshot/restore accessors and one durable row per thread; delegate every `ConversationStore` operation and persist history, `ThreadInfo`, messages with ids, and summaries.
- `apps/local-first/crates/infinity-local-store/src/state.rs` — wrapper around `InMemoryStateStore`'s public `ThreadState`; retain processed ids, metadata, subscriptions and choices.
- `apps/local-first/crates/infinity-local-store/tests/reopen.rs` — store lifecycle and error-path coverage.

**Depends On:** research; no code dependency on later chunks.

**Accept When:**

- Reopening the same native DB with new store handles preserves the same thread root, messages, parent/fresh/compaction metadata, and processed/subscription/choice state; a new root is isolated.
- All write operations return storage errors instead of silently losing data. Corrupt persisted records return contextual errors, never an empty-history success.
- Device identity is not the fixed string `android`; it is generated once and reused. Two runtime handles see the same identity.

**Test Coverage:**

- `cargo test -p infinity-local-store`, including root/history reopen, child/fresh/compaction reopen, processed-dedup reopen, metadata/subscription/choice reopen, invalid thread record, and stable identity.
- Add an injected/open-failure test (without chmod-dependent tests that cannot fail as a privileged user).
- Keep the crate out of the browser build entirely; native compile/testing only.

**Open Questions:** none material. The app-layer SQLite store will wrap the existing in-memory semantic core rather than cloning the daemon implementation.

### 2. Target-neutral local session executor and fail-safe native driver

**Goal:** one minimal reusable core session binding with explicit session identity and production semantics, replacing the probe's random thread per launch and continue-after-lease-loss behavior.

**Files Changed:**

- `Cargo.toml` — add fork-core `infinity-session` workspace member if required by the root's explicit member list, without changing upstream modules.
- `crates/infinity-session/Cargo.toml` and `src/lib.rs` — small generic `LocalSession<C,S>` over `AgentSystemBuilder::new_local(...).start_with_observer`, explicit `ThreadId`, subscription/replay, deduplicated text send, completion collection and explicit shutdown.
- `crates/infinity-session/tests/restart.rs` — model-controlled stable-thread/restart tests using the existing provider mock.
- `apps/local-first/android/src/runtime.rs` — native application coordinator around `LocalSession`, current-thread `LocalSet`, FIFO queue draining, model/provider config, foreground-service lifetime, and `SqliteEventStore` event projection.
- `apps/local-first/android/src/http.rs` — extract the verified portable-TLS and rig client creation, with explicit client type.
- `apps/local-first/android/src/identity.rs` if identity cannot cleanly live in chunk 1's store crate — prefer keeping it in `infinity-local-store`, no new app module unless needed.
- `scripts/check-wasm.bash` — add the new target-neutral crate to the readiness gate.
- `.github/workflows/fork-ci.yml` — execute meaningful native/desktop gates; do not replace old gates.

**Depends On:** chunk 1 for native binaries; generic driver probe can use core in-memory stores for its unit tests.

**Accept When:**

- Two runs of `LocalSession` using the same persisted store and session `ThreadId` cause the second mock-model request to contain the first turn's history. Different sessions do not leak histories. Calls use explicit stable dedup ids.
- A lost `LeaseGuard::renew` terminates the native run with `SyncError::LeaseLost` surfaced as an application error; the caller cannot proceed to append further messages with the obsolete fence. No later queue turn starts.
- Native turn start is lease-protected, the lease heartbeat is shorter than its TTL, and the foreground service starts only while actual work exists. Shutdown/error paths stop renewing and release only the valid held guard.
- The driver returns errors after timeout, provider failure and store failure; no fabricated completion. Queue processing is explicitly bounded (five prompts per drain), and dequeue is never promoted.

**Test Coverage:**

- `cargo test -p infinity-session`, including replay history and multi-session isolation, dedup behavior and shutdown.
- Native tests use a controlled mock provider and an artificial competing lease to prove renewal-loss fails closed. No external provider cost.
- `bash scripts/check-wasm.bash` and a native desktop `cargo check --manifest-path apps/local-first/android/Cargo.toml --lib` after chunk 3's plugin fix.

**Open Questions:** none material. `LocalSession` does not own remote leases or tools; that's an intentional seam, not a partial undocumented reimplementation of core router semantics. It uses the core `RunningSystem` rather than porting `AgentSystem` logic.

### 3. Desktop build gate and real Android/desktop command path

**Goal:** make the archetype compile as a desktop host and use the production local driver instead of startup-only chat probes and unguarded UI mutations.

**Files Changed:**

- `apps/local-first/crates/tauri-plugin-infinity-android/src/desktop.rs` — make unsupported desktop state type/runtime shape consistent with its plugin, or gate the Android-only plugin out of the desktop app entirely. Choose the smallest consistent type-safe fix.
- `apps/local-first/crates/tauri-plugin-infinity-android/src/lib.rs` — only if platform registration/type gating needs adjustment; preserve Android functionality and `Unsupported` desktop behavior.
- `apps/local-first/android/Cargo.toml`, `src/lib.rs`, `src/runtime.rs`, `src/http.rs` — use new store/session/driver, register native commands, retain optional opt-in probes only where useful; remove probe-only in-memory context.
- `apps/local-first/android/dist/index.html` — submit real commands, show pending/error states, and refresh session views after progress/completion rather than always writing to a local display-only log.
- `apps/local-first/android/dist/renderer.js` — keep the generated/shared-file relationship checked in tests or replace with a thin import if bundling permits; never let it drift manually.
- `apps/local-first/android/scripts/device-probe.sh` — align with retained opt-in probes and never print secret-bearing config files.
- `apps/local-first/browser/index.html`, `browser/sync-worker.mjs` — remove the deleted-relay-calling default experiment or replace that side path with the real app entry. No automatic model/remote call on landing.
- `apps/local-first/android/README.md` — describe actual main paths and SDK/NDK input, dropping misleading in-memory-desktop statements.

**Depends On:** chunks 1 and 2.

**Accept When:**

- Host `cargo check --manifest-path apps/local-first/android/Cargo.toml --lib` succeeds (the present four `InfinityAndroid<R>` `E0107` diagnostics are gone).
- Tauri `send` cannot disappear when a queue exists; queued work is drained FIFO with `MessageSent`/`AssistantMessage` projection. UI reflects persistence and reports provider-not-configured/read-only failures rather than falsely implying a completed turn.
- Native `apply_command` checks a fresh local lease state before writes; renderer disabling is not the guard. Unknown `versions` commands cannot fail silently; either implement version-switch projection or return explicit unsupported with its UI entry disabled/labelled.
- `sync_probe` opens the same `<app-data>/sync/events.sqlite` as UI/runtime (not `sync/sync`), and config parsing distinguishes absent optional sync from malformed configuration. No new automatic remote call is introduced.
- OPFS/browser and native identity use no shared constants. Existing Android probe/adapter and WhatsApp command methods still compile.

**Test Coverage:**

- Host desktop `cargo check` and `cargo test --workspace` in the app workspace.
- Command tests for queue+send coexistence, empty text, unknown command, read-only guard and a canonical sync DB path. Integration test with a model controller substitutes for an on-device paid-provider test.
- Build an arm64 debug APK for hardware verification only after host tests. Use the already approved SM-T875 only if still reachable; otherwise stop and report hardware verification unavailable instead of silently attaching another device.

**Open Questions:** hardware availability is runtime-specific. There is no approved non-Linux GUI environment here; native desktop verification is explicitly compile+driver/UI command tests, not a claimed Windows/macOS run.

### 4. Integrate browser Wasm turns, OPFS views, leases and tab ownership

**Goal:** stop treating the separate OPFS demo, relay demo, and Wasm-turn demo as one app. Deliver one browser conversation surface that runs an agent and persists model context and projected session events across a reload.

**Files Changed:**

- `crates/infinity-wasm/src/browser.rs` — use `LocalSession` with durable IDB stores and a caller-supplied stable session/thread; preserve existing mock/OpenAI-compatible exports as needed. Expose a session-history/restart verification API without leaking keys.
- `crates/infinity-wasm/Cargo.toml` — use the new session executor; maintain wasm feature gates/wasmtimer paths.
- `apps/local-first/browser/app/shared-worker.mjs` — new same-origin `SharedWorker` broker: one authority per origin, commands/status, connection identities, session-scoped leases, bounded queue driver, calls into the Wasm session turn.
- `apps/local-first/browser/app/db-worker.mjs` — remain the sole dedicated OPFS connection; support list/load/idempotent append and transactionally guarded lease claim/renew/release, typed errors and cursor-safe local `seq` allocation; no relay URL.
- `apps/local-first/browser/app/agent-worker.mjs` if a separate module worker makes Wasm imports/lifecycle cleaner than embedding it in `shared-worker.mjs` — decide at implementation time and document.
- `apps/local-first/browser/app/app.mjs` and `index.html` — connect to shared worker, show live views from DB, explicit configured/mock model source, progress/error/read-only state. Do not print or persist keys in logs or OPFS.
- `apps/local-first/browser/view/view.js`, `view/test.mjs` and `fixtures/view-golden.json` — preserve shared mirror parity and add browser lease/concurrency fixtures as needed.
- `apps/local-first/scripts/e2e.py` — browser test actual mock model turn, persisted same-session context and reload; include second-tab lease/read-only test with exact owner identity before/after.
- `.github/workflows/fork-ci.yml` — run the parity test and any deterministic browser harness that does not need secrets.

**Depends On:** chunk 2; independent native store but shares the stable-session contract.

**Accept When:**

- Browser page sends a message, runs the explicit mock model through actual core Wasm, shows an assistant answer, and (with real configuration supplied separately) can still use a CORS-compatible real provider. Provider keys exist only in memory.
- Reopening the browser app/reloading and recreating the Wasm session preserves context in the existing durable `IndexedDbConversationStore`, not merely OPFS transcript rows. A follow-up model request carries prior context and OPFS has exactly one projected final response per completed turn.
- The single `SharedWorker` broker serializes claims, with OPFS in one dedicated worker: no tab races a model turn or gets a duplicate device id. A failed/second claim yields a read-only view and no model call. Missing/stale renewal prevents further appends/further queue turns.

**Test Coverage:**

- Real headless Chrome via current CDP Python approach: first+follow-up mock turns, model-history inspection, OPFS reload retention, second-tab refusal and release,takeover after TTL. Do not use Tauri/WebView results as browser evidence.
- `node browser/view/test.mjs`, `cargo test -p infinity-session`, `wasm-pack build --target web --release`.
- If SharedWorker/dedicated-worker OPFS restrictions prevent nested worker ownership in an actual browser, stop and report that platform result; adapt to an explicitly tested broker rather than pretending group isolation is available.

**Open Questions:** SharedWorker broker nesting is a concrete runtime hypothesis to test early in this chunk. This is not an assumption of universal browser support; the handoff will record the measured matrix.

### 5. Verified handoff and status documentation

**Goal:** make the handoff describe what the receiving agent can actually copy, execute and test — corrected to the code that now exists.

**Files Changed:**

- `docs/docs/WASM/HANDOFF.md` — new consumer integration guide: source inventory, architecture, target choices, exact APIs/files, durable-core vs projection-store seam, prerequisites, target recipes, verification matrix, limits and security checklist.
- `docs/docs/WASM/README.md` — handoff entry and current D64+ decision references; remove stale D1–D18-only language.
- `docs/docs/WASM/PROGRESS.md` — current phase/status summary and additions, explicitly replacing phase 2–4 tables inherited from before implementation; retain historical records with accurate chronology.
- `docs/docs/WASM/decisions.md` — new decisions for local persistence, stable caller-owned sessions, SharedWorker/browser ownership and verified limits.
- `.github/workflows/fork-ci.yml` — only if chunk 4 adds no direct test hook for native stores/parity/E2E; close the gap.
- `.kimchi/docs/consumer-handoff-research.md` — apply newly confirmed test outcomes; remains a working note, not the final plan/specification.

**Depends On:** chunks 1–4. Any item failing implementation/verification is listed as unresolved, not rewritten as complete.

**Accept When:**

- A receiving agent can reproduce the existing gates and identify what imports/wiring/host policies it must supply for its own consumer app without inventing missing implementation.
- Handoff states explicitly: supported native targets, measured browser tests only, relay/Web Push not included, multi-device total ordering and exactly-once tools not claimed, UI truncation not secure erasure, no Shizuku proof, no WhatsApp official API guarantee, no guarantee of OS background immortality.
- No personal data, hard-coded remote endpoint, stale database id, deleted-relay call path or inaccurate persistent-context claim remains in the recommended integration route.
- All planned files, commands and referenced API names are checked against the resulting tree.

**Test Coverage:** all commands in the verification strategy below; link/path and documentation self-check (the repo's docs formatter does not cover these Markdown files).

**Open Questions:** receiving project's UI framework, provider-key model, tool permission surface and target browser matrix are documented as required host choices, not guessed.

## Verification Strategy

1. `cargo test --workspace` from `apps/local-first`; the new native crate's reopen/error tests are required.
2. `cargo test -p infinity-session` and `cargo test -p infinity-sync`; verify meaningful assertions on restart, read-only and LeaseLost paths, not just green output.
3. `cargo check --manifest-path apps/local-first/android/Cargo.toml --lib`; `cargo check --manifest-path apps/local-first/crates/tauri-plugin-infinity-android/Cargo.toml --lib`. Return true exit codes (no success-masking `| tail` pipeline without `pipefail`).
4. `bash scripts/check-wasm.bash`; `bash scripts/check-android.bash`; `./check.bash`. Report optional tools skipped (`jj`, `bwrap`, Playwright) honestly.
5. `wasm-pack build --target web --release` from `crates/infinity-wasm`; current CI size caps 4,300,000 raw/1,100,000 gzip.
6. `node browser/view/test.mjs`; Worker `pnpm install --frozen-lockfile` followed by `pnpm exec tsc --noEmit` even though remote sync is excluded.
7. `python3 scripts/e2e.py` from `apps/local-first` after required CLI/wasm build, with optional `ADB_DEVICE=<approved-serial>`. Assert the new browser turn/history/lease/reload path. Keep separate-log checks distinct from a relay E2E.
8. Build `android/scripts/build-apk.sh aarch64 debug`; `android/scripts/device-probe.sh` if the approved device is available. A real paid model turn is optional and runtime-key-only; a mock-core turn still proves native integration. Existing real provider evidence shall not be invented into a success for this new revision.
9. Check `git diff --check`, final `git diff --stat`, `git status --short`; stage explicit paths and commit per chunk. Push the branch at committed checkpoints, not before verification.
10. No deployment, remote database creation/migration, device switching, payment-consuming request, or outbound user message without relevant existing/explicit approval.

## Decision Log

- **Wrap existing in-memory store semantics instead of importing the daemon.** Core public snapshots retain history, parent links, spawn cutoffs and compaction; wrapping avoids daemon traits/session policy and third-party additions. `infinity-sync` remains the UI/lease/replication projection and cannot be substituted for the core `ConversationStore`/`StateStore`.
- **Use caller-owned `ThreadId` through `start_with_observer`.** This API explicitly supports embeddings owning identity and is superior to the randomized convenience launcher or a second ID registry. The observer/replay path is existing core code, not new thread lifecycle semantics.
- **A runtime coordinator, not a module-global fire-and-forget future, owns native work.** Tauri commands can access one `LocalSet` driver and every model/store error. The foreground service is not always-on and does not make Android immortal.
- **Lease lost fails closed at the driver.** Logging and continuing is unsafe. This does not claim exactly-once side effects outside the local store or consensus between offline devices.
- **Browser has one SharedWorker broker and one dedicated OPFS DB worker.** The shared worker is explicitly there to coordinate browser tabs; the DB worker exists for the already proven OPFS restriction. Actual nested-worker behavior must be verified in Chrome. Browser model-environment and display-log persistence stay distinct, both tested.
- **No shared constant device identity.** Native identity is persisted/generated; browser gets stable per-tab/session identities managed by the coordinator. Do not reuse `android`/`browser` strings.
- **Pure `infinity-sync` is not made wasm-compatible in this scope.** The existing JS mirror plus its Rust-generated fixture is reused. A future pure type/fold crate split can eliminate drift, but adding that refactor now is out of scope.
- **No relay order redesign in this local-only scope.** Per-device `seq`/relay `position` ordering, whole-relay auth/tenancy, CORS `authorization`, exact-once distributed effects, and live relay deployment remain named blockers to remote sync, not hidden in this fix.
- **Fix/remove prototype dead ends rather than migrating broken experiments.** No old `sync-worker.mjs` remote URL, doubled sync path, or background remote fetch is part of the consumer route. The Worker remains a separately validated optional relay design with known deployment gates.
- **No new public/internal version-format compatibility promises.** These app prototypes are pre-Serializable API; a consumer app can migrate its own data deliberately. Existing D1 remains deleted.

## Risks

- **New storage wrapper has many trait methods and restoration nuances.** Counter: delegate the shared in-memory implementation; explicitly cover history, spawned/fresh/compaction thread and state fields, including reopen of a lazy thread. Never claim trait compatibility solely from count tests.
- **A stale core write may happen during cancellation even if projected writes stop.** Explained limitation: backend/model/tool side effects are not transactionally reversible. Avoid scheduling the next turn; document this as not distributed exactly-once. Use a lease check before model submission and before appending projection events.
- **Browser worker lifetime and OPFS lock ownership can break multi-tab portability.** Test early in chunk 4; don't assume shared worker immortality. TTL takeover and explicit release tests cover the intended design; unknown platform matrix remains documented.
- **Blocking rusqlite work can stall a UI thread.** Keep it on the runtime worker; the Tauri command transport is a request/response boundary. Performance tuning/pagination remains documented future work.
- **Progress doc has divergent phase tables.** Correct them in final documentation. Earlier D40/D59 statements about future work stay chronological; never treat them as current assertions without checking source.
- **Scope can grow into full product/secure distributed tenancy.** Stop at local-first acceptance, leave operations requiring deployed remote services and further host-policy choices explicitly open. Browser provider real-turn requires runtime provider CORS/credentials and can't be simulated away.
- **Existing WhatsApp automation is fragile and unofficial.** Untouched by this foundation, never part of automatic agent startup.
