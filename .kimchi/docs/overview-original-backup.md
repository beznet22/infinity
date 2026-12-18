Here is the complete project blueprint consolidating your repository workflow, core runtime architecture, Android Tauri v2 integration, browser WASM adapters, Cloudflare edge offloading, and open-source reference repositories.

1. Repository & Git Worktree Strategy

Use a git worktree on a dedicated feature branch rather than switching branches inside a single folder. Because your workspace builds simultaneously for Android NDK (aarch64-linux-android), WebAssembly (wasm32-unknown-unknown), and host tests, isolating your working tree prevents Cargo target/ cache invalidation when pulling upstream changes from hydro-project/infinity.

Approach	How It Works	Verdict for Your Stack
Single Branch Checkout (git checkout -b ...)	Shares one working directory and one target/ folder across upstream main and your feature work.	Avoid. Switching back to main to pull upstream commits invalidates Cargo artifacts and slows down Android/WASM rebuilds.
Git Worktree + Feature Branch (git worktree add ...)	Creates a separate directory linked to the same .git repository, with its own working tree and independent target/ directory.	Recommended. Keep main clean in the root folder for upstream syncs, and build your multi-target features in ../infinity-hybrid.

bash
# Keep root directory on clean upstream `main`
git checkout main
git remote add upstream https://github.com

# Spin up isolated worktree + branch for cross-platform work
git worktree add ../infinity-hybrid -b feat/wasm-android-hybrid
Use code with caution.

2. System Overview & Core Pillars

Your architecture unifies on-device Android autonomy (Tauri v2), local-first browser execution (infinity-wasm), and serverless edge offloading (Cloudflare Workers / Agents) around a single forked Infinity Rust core.
• Stackless Coroutine Execution (infinity-agent-core). Infinity executes agent workflows in short, bounded "slices" and drops in-memory state to near-zero RAM whenever waiting on an LLM or tool. Dozens of background threads can coexist inside an Android app or browser tab without triggering OS memory kills or UI freezes.
• Reactive Agent Protocol (RAP). Instead of holding fragile open sockets for long-running tasks, RAP dispatches connectionless HTTP POST requests with callback URLs and wakes hibernating agents via synthetic events whenever results or subscriptions arrive.
• Dual-Target Compilation (aarch64-linux-android + wasm32-unknown-unknown). Your forked Rust workspace compiles natively into Tauri's Android .so library (using rustls and bundled SQLite) and into a WebAssembly module (infinity-wasm) for browser execution.
• Swappable Local vs. Cloud Adapters. Every OS-dependent crate (sandbox-local, infinity-mcp-bridge, infinity-daemon, infinity-agent-lambda) sits behind a clean Rust trait, letting you run 100% locally on Android or in-browser, or route heavy tasks to Cloudflare Workers/Containers.

3. End-to-End Architecture on Android (Tauri v2)


Capability	Android / Kotlin Layer	Rust / Infinity Bridge
Cloud LLMs	Standard Android internet permission (INTERNET)	Native Rust HTTP client using rustls (no OpenSSL) for Anthropic, OpenAI, and Gemini streaming APIs.
Notifications & Contacts	Android NotificationListenerService & ContactsContract	Custom Tauri v2 Kotlin plugins exposing @Command methods called asynchronously by Infinity tools, or pushing events via RAP subscriptions.
Files & App Storage	Android Scoped Storage / MediaStore or Shizuku file bridge	Native tokio::fs inside the app sandbox, plus Kotlin plugin calls for shared external storage.
WhatsApp Control	Hidden or embedded WebView with custom WebViewClient + JS injection	Rust tool sends DOM/action commands over Tauri IPC to the WebView and awaits scraped state or RAP callbacks.
Shell, Sandbox & App Control	Shizuku (rikka.shizuku) Binder IPC (newProcess / uiautomator / am)	Tauri Kotlin plugin executes privileged shell commands via Shizuku and streams stdout/stderr back to Infinity.
MCP & Async Tools (RAP)	Android network stack or local loopback HTTP server	Infinity runs native RAP (connectionless HTTP POST + webhook callbacks) for hibernating async tasks, plus standard MCP over HTTP/SSE for remote servers.


Android Runtime Lifecycle

1. Trigger. A user enters a prompt in the Tauri UI, or an Android event (incoming notification or WhatsApp Web message) fires a RAP callback.
2. Wake & Plan. Infinity loads the thread from local SQLite, runs a bounded execution slice, and streams context to Anthropic, OpenAI, or Gemini over rustls.
3. Dispatch & Hibernate. When the LLM calls a tool (Shizuku UI tap, contacts query, or WhatsApp reply), Infinity dispatches the call to the Tauri Kotlin bridge or RAP endpoint and hibernates the in-memory task.
4. Resume & Complete. An Android Foreground Service keeps the process alive until the Kotlin plugin or RAP server posts the result back, waking the thread to finish streaming to the UI.

4. Unified Trait Architecture: Browser Local (infinity-wasm) vs. Cloud Offload

By putting unified Rust traits inside infinity-agent-core, your browser runtime can run 100% locally with zero backend or selectively route heavy workloads to Cloudflare Workers/Agents or your Android Tauri node.

