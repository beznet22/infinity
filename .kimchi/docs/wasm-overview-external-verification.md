# External verification note — WASM overview audit

All sources fetched 2026-11-17. Verdicts: VERIFIED / PARTIAL / FALSE / UNVERIFIABLE.

## 1. Reference repositories

### mayflower/wasmsh — https://github.com/mayflower/wasmsh
- Exists, Apache-2.0, 22★, 368 commits, active. "Browser-first shell runtime in Rust with Bash-compatible syntax, virtual filesystem, pyodide-integration and sandboxed execution."
- "Bash with 88 utilities (grep, sed, awk, jq, tar, curl, …), Python 3.13 with pip/micropip for pure-Python packages" → **VERIFIED** ("88 utilities", "Python 3.13").
- Capability-based VFS → **VERIFIED** ("Capability-based VFS. Every session gets an isolated in-memory filesystem").
- Step budgets → **VERIFIED** ("Step budgets. Every command runs a bounded step count"). "Memory budgets" per se → **PARTIAL** (bounded step counts + capped V8 heap in scalable mode; no per-session memory budget claimed for browser mode).
- Targets: standalone `wasm32-unknown-unknown` (browser Web Worker) and Pyodide build `wasm32-unknown-emscripten` → **VERIFIED**.
- Clean-room (no GPL in core) → **VERIFIED** ("behavior-compatible with bash, but a fresh implementation").
- Install: `cargo add wasmsh-runtime`; npm `@mayflowergmbh/wasmsh-pyodide`. Extras not in original: K8s scalable pool, LangChain Deep Agents sandboxes, network allowlist broker.

### sd2k/conch — https://github.com/sd2k/conch
- Exists, Apache-2.0, 11★, 114 commits. "A sandboxed shell execution engine using WebAssembly... wraps brush (reubeno/brush), a bash-compatible shell written in Rust."
- Full bash via brush-core → **VERIFIED** ("Full bash compatibility via brush-core").
- Rust uutils coreutils compiled to WASM → **FALSE as stated**. No uutils mention anywhere in README. Utilities listed are brush builtins + cat/head/tail/wc/grep/sort/uniq/jq.
- Hybrid VFS → **VERIFIED** ("hybrid virtual filesystem... VFS storage... Real filesystem: cap-std secured mounts").
- @bsull/conch JS/TS bindings → **VERIFIED** (npm package, browsers + Node 19+).
- Extra facts: WASM sandbox via **wasmtime**; Rust host library + `conch-shell` crate compiled to WASM component; MCP server included; Go FFI (purego); ResourceLimits (CPU ms, memory bytes, output bytes, wall clock).

### Parassharmaa/agent-sandbox — https://github.com/Parassharmaa/agent-sandbox
- Exists, MIT, 35★, 21 commits. "A secure, embeddable, WASM-based sandbox for AI agents. 80+ built-in CLI tools, a full shell interpreter, a JavaScript runtime, safe HTTP networking, <13ms startup, no Docker/VMs required."
- 80+ CLI tools → **VERIFIED** (full command list: cat…node).
- sh/bash interpreter → **VERIFIED** (pipes, redirections, vars, loops, functions, command substitution).
- Boa JS runtime → **VERIFIED** ("Built-in JavaScript runtime (Boa engine) via `node` command or `execJs()` API", ES2023+).
- Filesystem change tracking → **VERIFIED** ("Change tracking via filesystem snapshots", `sandbox.diff()`).
- SSRF-safe HTTP → **VERIFIED** (agent-fetch crate; SSRF protection, domain policies, DNS-rebinding prevention, rate limiting; networking disabled by default).
- Extra facts: WASI-based; AOT precompiled WASM <13ms cold start; Rust + Node (NAPI) bindings; resource limits (fuel/timeout/memory).

### hari-mohan-choudhary/web-container — https://github.com/hari-mohan-choudhary/web-container
- Exists but **immature**: 0★, 0 forks, **1 commit**, no description. Hobby/demo project.
- Tech stack claims → **VERIFIED**: esbuild-wasm bundling via Web Worker; QuickJS WASM sandbox (quickjs-emscripten); "Rust WASM runtime — Process management and module resolution handled by a Rust-compiled WASM module" (wasm-pack); "Files are stored in OPFS... and indexed in IndexedDB; they survive page reloads".
- Requires COOP/COEP headers for OPFS sync access + SharedArrayBuffer.
- Verdict: content **VERIFIED**, repo quality flagged — reference-reading only, not a dependency candidate.

