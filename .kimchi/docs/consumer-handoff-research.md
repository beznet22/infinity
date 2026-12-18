# Consumer-app handoff research — 2026-11-17

Working note for `docs/docs/WASM/HANDOFF.md`. Source branch `feat/wasm-android-hybrid`, starting revision `f9c1b32`. Only read-only inspection and one desktop plugin `cargo check` were used for this research.

## Reusable boundaries verified in source

- `crates/infinity-host`: `HostCtx<C,S,H,T,E>` injects conversation/state stores, `HttpClient`, toolset cache, `SandboxExecutor`, optional MCP factory. Native and wasm feature behavior documented in its README.
- `apps/local-first/android/src/lib.rs`: `AgentSystemBuilder::new_local(...)`, `StaticModel`, `RigCompletionModel`; native `!Send` driver runs on a dedicated current-thread Tokio runtime with `LocalSet`. `portable_http_client()` injects embedded Mozilla roots.
- `crates/infinity-wasm/src/browser.rs`: `run_smoke_turn`, `run_openai_compatible_turn`, `state_probe`, `history_probe`; browser `LocalSet`, IndexedDB actor-handle stores, fenced-off native-only stores.
- `apps/local-first/crates/infinity-sync`: immutable `SyncEvent`/`EventKind`, `EventStore`, `FileEventStore`, `SqliteEventStore`, `CursorStore`, lease/fence helpers, queue/edit/truncate/restore helpers, `session_view`. The sync event log is not the core `ConversationStore`.
- `apps/local-first/browser/{renderer,view,app}`: pure `renderThreads`, JS `sessionView` with Rust fixture test, dedicated-worker `OpfsDb` persistence.
- `apps/local-first/browser/sandbox`: isolated Worker Wasm executor, 16-page memory cap and 500 ms worker termination.
- `apps/local-first/crates/infinity-wasm-sandbox`: wasmi executor with no imports, 1 MiB memory and 10M fuel.
- `apps/local-first/worker`: D1 event API and atomic fence insert. Public deployment is not present; creating a new one needs approval.
- `scripts/check-wasm.bash`, `scripts/check-android.bash`, `.github/workflows/fork-ci.yml`, archetype scripts/test fixture/E2E: reusable starting gates, not an exhaustive product test suite.

## Discrepancies and migration hazards

