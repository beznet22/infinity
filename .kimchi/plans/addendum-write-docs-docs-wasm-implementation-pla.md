<!-- kimchi-work-id: 54687cf6-4e74-4379-adce-782286f5694f -->
# Consolidation Pass — Correct Docs, Re-issue Implementation Plan, Rewrite PROGRESS.md

## Goal
Fix the 12 flaws found in the full docs re-read (F1–F12), then re-issue `implementation-plan.md` with corrected decision numbering, then rewrite `PROGRESS.md` so it (a) links the plan, (b) carries per-chunk checklists, and (c) stops asserting unverified gate states.

## Constraints
- Surgical edits with asserted anchors (script aborts if any anchor drifted); no restructuring beyond the listed fixes.
- No new claims: every correction removes an internal contradiction or states a verified fact.
- PROGRESS.md must not claim any gate is green unless verified this session.

## Flaw register (F1–F12)

| # | Where | Flaw | Fix |
|---|---|---|---|
| F1 | overview §8 | cites `audit.md` §8 (nonexistent) | → `audit.md` Appendix C + research note §4 |
| F2 | overview §9.1 | tokio cap stated two ways; contradicts audit #8194 | → cap includes `time`; `time` compiles but panics at runtime |
| F3 | overview §9.2 W3 | edge relay presented as the fix — contradicts D17 | → in-page first; user's own daemon; relay optional |
| F4 | overview §9.4 browser row | names `?Send` as *the* fix; plan §0.2 prefers wrapper | → both candidates, decided in plan §0.2 |
| F5 | overview §10 intro | "D16+" (taken) | → "D18+" |
| F6 | overview §10.1 | cites "§4.13" (no such subsection) | → "§4 table; D7" |
| F7 | decisions D15 | same over-specification as F4 | → both candidates → plan §0.2 |
| F8 | decisions D13 | "three artifacts" — five exist now | → post-audit update note |
| F9 | audit totals | 14+17+7+4+12 = 54 vs "53 rows" unexplained | → "54 verdict assignments across 53 rows" + split explanation (numbers were correct) |
| F10 | audit Appendix C | #8194 includes `time` but no compile-vs-panic note | → "compiling ≠ working" note |
| F11 | PROGRESS §8 | false claims: "`check.bash` full suite green" (aborts at `jj`) and "native tests green (pre-fork baseline)" (never run) | → "not runnable in dev env" / "not verified this session" |
| F12 | implementation plan | decision numbering chronologically wrong (HostCtx numbered before earlier SliceTimer) | → **D18 = `SliceTimer`** (§0.5), **D19 = `HostCtx`** (§1.4), **D20 = relay** (Phase 4) |

## Chunks

### Chunk A — Doc corrections (F1–F11)
- **Files Changed:** `docs/docs/WASM/overview.md` (6 anchored edits: §8 evidence pointer; §9.1 tokio cap; §9.2 W3 wording; §9.4 browser-row candidates; §10 "D18+"; §10.1 citation). `docs/docs/WASM/decisions.md` (2 edits: D15 candidates; D13 artifact update). `docs/docs/WASM/audit.md` (2 edits: totals explanation; Appendix C compile-vs-panic note).
- **Depends On:** none
- **Accept When:** all 10 anchors replaced; `grep` finds zero occurrences of `audit.md` §8, `§4.13`, `D16+`, `full suite green`, `pre-fork baseline`; tables/fences clean.
- **Test Coverage:** assert-on-replace (fails loudly), post-write grep for banned strings, fence/table consistency pass.
- **Open Questions:** none.