### jdrouet/browser-fs — https://github.com/jdrouet/browser-fs
- Exists, MIT, 14★, 21 commits. "A browser-based filesystem implementation for WebAssembly applications using Rust... async filesystem operations similar to `std::fs` and `async-fs`."
- `std::fs`/`async-fs` mirroring → **VERIFIED** (File/create_dir_all/read_dir/OpenOptions APIs).
- "on top of the browser File System / OPFS APIs" → **PARTIAL**: README says "Browser-native using **File System Access API**"; requirements: "Modern browser with File System Access API support. Must run in a Web Worker context." OPFS is not claimed by the project.
- Extra facts: `#![forbid(unsafe_code)]`; 4GB max file (wasm32); tested via `wasm-pack test --headless --firefox`; inspired by async-fs and web-fs.

## 2. Platform / tech claims

### Tauri v2
- Mobile development (`tauri android dev` / `tauri ios dev`) → **VERIFIED** (https://v2.tauri.app/develop/).
- Android WebView debugging via `chrome://inspect` → **VERIFIED** (same page; "The Web Inspector for Android is powered by Google Chrome's DevTools").
- Kotlin plugins: "Plugins can run native mobile code written in Kotlin (or Java) and Swift"; Kotlin class extends `app.tauri.plugin.Plugin`, methods annotated `@Command`, `Invoke` arg; `plugin android init` bootstraps → **VERIFIED** (https://v2.tauri.app/develop/plugins/develop-mobile/).
- Rust side: `PluginHandle::run_mobile_plugin` (docs.rs/tauri, `mobile` only) → **VERIFIED**.

### Shizuku
- https://github.com/RikkaApps/Shizuku — 33.9k★, Apache-2.0, active. "Using system APIs directly with adb/root privileges from normal apps through a Java process started with app_process." Binder IPC middle-man (`transactRemote`, `ShizukuBinderWrapper`) → **VERIFIED**.
- `newProcess`/uiautomator/am specifics → **PARTIAL**: Shizuku-API (https://github.com/RikkaApps/Shizuku-API) exposes system APIs incl. shell/process execution; the exact three named primitives are plausible API surface but not on the Shizuku README — treat as implementation-time verification items. ADB permission limits + Android 9 hidden-API limits documented.

### Browser APIs
- **OPFS** → **VERIFIED, Baseline "widely available" since March 2023** (https://developer.mozilla.org/en-US/docs/Web/API/File_System_API/Origin_private_file_system). "This feature is available in Web Workers"; sync access handles in workers only; quota/eviction applies; no permission prompts.
- **SharedWorker** (cross-tab shared context), **BroadcastChannel** (same-origin cross-context messaging), **IndexedDB** (persistent structured storage) → **VERIFIED standard APIs** (MDN: /Web/API/SharedWorker, /Web/API/Broadcast_Channel, /Web/API/IndexedDB_API). SharedWorker: all major engines incl. Safari 16+.
- **Service Worker Background Sync** → **VERIFIED but FRAGILE**: one-off Background Sync supported Chrome 49+ (still in current Chrome 158–160; ~78.75% global) but **non-standard, negative Firefox standards position, "very unlikely to ever become Baseline"** (https://caniuse.com/background-sync; https://web-platform-dx.github.io/web-features-explorer/features/background-sync/). **Periodic Background Sync**: Chrome-only, experimental, installed-PWA-only (https://developer.mozilla.org/en-US/docs/Web/API/Web_Periodic_Background_Synchronization_API). Correction for overview: treat as Chromium-only enhancement; baseline wake path should be **Web Push** or server-initiated RAP callbacks.
- **Web Locks API** → **VERIFIED, Baseline widely available** (MDN /Web/API/Web_Locks_API; cross-tab coordination).

### Cloudflare
- **Durable Objects hibernation** → **VERIFIED** (https://developers.cloudflare.com/durable-objects/best-practices/websockets/, updated 2026-10-30): Hibernation WebSocket API "recommended"; "Clients remain connected while the Durable Object is not in memory"; wakes automatically on events; SQLite-backed storage; alarms. Nuance: DOs are **always-addressable, wake-on-event** instances, not "alive 24/7" processes — "keeps the coordinator alive 24/7" should be corrected to "keeps the coordinator reachable 24/7 at near-zero cost".
- **Agents SDK** → **VERIFIED** (https://developers.cloudflare.com/agents/; https://github.com/cloudflare/agents): "Agents are persistent, stateful execution environments... powered by Cloudflare Durable Objects"; capabilities: WebSockets, State, Scheduler, MCPClientManager; durable identity, local SQL storage, scheduled work, recoverable execution.
- **Containers** → **VERIFIED**: public beta since 2025-06-24, paid plans, full Linux environments alongside Workers (https://blog.cloudflare.com/containers-are-available-in-public-beta-for-simple-global-and-programmable/; https://developers.cloudflare.com/containers/).
- **Sandbox SDK** → **VERIFIED** (https://developers.cloudflare.com/sandbox/; https://github.com/cloudflare/sandbox-sdk): "Run untrusted or generated code in a Linux sandbox... A sandbox is a Durable Object and the Container it starts"; Files streaming, S3Mount, DirectoryBackup, code interpreters, Git, process control (Aug 2025 release).

### Pyodide
- **VERIFIED, current version moved past the original's claim**: Pyodide 0.28 (2025-07) = Python 3.13.2 + Emscripten 4.0.9; 0.29.x (2025-10) still 3.13; **current 314.0.x (2026-06+) = Python 3.14.2, Emscripten 5.0.3** (PEP 783 standardized `pyemscripten_2026_0` tag) — https://pyodide.org/en/stable/project/changelog.html, https://pyodide-build.readthedocs.io/en/stable/reference/platform.html.
- wasmsh README's "Python 3.13" is internally consistent (built on Pyodide 0.28/0.29 era).

## 3. rustls / SQLite claims (in-repo)
- `grep -c rustls Cargo.lock` → 48 hits. `sqlx` uses `tls-rustls-aws-lc-rs` (Cargo.toml:59). **`reqwest` uses `default-tls`** (Cargo.toml:45) = native-tls (OpenSSL on Linux) — so the overview's "HTTP client using rustls (no OpenSSL)" is **PARTIAL/FALSE for HTTP**; rustls currently enters via sqlx/DSQL, not reqwest. An Android/WASM build would need `reqwest` switched to a rustls feature explicitly.
- "local SQLite" → **FALSE**: daemon persists per-thread JSON files (crates/infinity-daemon/src/memory_store.rs:3-16); Lambda uses Aurora DSQL (Postgres wire protocol) + DynamoDB (crates/infinity-agent-lambda/src/conversation_history.rs:16, state_store.rs:9). Cloudflare DOs/Agents do use SQLite — so "SQLite" belongs only to the *edge* story.

## 4. WASM dev/debug toolchain (new section evidence)

| Tool | Version (2026-11-17) | Install | Role | Status |
|---|---|---|---|---|
| rustc target `wasm32-unknown-unknown` | stable | `rustup target add wasm32-unknown-unknown` | compile | standard (trunk pre-req page) |
| wasm-bindgen | tracks wasm-pack | cargo dep + `wasm-bindgen-cli` | JS interop | maintained; DWARF supported (issue #2389 closed 2023-11) |
| wasm-pack | **0.15.1 (2026-10-30)**, now under wasm-bindgen org | `cargo install wasm-pack` / installer script | build/test/package | **actively maintained** (0.14.0 2026-01, 0.15.0 2026-05, 0.15.1 2026-10); note: rustwasm working group sunset July 2025, tool revived under wasm-bindgen org (nickb.dev/blog/life-after-wasm-pack-an-opinionated-deconstruction/) |
| wasm-bindgen-test | ships with wasm-bindgen | `wasm-pack test --headless chrome` | in-browser tests | verified (wasm-pack README "test: Run browser tests") |
| wabt (wasm2wat/wat2wasm/wasm-objdump/wasm-validate) | 1.0.39 npm; GitHub releases | `npm i -g wabt` / `brew install wabt` / `apt install wabt` | inspect/disassemble | **VERIFIED** (https://github.com/WebAssembly/wabt) |
| Twiggy | 0.8.0 (crates.io, updated 2025-06-15) | `cargo install twiggy` | code-size profiler | works, but **rustwasm/twiggy GitHub repo ARCHIVED** — flag maintenance risk; alternative: `wasm-split`/wasm-tools tooling |
| console_error_panic_hook | 0.1.7 (2021, stable) | cargo dep, `set_once()` | readable panics in DevTools console | verified (https://github.com/rustwasm/console_error_panic_hook) |
| trunk | trunk-rs/trunk, active | `cargo install trunk --locked` | dev server, watch, auto-reload, bundles wasm-bindgen output | **VERIFIED** (https://trunk-rs.github.io/trunk/) |
| Chrome DWARF debugging | Chrome 114+ (no experimental flags) | compile with `-g` / `dwarf-debug-info = true` in wasm-pack profile; install "C/C++ DevTools Support (DWARF)" extension | source-level Rust debugging, breakpoints, variable inspection | **VERIFIED** (https://developer.chrome.com/docs/devtools/wasm; https://developer.chrome.com/blog/wasm-debugging-2020; Rust demo https://github.com/haraldreingruber-dedalus/rust-wasm-dwarf-debugging) |

### chrome-devtools-mcp — https://github.com/ChromeDevTools/chrome-devtools-mcp
- **VERIFIED, official** (ChromeDevTools org, Apache-2.0, 57.7k★, 1,619 commits). "Chrome DevTools for coding agents... control and inspect a live Chrome browser. Available as an MCP server and as a CLI."
- Capabilities: performance traces/insights; network request analysis; screenshots; console messages **with source-mapped stack traces**; reliable automation via puppeteer. Full tool reference at docs/tool-reference.md.
- Install/config for MCP clients: `{"mcpServers":{"chrome-devtools":{"command":"npx","args":["-y","chrome-devtools-mcp@latest"]}}}`. Requirements: Node LTS, Chrome stable, npm. Flags: `--headless`, `--isolated`, `--slim`, `--executablePath`.
- Ships skills (chrome-devtools, chrome-devtools-cli, a11y/cookie/memory-leak debugging) and plugin installs for Claude Code, Copilot/VS Code, Gemini CLI; repo includes `.kimi-code-plugin` directory (Kimi Code support).
- Android debugging on-device documented in Advanced Usage.
- Fit for this project: the agent can build `infinity-wasm` (wasm-pack/trunk), open the page in Chrome, read console + source-mapped Rust panic traces, inspect network (RAP/MCP calls), record performance traces, and iterate without a human at the keyboard.

## 5. Original-overview quotes that could not be verified anywhere
- "Dozens of background threads can coexist inside an Android app or browser tab without triggering OS memory kills or UI freezes" — directional claim consistent with README's "light enough to fit 75k agents in the memory of a Raspberry Pi" (README.md), but no measurement exists for this project → keep as design intent, not fact.
- "HTTP/SSE MCP" as a browser-reachable transport and "piping JSON-RPC like stdio" inside Web Workers — plausible design, no primary source needed (design choice, not fact).

## 6. WASM build-readiness sweep (compiler-verified, 2026-11-17)

Command: `rustup target add wasm32-unknown-unknown` (already installed), then per crate:
`cargo check --target wasm32-unknown-unknown -p <crate>` (dev profile).

| Crate | Verdict | Verbatim evidence |
|---|---|---|
| `infinity-provider-protocol` | ✅ compiles clean | `Finished \`dev\` profile ... in 5.80s` — heavy deps are behind optional `mock`/`remote` features |
| `rap-protocol` | ❌ | `error[E0277]: \`Rc<RefCell<js_sys::futures::Inner>>\` cannot be sent between threads safely` + `error[E0277]: \`(dyn FnMut() + 'static)\` cannot be sent between threads safely` → `could not compile \`rap-protocol\` (lib) due to 2 previous errors` — reqwest's wasm fetch futures are `!Send`, clashing with `Send` bounds in its `async_trait` client traits |
| `infinity-protocol` | ❌ (transitive) | fails inside dependency `rap-protocol` (same E0277 pair); own `dirs` dep untested past this wall — `dirs-sys` has no wasm32-unknown-unknown target, flagged as expected next blocker |
| `rap-client` | ❌ | `error: This wasm target is unsupported by mio. If using Tokio, disable the net feature.` + `E0432/E0433` in mio sys — pulled by `tokio` `net` feature + hyper `server` (callback HTTP server, `callback_server.rs:4-18`) |
| `infinity-agent-core` | ❌ (transitive + runtime) | mio via dependency `rap-client`; after that is fixed, runtime-level blockers remain: `tokio::time` (panics on unknown-wasm — used at `system/local/handle.rs:291`, `tools/sleep.rs:100`, `event_processor.rs:5065`), `std::fs` (always errors at runtime — `tools/config.rs:125`); desktop-only `system/local/` module; test-only uses in `tests.rs`/`test_support.rs` irrelevant to the lib build |
| `sandbox-core` | ❌ | mio (tokio `process`/`fs` features + `axum` server); deep native surface: `tokio::process::Child` in core type (`sandbox.rs:11`), git/jj/rg spawning (`git.rs:11`, `jj.rs:10,181,193`, `server.rs:1790`), `which::which("rg")` (`server.rs:1746`), `tempfile` (`server.rs:2083,2244`), unix symlinks. Precedent for gating exists: `[target.'cfg(unix)'.dependencies] nix` |
| `infinity-mcp-bridge` | ❌ | mio (tokio `process` for `StdioMcpTransport`, `lib.rs:24-94`) + `error: The wasm32-unknown-unknown targets are not supported by default; you may need to enable the "wasm_js" configuration flag... https://docs.rs/getrandom/0.3.4/#webassembly-support` (getrandom via `uuid` v4) — solvable with documented getrandom 0.3 config (feature + `--cfg getrandom_backend="wasm_js"`), a build-config item |

### Primary sources for platform support claims
- rustc platform doc (https://doc.rust-lang.org/rustc/platform-support/wasm32-unknown-unknown.html): Tier 2; "`std::fs` always return errors, and `std::thread::spawn` will panic"; `core`/`alloc` fully supported.
- tokio PR #7510 (merged 2025-09-09, https://github.com/tokio-rs/tokio/pull/7510): "`Instant::now()` panics on unknown WASM ... With time feature enabled, using time APIs (sleep) panics on unknown WASM."
- tokio issue #7550 (open, 2025-08, https://github.com/tokio-rs/tokio/issues/7550): upstream `fs`/`threads`/`timer` support for wasm32-unknown-unknown is an open feature request (community forks exist: OPFS-backed fs, wasmtimer).
- tokio issue #8194 (2026-06, https://github.com/tokio-rs/tokio/issues/8194): the wasm-not-wasi bucket caps tokio at `sync,macros,io-util,rt,time` with "no `net`/`fs".
- getrandom 0.3 wasm support doc (from compiler error): https://docs.rs/getrandom/0.3.4/#webassembly-support

### Root-cause synthesis (work-item derivation)
1. **reqwest wasm `!Send`** (rap-protocol, and by extension any `Send`-bounded HTTP trait): needs a wasm-compatible HTTP transport seam or bound relaxation/wrapper strategy.
2. **mio/tokio-net** (rap-client directly; agent-core, sandbox-core, mcp-bridge transitively): feature-gate tokio `net`/`process`/`fs` per target; browser equivalents (rap-client's callback HTTP server cannot exist in a browser — needs SSE/WebSocket/polling ingestion or an edge-hosted callback endpoint).
3. **getrandom/uuid v4**: build config (`wasm_js` backend + RUSTFLAGS cfg) — cheap, documented.
4. **Runtime-only** (compile-fix comes first): tokio::time → wasmtimer/gloo-timers-style replacement or gating; std::fs config read → injected/virtual FS; no threads (current-thread runtime only).
5. **Native-only crates**: sandbox-core impls (git/jj/rg/tempfile) — split traits (portable) from impls (gated native), browser sandbox = wasmsh/OPFS per §4/§5 of the overview; mcp-bridge StdioMcpTransport gated, HTTP/SSE or MessagePort transport as the wasm path; `dirs` → config-path injection.

## 7. Host-provided HTTP research (2026-11-17)

### In-repo seam (verified)
- `rap-client/src/http.rs:8-61`: `pub trait HttpClient: Send + Sync + Clone` — `async fn post(url, body) -> Result<u16, E>`, `async fn get(url) -> Result<(u16, Vec<u8>), E>`; plus `ToolsetCache` trait (`get_cached`/`put_cache`) with `InMemoryToolsetCache` impl.
- Shipping impls: `SimpleHttpClient` (reqwest, same file) and `RapHttpClient` (`infinity-agent-lambda/src/tools/rap_http.rs:90`). Test impls prove injectability: `MockHttp` (`infinity-agent-core/src/tools/rap_tool.rs:227`), `NoRapHttp` (`system/builder.rs:49`), `StubHttp` (`event_processor.rs:4325`).
- Second seam: `rap-protocol`'s `CallbackClient` (`post_json`, `rap-protocol/src/lib.rs:241-243`).
- Consumer: agent-core injects `H: HttpClient` generically (`system/config.rs:38-40`, `ThreadConfigSource<M, H: HttpClient>`).
- Precedent for the wasm fix: agent-core's own system traits already use `#[async_trait(?Send)]` (`system/config.rs:38`, `model.rs:32`, `observer.rs:30`, `defer.rs:27`) — single-threaded slice model; rap-client's `HttpClient` is the only `Send`-bounded seam.

### Tauri v2 HTTP (verified — https://v2.tauri.app/plugin/http-client/, docs.rs source of tauri-plugin-http)
- Plugin provides BOTH: a Rust **reqwest re-export** (`use tauri_plugin_http::reqwest;`; docs source forwards reqwest features) and a JS `fetch()` compliant with the Web fetch API, executed by the Rust backend.
- Security: URL scope allow/deny globs (`http:default` permission, enforced in plugin `commands.rs` via `Scope::is_allowed(&url)`; redirect scopes; `unsafe-headers` feature; `danger` client config).
- Implication for the fork: Infinity's Rust core runs natively inside the Tauri app process, so core-side HTTP is plain reqwest (+ rustls on Android); the plugin matters for frontend-initiated requests (scope enforcement) and version-unified re-export.

### Cloudflare Workers HTTP (verified — https://developers.cloudflare.com/workers/languages/rust/crates/)
- "The `reqwest` library can be compiled to Wasm, and hooks into the JavaScript `fetch` API automatically using `wasm-bindgen`" (official crates doc).
- hyper `Client` NOT wasm-friendly ("requires timing dependencies which are not yet Wasm friendly"); hyper `conn` usable with Workers `Socket`.
- workers-rs native binding: `worker::Fetch`/`Fetcher::fetch_request` (`http` feature adopts `http` crate types; issues #150/#490, draft PR #510 on fetch-vs-reqwest ergonomics).

### Per-host impl matrix (conclusion)
- Native daemon / Lambda: reqwest `SimpleHttpClient` / `RapHttpClient` — exists today.
- Android / Tauri v2: reqwest(+rustls) in the Tauri Rust core; optionally `tauri_plugin_http::reqwest` re-export.
- Browser: fetch — reqwest wasm (auto fetch hook) or gloo-net; gated on W2 (`!Send`).
- Cloudflare Workers: reqwest wasm (Cloudflare-documented) or `worker::Fetch`.
- Scope caveat: this seam covers RAP tool invocation + toolset discovery (status POST, GET bytes); LLM streaming rides the provider abstraction (rig), not `HttpClient`.

## 8. Cloud-optional operation — verification evidence (2026-11-17)

- **Android long-running without cloud:** `tauri-plugin-background-service` (Tauri v2 plugin, https://docs.rs/tauri-plugin-background-service/) — Android foreground service with persistent notification, `startForegroundService(LifecycleService)` + `START_STICKY` (OS restarts if killed); users implement a `BackgroundService` trait (async `run` loop). Caveat: Android 15 foreground-service timeout policies (per-type limits, e.g. dataSync) apply to *very long* tasks (plugin troubleshooting doc).
- **Browser → LLM providers directly (no intermediary):** Anthropic CORS via `anthropic-dangerous-direct-browser-access: true` (enabled 2024-08, https://simonwillison.net/2024/Aug/23/anthropic-dangerous-direct-browser-access/; streaming works); OpenAI allows browser-direct calls (`ACAO: *`, SSE streaming). Empirical CORS matrix re-verified 2026-07-31 (zyquo-cloud-web CORS-MATRIX.md: OpenAI ✅ direct, Anthropic ✅ with header). Caveat: Anthropic org settings can disable CORS (401 observed in SDK issue); browser-embedded keys are a BYOK concern.
- **Browser background-timer throttling:** Chrome M87+ throttles JS timer wake-ups in hidden pages to once per minute (https://blog.chromium.org/2020/11/tab-throttling-and-more-performance.html; MDN setTimeout "Timeouts in inactive tabs": Chrome tiers minimal/throttling/intensive; Firefox Android 15-minute minimum + may unload). Under the slice model this *delays* wakes; it cannot break hibernation invariants.
- **RAP callbacks without cloud:** RAP callback URLs are host-agnostic (spec: "An HTTP endpoint where tools POST results"); `rap-client/src/callback_server.rs:16-18` binds `127.0.0.1:0` — the Android app (or the user's own `infinity-daemon` on any machine they control) can host the always-on endpoint. No cloud worker required.
- **Local tool paths:** Android native processes (app sandbox / Shizuku, §3 of overview); browser wasmsh + OPFS (§5). Linux-container-grade tooling is the genuinely edge-advantaged case (optional).
- **Conclusion:** full-featured operation including long-running tasks is achievable with zero cloud dependency on both hosts; the edge is an optional accelerator (heavy containers; very-long tasks vs Android FGS policies; events-while-browser-closed when the user runs no always-on endpoint).
