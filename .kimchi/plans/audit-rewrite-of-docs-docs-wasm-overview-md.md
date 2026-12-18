<!-- kimchi-work-id: 54687cf6-4e74-4379-adce-782286f5694f -->
# Audit & Rewrite of `docs/docs/WASM/overview.md`

## Goal
Fact-check every hypothesis in the original overview against this codebase and verified external sources, then rewrite `docs/docs/WASM/overview.md` as a corrected fork blueprint that preserves 100% of the original's purpose and features, plus a new general **WASM Development & Debugging Tooling** section (build, inspect, test, debug toolchain — with chrome-devtools-mcp as the agent-accessible debugging layer) — supported by a claim-by-claim audit report and a decisions log.

## Constraints
- Docs-only work: no source code changes, no new Cargo/npm dependencies.
- The rewritten overview must not drop any feature or intent from the original (6 sections + all tables/lifecycle steps), verified via a feature-preservation checklist.
- Every factual claim in the new overview must carry evidence: `file:line` for in-repo claims, fetched-and-confirmed URLs for external claims.
- False claims are corrected to verified reality (user-confirmed); the document remains a go-forward fork blueprint (user-confirmed framing) that clearly separates "exists today" from "planned".
- The tooling section is **general WASM dev/debug tooling** (user feedback this round), not a chrome-devtools-mcp-only section; chrome-devtools-mcp is one verified piece of it, focused on coding-agent integration.
- Commit messages follow Conventional Commits; run `./check.bash` before finalizing.

## Grounding Already Verified This Session (orientation)
- **False in original:** "local SQLite" (daemon actually persists per-thread JSON files — `crates/infinity-daemon/src/memory_store.rs:3-16`; Lambda uses Aurora DSQL + DynamoDB — `crates/infinity-agent-lambda/src/conversation_history.rs:16`, `state_store.rs:9`); `SandboxExecutor` trait (real sandbox traits are `MetadataStore`, `ModeProvider`, `SandboxBackend` — `crates/sandbox-core/src/metadata.rs:10`, `sandbox.rs:57,155`); `AgentCoordinator`, `SliceRunner` traits (don't exist anywhere); dual-target wasm32/Android compilation (zero `wasm32`/`wasm-bindgen` in workspace); `crates/infinity-wasm`, `crates/infinity-remote-adapters`, `apps/*` (don't exist); McpTransport's claimed `initialize/list tools/call tool` methods (actual trait is a single `request(method, params)` — `crates/infinity-mcp-bridge/src/lib.rs:52-59`).
- **True/grounded:** `McpTransport` exists (`lib.rs:52`, stdio child-process transport); RAP's connectionless HTTP POST + callback URLs (`crates/rap-protocol/src/lib.rs:51-52,241-243,289-357` — `callback_url`, `group_id`, `CallbackClient`, `tool_result`/`user_choice`/`subscription_event`/`view_update` callbacks); hibernation model ("no task, no stack, no open connection" — `README.md`); slice/step-mode serverless execution (`crates/infinity-agent-core/src/system/builder.rs:399-424`); repo is a fork of hydro-project/infinity (`Cargo.toml`).
- **Not yet verified (execution phase):** 5 reference repos; Tauri v2/Shizuku/Android platform claims; OPFS/SharedWorker/BroadcastChannel/Background Sync/Web Locks; Cloudflare Durable Objects/Agents/Sandbox/Containers; Pyodide/Boa/QuickJS/esbuild-wasm; "rustls (no OpenSSL)"; the general WASM toolchain set and chrome-devtools-mcp.

## Chunks

### Chunk 1 — External verification sweep
- **Scope:** Verify every external claim in the original overview, via `web_search`/`web_fetch` of primary sources (GitHub repos, MDN, Tauri docs, Cloudflare docs). Claims: mayflower/wasmsh ("88 built-in utilities", "Python 3.13 REPL", capability VFS), sd2k/conch (brush-core, uutils, JS/TS bindings), Parassharmaa/agent-sandbox (80+ CLI tools, Boa, SSRF-safe HTTP, fs change tracking), hari-mohan-choudhary/web-container (QuickJS, esbuild-wasm, OPFS), jdrouet/browser-fs (std::fs-mirroring API); Tauri v2 mobile/Kotlin plugin model; Shizuku Binder IPC; Android Scoped Storage/NotificationListenerService/ContactsContract; OPFS in Workers; SharedWorker + BroadcastChannel + IndexedDB; Service Worker Background Sync (check current deprecation status) + Web Locks; Cloudflare Durable Objects hibernation, Agents SDK, Sandbox/Containers; Pyodide/Boa/QuickJS/esbuild-wasm currency; rustls in this workspace (`reqwest` default-tls, `sqlx` tls-rustls-aws-lc-rs in `Cargo.toml`).
- **Files Changed:** `.kimchi/docs/wasm-overview-external-verification.md` (working research note; not a project file)
- **Depends On:** nothing
- **Accept When:** every external claim has a fetched primary-source URL with the relevant excerpt recorded, or an explicit "unverifiable/dead/moved" verdict; rustls claim checked against `Cargo.toml`/crate sources with `grep`.
- **Test Coverage:** evidence table in the research note listing claim → URL → quoted excerpt → verdict.
- **Open Questions:** none.