1. `PROGRESS.md` phase tables (especially Phases 2–4 and early verification gates) predate its later chunk log. The detailed `decisions.md` D45–D64 and `PROGRESS.md` chunk log are more current. `docs/docs/WASM/README.md` also says decisions only D1–D18. Treat those summary tables as historical, not current API guidance.
2. D59/D60/D61/D62 describe later steps as open in their own sections; later sections are the implementation continuation. Hand-off must use current source, not those old “next step” sentences.
3. Desktop has no consumer GUI verification. `android/src/lib.rs` claims a shared desktop/mobile entry point but contains Android probes and a latent desktop plugin generic mismatch. Avoid shipping that entry point unchanged.
4. Android's core `AgentSystemBuilder` still receives `InMemoryConversationStore` and `InMemoryStateStore`. Durable `infinity-sync` display history does not supply model context/resume automatically. Browser stores are durable but each exported turn launches a new thread and does not accept stable session/thread identity.
5. Android probe startup work is not a product driver. `apply_command` does not drive an agent and ignores a direct send when a queue is nonempty. `SessionView.read_only` disables renderer controls, but `apply_command` is not a fresh-sync/lease authorization boundary.
6. `run_prompt` logs a lease-renewal error and keeps working. A consumer driver must stop tool/model effects and reject stale appends on renewal failure. Local lease acquisition is not a distributed exactly-once execution coordinator.
7. `SqliteEventStore.events_since` orders by per-device `seq` and does not persist relay `position`; merged lease folds can depend on this incomplete order. Preserve the relay order in production sync. Two-device refusal tests do not prove arbitrary concurrent ordering or exactly-once tools.
8. `sync_probe` uses `root = dir.join("sync")`, then `root.join("sync/events.sqlite")`: `sync/sync/events.sqlite`, unlike the UI's `dir/sync/events.sqlite`. Avoid copying it as canonical path logic.
9. `browser/app` is a fixed session/browser device with no model driver, lease, or relay. `browser/view` is a separate fold implementation. It passes its fixture today but can drift; prefer a pure Rust fold crate or maintain the parity gate.
10. `browser/sync-worker.mjs` is an old experiment: hard-coded deleted Worker URL, old event schema (`created_at`, primary key only on event id), no token, no lease. It is not a ready-made sync adapter for `browser/app`.
11. Worker auth has one shared token and no per-user/tenant namespacing or rate limiting. Worker CORS headers allow only `content-type`, while authenticated requests use `Authorization`; cross-origin browser auth likely fails preflight until `authorization` is explicitly allowed and tested. Browser UI currently has no relay auth code.
12. `wrangler.toml` still contains the old D1 identifier; the deployed test relay was deleted. New database id and secret must be runtime-specific, never committed.
13. `SessionView` rebuilds the session, has no pagination/virtualization, and the versions badge emits `versions`, but neither host applies a version-switch command. Truncation is a view fold over immutable history, not confidentiality/GDPR erasure.
14. UI lacks product flows for authentication/profile, robust new-session/rename, stable background processing, API key management, queued driver orchestration, and operation status/retry/error visibility. E2E legs are local independent logs, not one replicated conversation.
15. `ProcessSandboxExecutor` is a native adapter with path confinement, not proof of an OS jail. The wasmi and browser sandboxes are executors, not dynamic registries or integrated app tools. Add explicit capabilities/approvals for privileged actions.
16. Android foreground service reliability is bounded by OS foreground-start and runtime rules/OEM killing. Web Push wake is entirely open; no service worker/subscription/push service/proved closed-tab wake exists.
17. WhatsApp unofficial automation has ban risk and DOM fragility. D64 read is verified, one approved real send used direct CDP, not the fixed plugin `whatsapp_send`. Search now uses an `input` rather than contenteditable in the inspected DOM; the plugin selector should be revalidated. Always verify exact recipient before sending; do not assume the current/first row is the target. Do not include personal chat contents, phone numbers, or account/session files in hand-off examples.
18. Tauri configuration in this archetype has `csp: null`; use an explicit production CSP and conservative plugin permissions. OpenAI-compatible provider output currently flattens text-only in browser; not all model/tool/media capabilities are wired there.

## Evidence vs required portability tests

Already evidenced by earlier work: actual native/Android/Wasm compilation gates; real Android and browser model turns; core browser IndexedDB persistence; independent app OPFS reload; event/view tests; two-device cooperative lease refusal; local relay atomic stale-write test; independent Android/browser tool-sandbox probes; cross-platform local E2E script.

Must be newly verified in the target app: desktop GUI build/run; one stable session sending with model context after relaunch on desktop and Android; browser Wasm+OPFS shared-session integration; actual origin CORS/auth push/pull; real three-way replicated event order and read-only takeover; renewal failure/stale writer abort; stable per-install ids and two-tab coordination; tool approval and isolation in the actual registry; opt-in sync-disabled operation; Web Push only after deployment approval and background restrictions research.

## Documentation commands to use

- Root: `bash scripts/check-wasm.bash`; `bash scripts/check-android.bash`; `./check.bash`.
- Archetype: `cargo test --workspace`; `node browser/view/test.mjs`; `pnpm --dir browser install --frozen-lockfile`; `python3 scripts/e2e.py` (optional `ADB_DEVICE=<serial>`).
- Worker: `pnpm --dir worker install --frozen-lockfile`; `pnpm --dir worker typecheck` (CI uses `pnpm exec tsc --noEmit`).
- Android: `apps/local-first/android/scripts/build-apk.sh aarch64 debug|release`, then `scripts/device-probe.sh <device>`; use explicit SDK/NDK/JDK settings rather than assuming this machine's defaults.
- Browser wasm: `wasm-pack build --target web --release` in `crates/infinity-wasm`.
