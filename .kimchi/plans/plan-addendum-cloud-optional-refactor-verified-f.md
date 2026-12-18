<!-- kimchi-work-id: 54687cf6-4e74-4379-adce-782286f5694f -->
# Plan Addendum — Cloud-Optional Refactor (verified first)

## Goal
Reframe the blueprint so full-featured local operation — **including long-running tasks — is the guarantee**, and Cloudflare Workers / Agents is an explicit optional accelerator. Verification was completed first (see below); this plan only records the verified result.

## Constraints
- Additive/surgical: intro sentence, new §2.5, one §10.1 row tweak, D17, research-note append; no other sections touched.
- Every claim in the new content carries session-verified evidence.

## Verification Already Completed (2026-11-17)
1. **Android long-running without cloud:** Tauri v2 `tauri-plugin-background-service` — foreground service + `START_STICKY` (docs.rs verified); Android 15 FGS timeout policies = the very-long caveat.
2. **Browser long-running:** SharedWorker slices while open; Chrome M87+ hidden-page timer throttling (~1/min) delays wakes without breaking slice invariants (Chromium blog + MDN verified); tab close = hibernate/resume (native model).
3. **Direct LLM without intermediary:** Anthropic CORS via `anthropic-dangerous-direct-browser-access: true` (2024-08, re-verified empirically 2026-07); OpenAI browser-direct `ACAO: *` with SSE.
4. **RAP callbacks without cloud:** callback URLs host-agnostic (spec); `callback_server.rs:16-18` binds loopback; user's own `infinity-daemon` = non-cloud always-on endpoint.
5. **Local tools:** Shizuku/app-sandbox (Android), wasmsh+OPFS (browser). Evidence appended to research note during execution.

## Chunks

### Chunk A — Single execution step (4 files)
- **Files Changed:**
  - `.kimchi/docs/wasm-overview-external-verification.md` — append §8 (verification evidence: foreground-service plugin, CORS facts, throttling sources, callback hosting, conclusion).
  - `docs/docs/WASM/overview.md` — (1) intro rewritten: runs fully on-device/in-browser *including long-running tasks with no cloud dependency (§2.5)*; Cloudflare = optional accelerator, never a requirement. (2) Insert **§2.5 Cloud-optional by design (verified)** before §3: capability/boundary table (long-running execution, surviving app/tab death, LLM calls, callbacks while active, events while closed, heavy tool execution — each with Android column, browser column, evidence) + "what genuinely benefits from the optional edge" paragraph. (3) §10.1 relay row retitled "Optional edge-hosted RAP callback relay" with the self-hosted-`infinity-daemon` non-cloud alternative.
  - `docs/docs/WASM/decisions.md` — insert **D17 — Cloud-optional by design** before Revisit triggers: requirement, verification record, decision, rejected alternatives (edge as required backbone; claiming events-while-closed with zero infrastructure).
- **Depends On:** none (verification done)
- **Accept When:** intro no longer presents cloud as a pillar; §2.5 present with evidence-anchored table; §10.1 marks relay optional; D17 records requirement + verification; tables/fences structurally clean; §1–§10 otherwise untouched.
- **Test Coverage:** structural checks (fences, table columns, section count 11) + grep markers (`## 2.5 Cloud-optional`, `## D17`, `§8. Cloud-optional`).
- **Open Questions:** none.

## Verification Strategy
- Same structural greps + anchor asserts used in prior chunks; confirm existing content untouched outside the listed edits.

## Decision Log
- **Verification before refactoring** (user requirement): all five claims verified from primary sources before any doc change; the refactor only records verified conclusions.
- **§2.5 placement:** a pillar-level subsection (after §2.4) because cloud-optionality is an architectural guarantee, not an implementation detail.
- **audit.md untouched:** this is a new user requirement, not a correction of an original-claim verdict — consistent with how chrome-devtools-mcp and D14/D15 were handled (research note + decisions + overview only).

## Risks
- Minimal — verified content, surgical inserts with asserted anchors (same method as prior chunks).