<!-- kimchi-work-id: 54687cf6-4e74-4379-adce-782286f5694f -->
# Plan Addendum — Codebase WASM-Build Readiness Audit

## Goal
Extend the completed audit so `docs/docs/WASM/overview.md` captures the **concrete work required to make this project build for `wasm32-unknown-unknown`** — verified against the actual dependency graph and (where possible) the compiler itself, then update the overview, audit, and decisions log with the findings.

## Constraints
- Docs-only repo changes (no source edits, no Cargo.toml changes); environment changes allowed only where needed for verification (installing the `wasm32-unknown-unknown` rustup target).
- Findings must be compiler-verified where feasible; dep-tree/API-level analysis only as fallback, clearly labeled.
- Preserve everything already delivered (overview rewrite, audit, decisions log); this is an additive increment.

## Grounding Already Verified (this turn, read-only)
- `crates/infinity-agent-core/Cargo.toml`: tokio features `rt, time, sync, macros` — `time` is the known wasm-unknown blocker; `rhai`, `tokio-util`, `async-stream` are the other ports to verify.
- `crates/sandbox-core/Cargo.toml`: tokio `process, fs`, `which`, `tempfile`, `axum`, `reqwest` — native-only stack; repo already has a gating precedent (`[target.'cfg(unix)'.dependencies] nix`).
- `crates/infinity-mcp-bridge/Cargo.toml`: tokio `process, io-util` — stdio transport cannot exist on wasm; HTTP/SSE transport becomes mandatory.
- Zero `wasm32`/`cfg(target_arch = "wasm32")` anywhere in the workspace — all gating is new work.
- Untested in Cargo.tomls so far: `infinity-protocol`, `rap-protocol`, `rap-client`, `infinity-provider-protocol` (pure-type candidates), `infinity-daemon`, `infinity-agent-lambda` (likely excluded from the wasm build).

## Chunks

### Chunk A — Compiler-verified blocker sweep
- **Scope:** Install the `wasm32-unknown-unknown` target (`rustup target add`) and run `cargo check --target wasm32-unknown-unknown -p` over the candidate set in dependency order: `infinity-protocol`, `rap-protocol`, `rap-client`, `infinity-provider-protocol`, `infinity-agent-core`, then `sandbox-core`, `infinity-mcp-bridge`. Record every error verbatim as the definitive blocker list. Supplement with `cargo tree --target wasm32-unknown-unknown -e features -p <crate>` for failing crates, and targeted `grep`s for blocking APIs (`std::process`, `std::thread`, `std::fs`, `tokio::net|fs|time`, `std::time::SystemTime/Instant`) in the core crates. Verify tokio / reqwest / rhai wasm support claims from primary sources (docs.rs feature docs / rhai book).
- **Files Changed:** append to `.kimchi/docs/wasm-overview-external-verification.md` (evidence) 
- **Depends On:** nothing
- **Accept When:** every core-adjacent crate has either a green `cargo check --target wasm32-unknown-unknown` or a verbatim error list; tokio/reqwest/rhai wasm support status confirmed from primary sources; grep inventory of blocking API usage in `infinity-agent-core` complete.
- **Test Coverage:** blocker evidence table (crate → status → verbatim error / grep hits) in the research note.
- **Open Questions:** none (the sweep itself resolves them).

### Chunk B — Overview: "WASM Build Readiness" section + build-order update
- **Scope:** New overview section with: (1) per-crate readiness table (compiles today / gated work needed / out of wasm scope) with evidence; (2) the required-work breakdown derived from real blockers — tokio feature strategy for `time`/`process`/`fs` in core (gating + browser equivalents), sandbox-core native/browser split (trait defs cross-platform, impls gated, following the existing `cfg(unix)` precedent), MCP stdio gating + HTTP/SSE transport as the wasm path, provider HTTP strategy (reqwest wasm feature set), test strategy (wasm-bindgen-test) — each as a concrete work item with files affected; (3) update §7 Build Order to insert "Phase 0: make the core crates compile for wasm32" ahead of the four existing phases.
- **Files Changed:** `docs/docs/WASM/overview.md`
- **Depends On:** Chunk A
- **Accept When:** every work item traces to a compiler error or grep evidence; per-crate table matches the sweep results; §7 build order includes the readiness phase.
- **Test Coverage:** markdown structural checks (fences/tables); cross-reference work items → evidence rows.
- **Open Questions:** none.

### Chunk C — Audit + decisions log updates
- **Scope:** `audit.md`: add Appendix C "Codebase WASM-readiness audit" (blocker evidence, per-crate status, method: compiler + grep + primary-source dep support). `decisions.md`: add D14 (readiness-audit method & the gating strategy decision, incl. rejected alternatives such as "switch core off tokio entirely" vs "feature-gate"), plus revisit triggers (tokio wasm `time` support status; rhai wasm maturity).
- **Files Changed:** `docs/docs/WASM/audit.md`, `docs/docs/WASM/decisions.md`
- **Depends On:** Chunks A, B
- **Accept When:** every overview readiness claim cites Appendix C evidence; D14 references the sweep results.
- **Test Coverage:** cross-reference check between overview §readiness, Appendix C rows, and D14.
- **Open Questions:** none.

## Verification Strategy
- **Chunk A:** verbatim `cargo check` output captured in the research note; `cargo tree` confirms which transitive deps fail; primary-source quotes for tokio/reqwest/rhai wasm support.
- **Chunk B/C:** grep cross-references (work item → evidence ID); markdown structural checks; feature-preservation of all existing sections untouched.

## Decision Log
- **Method = compiler-first:** the definitive audit is `cargo check --target wasm32-unknown-unknown` per crate; dep-graph analysis and API greps are corroboration, not substitutes. Installing the rustup target is an environment-only change (reversible, no repo impact).
- **Scope = the crate set the fork would actually compile for wasm** (protocol/core/bridge/sandbox seams); daemon/lambda/server binaries are documented as out-of-wasm-scope rather than forced to compile.
- **Additive increment:** existing overview sections, audit rows, and decisions D1–D13 remain untouched except where §7 Build Order gains Phase 0.

## Risks
- **Full-workspace `cargo check` duration** (many deps compile per target): mitigation — check per-crate in dependency order, so the sweep stops at the first meaningful failure boundary; background the long commands and keep working.
- **tokio/reqwest wasm support drift:** mitigation — confirm from docs.rs/official docs, record versions and dates.
- **`rhai` on wasm** (interpreter is pure Rust but feature-dependent): verify from the Rhai book; flag if wasm features change API surface.