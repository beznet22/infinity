<!-- kimchi-work-id: 54687cf6-4e74-4379-adce-782286f5694f -->
# Plan Addendum — Capture Host-Provided HTTP Findings (D15 + overview §9.4)

## Goal
Record the verified answer to "can hosts plug in their own HTTP?" (browser → fetch, Tauri v2 → reqwest re-export/scoped fetch, Workers → fetch/`worker::Fetch`) into the WASM docs: research note evidence, overview §9.4, and decision D15.

## Constraints
- Additive only: no changes to existing sections/rows of overview.md, audit.md, decisions.md (pure insertions + one file append).
- All findings already verified this session (in-repo trait inventory + Tauri plugin docs + Cloudflare crates doc); no new research needed.

## Chunks

### Chunk A — Three doc edits (single execution step)
- **Files Changed:**
  - `.kimchi/docs/wasm-overview-external-verification.md` — append "§7 Host-provided HTTP research": in-repo seam inventory (`HttpClient` `rap-client/src/http.rs:8-61` + `ToolsetCache`; impls `SimpleHttpClient`, `RapHttpClient` `rap_http.rs:90`; test mocks `rap_tool.rs:227`/`builder.rs:49`; `CallbackClient` `rap-protocol/src/lib.rs:241`; generic consumer `system/config.rs:38-40`; `#[async_trait(?Send)]` precedent in agent-core system traits) + Tauri v2 plugin facts (reqwest re-export, scoped fetch, enforced in plugin commands.rs) + Cloudflare facts (reqwest-wasm official, hyper Client not wasm-friendly, `worker::Fetch`).
  - `docs/docs/WASM/overview.md` — insert "### 9.4 The HTTP seam: hosts bring their own client" before the footer: seam description + per-host impl matrix table (native/Tauri/browser/Workers) + scope caveat (LLM streaming stays on the provider seam).
  - `docs/docs/WASM/decisions.md` — insert "## D15 — Host-provided HTTP: keep the `HttpClient` seam; one impl per host" before "## Revisit triggers": question, answer (seam already exists), decision (per-host impls; W2 as browser enabler), rejected alternatives (hard-coupling all hosts to native reqwest; moving LLM streaming onto `HttpClient`), evidence pointers.
- **Depends On:** nothing (research complete)
- **Accept When:** three files contain the new content; markdown structure checks pass (balanced fences, consistent tables); cross-references resolve (§9.4 ↔ D15 ↔ research note §7).
- **Test Coverage:** structural grep checks + cross-reference verification (same method as prior chunks).
- **Open Questions:** none.

## Verification Strategy
- `grep` for the three new markers (`§7. Host-provided HTTP`, `### 9.4`, `## D15`); table/fence structural checks; confirm existing content untouched (spot-check section totals in audit.md unchanged).

## Decision Log
- **Placement:** overview §9.4 (under readiness) rather than §2.4 — the finding emerged from the readiness audit and pairs with W2; D15 records the strategy decision.
- **No new sections in audit.md:** this is new verified research, not a claim-audit correction — evidence lives in the research note, decisions in D15 (consistent with how chrome-devtools-mcp was handled).

## Risks
- Minimal — pure doc insertions with verified content; the only care point is not disturbing existing sections (mitigated by surgical insert-before-marker edits).