Crate / Subsystem	Core Trait Interface	Browser Local Adapter (infinity-wasm)	Swappable Remote Adapter (Cloudflare / Android)
sandbox-local	SandboxExecutor (run shell/code, read/write virtual FS)	WASM Bash/Python Runtime + OPFS. Executes sandboxed Bash utilities, JS, or Python inside a Web Worker backed by Origin Private File System (OPFS).	Cloudflare Sandbox / Container Worker. Sends code/commands over HTTPS/RAP to execute in a real Linux container.
infinity-mcp-bridge	McpTransport (initialize, list tools, call tool)	Browser MessagePort + HTTP/SSE MCP. Spawns WASM-compiled MCP servers inside dedicated Web Workers (piping JSON-RPC like stdio) or connects directly to remote HTTP/SSE MCP servers.	Cloudflare MCP Relay. Proxies native stdio CLI/Node/Python MCP servers over HTTPS/SSE.
infinity-daemon	AgentCoordinator (thread registry, routing, persistence)	Browser SharedWorker + IndexedDB. Runs a single background coordinator across all open browser tabs, persisting threads in IndexedDB and routing messages via BroadcastChannel.	Cloudflare Durable Objects. Keeps the coordinator alive 24/7 even after the browser closes.
infinity-agent-lambda	SliceRunner (wake on event, run bounded slice, hibernate)	Service Worker + Background Sync / Web Locks. Wakes up on push events or timer alarms to run a single Infinity slice and hibernates when idle.	Cloudflare Workers / Agents SDK. Executes serverless slices at the edge with built-in SQLite hibernation.


5. Open-Source Browser Sandbox & Shell Repositories to Reference


Repository	Language / Stack	What It Provides	Best Use in infinity-wasm
mayflower/wasmsh	Rust → WASM + Pyodide	Clean-room Bash-compatible shell with 88 built-in utilities (grep, sed, awk, jq, curl), Python 3.13 REPL, capability-based VFS, and step/memory budgets.	Drop-in sandbox-local replacement for Rust-native shell + Python agent execution in a browser Web Worker.
sd2k/conch	Rust (brush-core + uutils) → WASM + TS	Full Bash shell via brush and Rust uutils coreutils compiled to WASM with a hybrid virtual filesystem and @bsull/conch JS/TS bindings.	Heavyweight POSIX shell compatibility when your agent runs complex bash pipelines in-browser.
Parassharmaa/agent-sandbox	Rust + WASM (Boa JS) + TS	Embeddable AI agent sandbox featuring 80+ CLI tools, sh/bash interpreter, Boa JS runtime, filesystem change tracking, and SSRF-safe HTTP.	Reference design for agent tool schemas and filesystem diff/change-tracking hooks.
hari-mohan-choudhary/web-container	TypeScript + Rust WASM (QuickJS + esbuild-wasm)	Browser-native code container combining esbuild-wasm, QuickJS WASM sandboxing, Rust process management, and persistent OPFS storage.	Copying the OPFS persistence layer and JS/TS bundling pipeline inside a Web Worker.
jdrouet/browser-fs	Rust → WASM	Async filesystem crate mirroring std::fs / async-fs on top of the browser File System / OPFS APIs.	Bridging Rust fs traits directly to browser OPFS storage inside infinity-wasm.


6. Fork Workspace Layout

text
infinity-hybrid/                    # Dedicated git worktree (branch: feat/wasm-android-hybrid)
├── crates/
│   ├── infinity-protocol/          # Pure serde types (compiles everywhere)
│   ├── rap-protocol/               # Reactive Agent Protocol types (compiles everywhere)
│   ├── infinity-agent-core/        # Core state machine + SandboxExecutor, McpTransport, SliceRunner traits
│   ├── infinity-wasm/              # Browser adapters (wasmsh/OPFS sandbox, WebWorker MCP, SharedWorker daemon)
│   ├── infinity-remote-adapters/   # HTTP/RAP adapters for Cloudflare Workers/Agents & Android Tauri peers
│   └── sandbox-local/              # Native desktop OS sandbox (cfg(not(target_arch = "wasm32")))
└── apps/
    ├── android-tauri/              # Tauri v2 app + Kotlin plugins (Shizuku, Notifications, WebViewClient)
    └── cloudflare-worker/          # Edge SliceRunner & MCP/Container offload worker
Use code with caution.
Whenever you are ready to start coding in infinity-hybrid, let me know which module you want to build first:
• 1. Core Traits (infinity-agent-core) — Defining SandboxExecutor, McpTransport, AgentCoordinator, and SliceRunner with wasm32 feature gates
• 2. Android Tauri v2 Plugins (apps/android-tauri) — Scaffolding the Kotlin bridges for Shizuku shell, NotificationListenerService, and WhatsApp WebViewClient
• 3. Browser Runtime (crates/infinity-wasm) — Wiring wasmsh, OPFS, and IndexedDB into wasm-bindgen entrypoints
• 4. Cloudflare Offload (apps/cloudflare-worker) — Building the edge SliceRunner and RAP callback router