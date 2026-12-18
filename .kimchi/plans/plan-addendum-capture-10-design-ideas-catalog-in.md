<!-- kimchi-work-id: 54687cf6-4e74-4379-adce-782286f5694f -->
# Plan Addendum — Capture §10 Design-Ideas Catalog into the Blueprint

## Goal
Add the brainstormed design-idea catalog (12 ideas, each anchored to a verified codebase pattern) to `docs/docs/WASM/overview.md` as §10, with a new **[idea]** status legend so proposals stay distinct from plan/verified content.

## Constraints
- Additive: legend line + intro range update + §10 insertion before the footer; zero changes to existing sections/rows.
- Every idea cites its pattern's evidence (`file:line` or verified source) — no unevidenced claims.

## Chunks

### Chunk A — Single doc update (overview.md)
- **Files Changed:** `docs/docs/WASM/overview.md`
- **Edits (3, surgical):**
  1. Status legend gains: `**[idea]** = proposed design (§10) — brainstormed, awaiting a decision before it enters the build plan.`
  2. Intro range "7–9" → "7–10", with "then what the existing patterns make cheap (§10)".
  3. Insert `## 10. Design Ideas: Exploiting the Existing Patterns for WASM [idea]` before the footer — four themed subsections (Runtime model: browser-native step mode, edge-hosted RAP callback relay, offline-first threads via DeferQueue; Injection & assembly: HostCtx capability bundle, timer-as-capability via WakeupScheduler promotion, CI readiness gate, headless wasm tests via mock pattern; Tools & sandbox: one sandbox contract with hot failover, capability-based tool permissions in thread config, MCP-over-RAP for browser agents; Continuity & UX: observer fan-out tabs-as-renderers, cross-host session migration) — each as a table row: idea / pattern exploited (evidence) / what it buys. Closing note: promote ideas via D16+ decisions + §7 build order; HostCtx and callback relay flagged highest-leverage.
- **Depends On:** nothing (content fully derived this session)
- **Accept When:** §10 present with 12 ideas, each with evidence anchor; legend/intro updated; markdown structure checks pass (fences even, tables consistent); existing sections byte-identical except the two header lines.
- **Test Coverage:** structural greps (`## 10.`, `[idea]` count, table-column consistency, fence balance).
- **Open Questions:** none.

## Verification Strategy
- grep markers + table/fence structural checks; confirm existing section counts unchanged (§1–§9 untouched).

## Decision Log
- **Catalog in overview (§10) rather than a separate brainstorm file:** the overview is the fork blueprint and the ideas are design proposals tied to its §9 evidence; decisions.md stays strictly for decided items (consistent with D1–D15 pattern).
- **[idea] status tag added** to keep proposal-vs-plan-vs-verified separation crisp (the doc's established framing device).

## Risks
- Minimal — pure insertion with pre-derived content; the only care point is surgical anchoring before the footer (verified anchor exists).