### Chunk B — Create `docs/docs/WASM/implementation-plan.md` (re-issued, F12-corrected)
- **Files Changed:** `docs/docs/WASM/implementation-plan.md` (new)
- **Content:** ground rules; promoted decisions **D18 `SliceTimer` / D19 `HostCtx` / D20 optional relay** (chronological); **Chunk 0 (Phase 0)** sub-chunks 0.1 build config (getrandom `wasm_js`, uuid `js`, `check.bash` gate) · 0.2 `rap-protocol` `!Send` resolution (wrapper-first, `?Send` fallback, decision note required) · 0.3 `rap-client` native gating + `CallbackIngest` seam · 0.4 `infinity-protocol` path injection · 0.5 `infinity-agent-core` `SliceTimer` (D18) + `std::fs` removal + `system/local` gating · 0.6 `sandbox-core` native feature split · 0.7 `infinity-mcp-bridge` stdio gating · 0.8 sweep/record; **Chunk 1 (Phase 1)** `SandboxExecutor`, `SliceRunner` (Lambda refactor), `AgentCoordinator` (daemon refactor), `HostCtx` (D19), native MCP HTTP/SSE; **Chunk 2 (Phase 2)** Android archetype incl. WhatsApp prototype allowed to fail; **Chunk 3 (Phase 3)** browser runtime (wasm `HostCtx`, wasmsh/OPFS, SharedWorker eventing, dev loop); **Chunk 4 (Phase 4)** `infinity-remote-adapters` + worker archetype + optional relay (D20) + cloud-optional regression check; verification strategy; 7-row risk table; 4 open questions. Each chunk: goal, files, accept criteria, exit criteria.
- **Depends On:** Chunk A
- **Accept When:** W1–W10 all mapped; D18/D19/D20 refs match their phases; per-chunk accept criteria present; structure checks pass.
- **Test Coverage:** grep W-coverage and decision numbering; table/fence checks.
- **Open Questions:** none blocking.

### Chunk C — Rewrite `docs/docs/WASM/PROGRESS.md`
- **Files Changed:** `docs/docs/WASM/PROGRESS.md` (full rewrite)
- **Content:** header with links incl. `implementation-plan.md` and note "D1–D17 recorded · D18–D20 planned"; §1 completed work (unchanged statuses); §2 plan index + phase table with **chunk IDs** (0.1–0.8, 1.1–1.5, 2.1–2.4, 3.1–3.4, 4.1–4.3) all ⬜; §3 Phase 0 checklist W1–W10 + CI (W2 both candidates; W5 → D18); §4–§7 Phase 1–4 summaries referencing chunk IDs and D19/D20; §8 **corrected gates** (wasm 1 green/6 red verified; `check.bash` not runnable — `jj` prerequisite; native tests not yet verified; feature preservation 100% verified); last-updated 2026-11-17.
- **Depends On:** Chunk B (chunk IDs must match)
- **Accept When:** no unverified green claim; plan linked; chunk IDs match Chunk B exactly; structure checks pass.
- **Test Coverage:** PROGRESS↔plan chunk-ID cross-check (script comparing both ID lists); banned-string grep; table/fence checks.
- **Open Questions:** none.

## Verification Strategy
1. Asserted-anchor replacements — any drift aborts before subsequent writes.
2. Banned-string grep post-write (`audit.md` §8, `§4.13`, `D16+`, `full suite green`, `pre-fork baseline`).
3. Cross-document consistency: W1–W10 coverage in the plan; chunk-ID sets equal in plan and PROGRESS; D18–D20 referenced consistently (SliceTimer→0.5, HostCtx→1.4, relay→4.x).
4. Structure: fence balance + table column consistency on all three touched/new files.

## Decision Log
- **Corrections before re-issuing the plan** (user's stated order): the plan is written against corrected docs so it cannot inherit stale references.
- **Single consolidated submission**: the three deliverables are sequential and write-gated together; splitting would repeat the same approval cycle.
- **PROGRESS.md is a pure tracker** — links the plan instead of duplicating chunk detail: one source of truth per concern (spec in implementation-plan.md, status in PROGRESS.md).
- **F9 recorded as clarification, not correction** — the audit's arithmetic was right; only the explanation was missing. Rewriting correct numbers would have introduced error.
- **F12 fixed by renumbering, not by reordering work** — the phases stay as agreed (SliceTimer genuinely belongs to Phase 0), only the decision IDs move.

## Risks
- **Anchor drift** across three files: assert-on-replace makes a partial run abort cleanly.
- **PROGRESS/plan divergence**: eliminated by generating both from the same chunk-ID set and cross-checking in step 3.
- **Interruption mid-run**: chunks are ordered A → B → C so the tracker never claims more than the repo contains.