### Chunk 2 — WASM dev/debug tooling research (general toolchain + chrome-devtools-mcp)
- **Scope:** Research and verify the general WASM development & debugging toolchain relevant to this fork's Rust→wasm32 workflow, each tool confirmed current from primary sources: **build** (rustc `wasm32-unknown-unknown` target, wasm-bindgen, wasm-pack), **inspection/profiling** (wabt `wasm2wat`/`wasm-objdump`, Twiggy size profiling), **debug** (console_error_panic_hook, DWARF debug info in Chrome DevTools for Rust WASM, console/log bridging), **test** (wasm-bindgen-test in-browser/headless Chrome), **dev loop** (wasm-pack serve / trunk hot-reload) — plus **chrome-devtools-mcp** (existence, capabilities: evaluate JS, console, network, performance traces, screenshots; install via npx; config wiring into the coding agent; fit for the infinity-wasm build→load→debug loop). Each item: verified version/install step + what it contributes to the workflow.
- **Files Changed:** append to `.kimchi/docs/wasm-overview-external-verification.md`
- **Depends On:** nothing (parallel to Chunk 1)
- **Accept When:** every tool listed has a primary-source URL (crates.io/docs.rs/GitHub/official docs) with verified current install/usage; chrome-devtools-mcp capabilities confirmed from its official repo/docs; any tool found abandoned/superseded is flagged with a maintained alternative.
- **Test Coverage:** tooling evidence table (tool → URL → verified install step → role in dev/debug loop).
- **Open Questions:** none.

### Chunk 3 — Audit report (`docs/docs/WASM/audit.md`)
- **Scope:** Claim-by-claim audit of all 6 sections of the original overview (~70-80 claims). Table columns: # / Section / Original claim / Verdict (Verified · Partial · False · Unverifiable · Aspirational-planned) / Evidence (`file:line` or URL) / Correction. Plus a "Feature Preservation Map" appendix mapping every original section, table row, lifecycle step, repo reference, and layout item to where it lands in the rewrite — proving nothing is dropped (the new tooling section is additive, not a replacement).
- **Files Changed:** `docs/docs/WASM/audit.md`
- **Depends On:** Chunks 1, 2
- **Accept When:** every checkable statement in the original has a row with verdict + evidence; spot-checks of ≥10 `file:line` citations resolve correctly; the Feature Preservation Map covers 100% of original content.
- **Test Coverage:** the audit table itself + Feature Preservation Map appendix; verified via `grep` spot-checks and a coverage count against the original.
- **Open Questions:** none.

### Chunk 4 — Decisions log (`docs/docs/WASM/decisions.md`)
- **Scope:** The research → brainstorm → decide record: framing (corrected fork blueprint), correction policy, storage correction (JSON-files/DSQL/Dynamo vs "SQLite"), trait-naming direction for the fork (reuse real trait names vs proposed new ones), worktree strategy verdict, reference-repo rankings with corrected feature lists, toolchain selection decisions (which build/inspect/test/debug tools the fork standardizes on, incl. chrome-devtools-mcp adoption + install/config), browser-API choices (e.g. Background Sync status). Each decision: options considered, choice, rationale, rejected alternatives, links to audit rows.
- **Files Changed:** `docs/docs/WASM/decisions.md`
- **Depends On:** Chunk 3
- **Accept When:** every correction applied in Chunk 5 traces to a decision entry; every decision cites audit evidence.
- **Test Coverage:** cross-reference check between decisions.md rows and audit.md row IDs.
- **Open Questions:** none.

