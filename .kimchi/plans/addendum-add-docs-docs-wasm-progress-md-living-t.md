<!-- kimchi-work-id: 54687cf6-4e74-4379-adce-782286f5694f -->
# Addendum — Add `docs/docs/WASM/PROGRESS.md` (living tracker)

## Goal
Create a living progress tracker for the fork effort: completed blueprint/audit/decisions work, the Phase 0–4 implementation status, the W1–W10 Phase-0 checklist (already fixed by D14/overview §9.2), and the verification gates with current baselines.

## Constraints
- New file only; no existing docs touched.
- Statuses must reflect verified reality (e.g., readiness baseline = 1 green / 6 red; `check.bash` host-green but `jj` prerequisite missing in dev env; feature preservation 100%).
- Phases 1–4 and the detailed chunk breakdown stay ⬜ "pending the implementation plan" — that plan is the next deliverable (tracked as in-progress), and PROGRESS.md will be updated as its chunks complete.

## Chunks

### Chunk A — Create `docs/docs/WASM/PROGRESS.md`
- **Files Changed:** `docs/docs/WASM/PROGRESS.md` (new)
- **Content (8 sections):**
  1. Header: purpose, status legend (✅/🔶/⬜/🚫), links to overview/audit/decisions/research note, last-updated date 2026-11-17.
  2. §1 Blueprint, Audit & Decisions — ✅ COMPLETE table: backup, fact-checks, compiler sweep (1 green/6 red → W1–W10), toolchain research, 53-row audit, overview rewrite §1–§10, D1–D17, cloud-optional verification.
  3. §2 Implementation Plan (Phases 0–4) — 🔶 IN PROGRESS: Phase table (0 readiness / 1 core traits / 2 Android archetype / 3 browser runtime / 4 worker archetype), all ⬜, noting the detailed chunk plan is the next deliverable.
  4. §3 Phase 0 checklist — W1–W10 + CI gate as checkbox rows with files and status ⬜ (per D14, overview §9.2); gate statement + current baseline.
  5. §4–§7 Phase 1–4 summaries — one short paragraph each with decision pointers (D4/D9/D10/D11/D12/D17), all ⬜.
  6. §8 Verification Gates — table: wasm32 check (1 green/6 red → target all green), `check.bash` (host-green, wasm gate absent, `jj` env note), native tests green baseline, feature preservation 100%.
- **Depends On:** none
- **Accept When:** file present with all 8 sections; statuses match verified reality; links resolve to the sibling docs; tables structurally consistent.
- **Test Coverage:** structural checks (table columns, link targets exist).
- **Open Questions:** none.

## Verification Strategy
- `grep` section markers; `wc -l`; link-target existence check; table-column consistency awk pass (same method as prior chunks).

## Decision Log
- **Location:** `docs/docs/WASM/PROGRESS.md` (part of the docs set per D13; not wired into docusaurus sidebars).
- **Granularity:** Phase 0 gets per-work-item checkboxes (W1–W10 are fixed scope); Phases 1–4 stay summary-level until the detailed implementation plan (next deliverable) defines their chunks — then PROGRESS.md grows their checklists.
- **Single tracker:** one file for both the completed audit work and upcoming implementation, so session restarts recover state from one place.

## Risks
- Minimal — new file only; statuses grounded in this session's verified results.