### Chunk 5 — Rewritten overview (`docs/docs/WASM/overview.md`)
- **Scope:** Rewrite preserving all original intent: (1) Repository & Git Worktree Strategy; (2) System Overview & Core Pillars — corrected to the real hibernation/slice model, real trait seams, real storage; (3) Android Tauri v2 integration table + runtime lifecycle — kept as clearly-labeled fork plan with platform claims verified; (4) Unified trait architecture browser-local vs cloud-offload — kept with corrected trait inventory (real `McpTransport`, real store/sandbox traits, planned additions named as plan); (5) the 5 reference repos with corrected descriptions and verdicts; (6) fork workspace layout — corrected to include crates that actually exist upstream; NEW (7) **WASM Development & Debugging Tooling** — general toolchain: build (wasm32 target, wasm-bindgen/wasm-pack), inspect/profile (wabt, Twiggy), debug (panic hook, DWARF in DevTools, log bridging), test (wasm-bindgen-test), dev loop — and the agent-integrated debugging layer: chrome-devtools-mcp install, capabilities, and wiring into the coding agent for the infinity-wasm build→load→debug loop. Every claim evidence-anchored; plan-vs-existing separation; removes AI artifacts ("Use code with caution").
- **Files Changed:** `docs/docs/WASM/overview.md` (rewritten in place)
- **Depends On:** Chunks 3, 4
- **Accept When:** Feature Preservation Map shows 100% coverage of original intent; zero factual claims without evidence; tooling section covers the general build/inspect/test/debug toolchain with chrome-devtools-mcp as the agent-facing piece, all verified; all URLs in the doc confirmed reachable this session.
- **Test Coverage:** feature-preservation crosscheck + link/evidence check documented at the end of `audit.md`; `./check.bash` run clean.
- **Open Questions:** none.

## Verification Strategy
- **Chunk 1:** primary-source fetches recorded in the research note (URL + excerpt + verdict per claim); `grep` for rustls/`wasm32`/SQLite in workspace sources.
- **Chunk 2:** tooling evidence table; every tool's install step fetched from its official source; chrome-devtools-mcp capabilities confirmed from its README/docs.
- **Chunk 3:** spot-check ≥10 `file:line` citations with `grep`/`read`; count audit rows against a claim inventory extracted from the original before starting.
- **Chunk 4:** every decision references audit row IDs; no orphan corrections.
- **Chunk 5:** walk the Feature Preservation Map item-by-item against the new overview; verify every URL cited; `grep` the new overview to confirm disproven terms (e.g. SQLite, `SandboxExecutor`) appear only within corrected/plan-labeled context; run `./check.bash`.

## Decision Log
- **Framing = corrected fork blueprint** (user-confirmed): preserves the original's explicit purpose; alternatives (current-state+roadmap doc, research dossier) rejected because they'd change the document's intent.
- **Correction policy = correct to reality** (user-confirmed): disproven claims replaced with verified facts; content describing not-yet-built fork components stays, explicitly framed as plan (that framing *is* the original's intent — the original also ended with "when you are ready to start coding").
- **Deliverables = audit.md + decisions.md + rewritten overview.md**, claim-by-claim table format (user-confirmed).
- **Tooling section = general WASM dev/debug tooling** (user feedback, this round): covers the full build/inspect/test/debug toolchain; chrome-devtools-mcp included as the coding-agent debugging layer, not the section's whole subject. Rejected: chrome-devtools-mcp-only section (too narrow, as user flagged).
- **File names `audit.md` / `decisions.md`** — working-doc defaults inside the user-created `docs/docs/WASM/` dir; reversible.
- **Docs are working documents, not wired into `docs/sidebars.ts`** (docusaurus autogenerated dirs cover only infinity-code/infinity-runtime/rap) — publishing to the site is out of scope; noted as possible follow-up.

## Risks
- **Reference repos moved/deleted or features overstated** (likely — e.g. "88 built-in utilities", "Python 3.13 REPL" read as AI-generated specifics): mitigation — verify each against the live repo; where unverifiable, record verdict + evidence of what *is* verifiable, and propose vetted replacements in decisions.md.
- **Fast-moving browser/Cloudflare APIs** (Background Sync deprecation status, OPFS support matrix, Agents SDK churn): mitigation — cite MDN/vendor docs with access dates; flag version-sensitive claims in the overview.
- **Tooling churn** (wasm-pack vs wasm-bindgen CLI roles, Twiggy/wabt maintenance status, chrome-devtools-mcp API surface): mitigation — every tool verified from its official source in Chunk 2; abandoned tools flagged with maintained alternatives before they enter the overview.
- **Original is AI-generated with plausible fabrications** (already proven: SQLite, trait names): mitigation — build a complete claim inventory from the original text *before* verifying, so no claim is skipped; zero-trust sweep.
- **Audit scope creep** (~70-80 claims): mitigation — fixed claim inventory bounds the work; verdicts are terse; evidence lives in the research note, audit rows stay one line each.
- **`docs/docs/WASM/` not in docusaurus sidebar** — files are working docs, not site content; no build impact (verified: sidebars.ts doesn't reference the dir).