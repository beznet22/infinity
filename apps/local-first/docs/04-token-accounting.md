> **Token accounting from provider stream to local UI.**
> Documents today’s fields, overwrite/drop points, and the durable per-round ledger needed by an external host.
> Cached and reasoning tokens are treated explicitly rather than folded into one number.

## Existing types

| Type | Fields | Where | Semantics |
|---|---|---|---|
| `infinity_provider_protocol::Usage` | `input_tokens: u64`, `output_tokens: u64`, `total_tokens: u64`, `cached_input_tokens: u64` | [`completion.rs`](../../../crates/infinity-provider-protocol/src/completion.rs) | Provider-reported usage for one model response. `total_tokens` may be provider-supplied or computed. `cached_input_tokens` is a subset/read count, not an additive category. |
| `infinity_protocol::TokenUsage` | optional `input_tokens`, `output_tokens`, `total_tokens` | [`infinity-protocol/src/lib.rs`](../../../crates/infinity-protocol/src/lib.rs) | Client-facing daemon message. No cached field. |
| `AgentEvent::CompletionFinished` | `usage: Option<Usage>` | [`system/events.rs`](../../../crates/infinity-agent-core/src/system/events.rs) | One event per step; value is the last `Final` from the step. |
| `StepOutcome::Completed` | `usage: Option<Usage>`, `context_window: usize` | [`system/thread.rs`](../../../crates/infinity-agent-core/src/system/thread.rs) | Returned by the step to the driver. |
| Driver-local `total_tokens` | `u64` | [`system/local/driver.rs`](../../../crates/infinity-agent-core/src/system/local/driver.rs) | Overwritten with the latest `usage.total_tokens`; used only for the 75% auto-compaction threshold. |
| Daemon `total_tokens_used` | `usize` | [`infinity-daemon/src/memory_store.rs`](../../../crates/infinity-daemon/src/memory_store.rs) | Persisted per thread; overwritten by `CompletionFinished`, reset on `CompactionApplied`. |
| `TokenUsage` in UI | optional three fields | [`infinity-protocol`](../../../crates/infinity-protocol/src/lib.rs) | UI has no cached/reasoning breakdown. |

There is **no reasoning-token field anywhere** in the workspace. `cached_input_tokens` is populated by Bedrock and rig adapters but discarded at every client-facing boundary.

## Current data flow

```mermaid
sequenceDiagram
  participant Provider
  participant Stream as run_completion
  participant Thread as Thread::step
  participant Driver
  participant Observer as Daemon/CLI
  participant Store

  Provider-->>Stream: Final(Usage)
  Stream-->>Thread: CompletionEvent::Action(Done)
  Note over Thread: last Done wins, earlier rounds overwritten
  Thread->>Store: history.sync()
  Thread-->>Driver: AgentEvent::CompletionFinished { usage }
  Thread-->>Driver: StepOutcome::Completed { usage, context_window }
  Driver->>Driver: total_tokens = usage.total_tokens
  Observer->>Store: set_total_tokens_used(total_tokens)
```

Exact behavior:

1. Usage is carried only by `StreamChunk::Final(FinalResponse { usage })`.
2. `run_completion` can produce multiple `Done` actions in one step when it loops back after a sync tool, unknown-tool rejection, injected-event rejection, or retry.
3. `Thread::handle_completion_event` overwrites its local `usage` on every `Done` with a value. It does **not** accumulate.
4. `CompletionFinished` is emitted once per step after `history.sync()`.
5. The driver overwrites `total_tokens` with `usage.total_tokens`; the threshold is:

   ```text
   auto-compaction when total_tokens > context_window * 3 / 4
   ```

6. `context_window == 0` means “unknown”; no auto-compaction.
7. The daemon observer writes the latest `total_tokens` into the thread record. It resets to zero on `CompactionApplied`.
8. No per-message or per-round usage is persisted. `InfinityMessage` has no usage field; `ConversationStore` has no usage method.
9. `infinity-wasm` IndexedDB stores persist messages/thread/state but **no token usage**.
10. The browser provider synthesizes `Final` with `usage: None` because its HTTP path does not parse token counts.
11. Cancellation, fatal errors, and exhausted retries produce no `Final`, so usage is lost.

## Attribution levels

| Level | Current status | Required semantics |
|---|---|---|
| Provider request/round | Only the last `Final` survives in the step | One row per model invocation, with provider/model/round/context window |
| Turn/step | `CompletionFinished` has the last usage, not a sum | Sum all rounds; preserve per-round detail |
| Assistant message | Absent | Link the rounds that produced this message; an assistant message may have multiple rounds |
| Thread | Daemon stores last value; driver local; browser none | Sum durable round rows; also expose latest context occupancy |
| Session/root | Aggregate child threads on read | Query aggregate, do not duplicate mutable totals |

## Recommended ledger

**LF-D5:** persist each provider response as a `token_usage` row and derive turn/thread totals. Do not keep one overloaded `total_tokens_used` counter.

### Schema

```sql
CREATE TABLE token_usage (
  usage_id           TEXT PRIMARY KEY,
  session_id         TEXT NOT NULL,
  thread_id          TEXT NOT NULL,
  turn_id            TEXT NOT NULL,
  message_id         TEXT,             -- assistant/step message when known
  round_index        INTEGER NOT NULL,
  provider_id        TEXT NOT NULL,
  model_id           TEXT NOT NULL,
  context_window     INTEGER NOT NULL, -- 0 = unknown
  input_tokens       INTEGER NOT NULL,
  output_tokens      INTEGER NOT NULL,
  cached_input_tokens INTEGER NOT NULL,
  reasoning_tokens   INTEGER NOT NULL DEFAULT 0,
  total_tokens       INTEGER NOT NULL,
  recorded_at_ms     INTEGER NOT NULL,
  source             TEXT NOT NULL,    -- provider | estimated | recovered
  UNIQUE(thread_id, turn_id, round_index)
);
CREATE INDEX idx_token_usage_thread ON token_usage(thread_id);
CREATE INDEX idx_token_usage_session ON token_usage(session_id);
```

`reasoning_tokens` is a **to-build protocol field**. Until providers expose it, write `0` and mark `source` accordingly; never infer it from text length.

### Formulas

- `round_total = provider.total_tokens` when supplied; otherwise `input + output`.
- `cached_input_tokens` is informational and a subset of input. Do not add it to totals.
- `turn_context_tokens = last round.total_tokens` (context occupancy).
- `turn_billed_input = sum(round.input_tokens)`.
- `turn_billed_output = sum(round.output_tokens)`.
- `turn_billed_total = sum(round.total_tokens)`.
- `thread_context_tokens = latest round total in the thread branch` (not a sum).
- `thread_cumulative = sum(all round totals in the thread and descendants, when requested)`.
- Session/root totals are computed by query, not stored in a mutable counter.

### Write points

1. Provider adapter returns `Final(usage)`.
2. `run_completion` assigns a stable `completion_id` with `{group_id}-{message_id}-completion-{counter}` (already present) and yields `Done`.
3. `Thread::handle_completion_event` records a round usage object instead of overwriting.
4. Before `CompletionFinished`, persist all rounds from this step in the same transaction as history `sync`.
5. `CompletionFinished` carries both:
   - `step_usage`: aggregate for the step;
   - `rounds`: optional ordered per-round list, or the host queries the ledger by `turn_id`.
6. `StepOutcome` exposes the aggregate and the latest context occupancy.
7. Driver compaction uses latest context occupancy, never cumulative spend.

### Compaction

- Keep all `token_usage` rows after compaction; they are billing/audit facts.
- Mark the turn that triggered compaction.
- Reset only the **context occupancy** cursor after `CompactionApplied`; do not reset cumulative spend.
- A compaction child has its own thread id and usage rows. Parent queries should distinguish:
  - `context_of_current_branch`: parent tail + latest child compaction? The runtime’s history after compaction is a summary + tail; the next provider call reports the true occupancy.
  - `cost_including_descendants`: sum all rows.
- The next successful model call after compaction repopulates context occupancy from its `Final`.

### Restart

- Load latest round by `(recorded_at, rowid)` for the branch to initialize the auto-compaction threshold.
- Do not trust a driver-local counter from before restart.
- If the last row is missing usage (`usage: None`), keep the previous context value and mark the turn `unmetered`; do not assume zero.
- A crash between history commit and usage commit is possible unless both are in one transaction. The recommended store writes history and usage together.

### UI contract

Display two distinct values:

| UI value | Source |
|---|---|
| Context used | `latest round.total_tokens / context_window` |
| Session spend | `sum(round.total_tokens)` across the desired thread tree |
| Cached input | `sum(cached_input_tokens)` informational |
| Reasoning | `sum(reasoning_tokens)` when supported |
| Unmetered turns | count of assistant turns with no usage row |

Do not label `total_tokens_used` as cumulative unless it is actually computed as a sum.

## Required protocol change

Current `Usage` cannot represent the recommendation completely:

1. Add `reasoning_tokens: u64` with serde default 0.
2. Keep `cached_input_tokens`; document it as a subset of input.
3. Add an optional `provider_request_id` for deduplicating repeated provider callbacks.
4. Add `context_window` at the provider response or resolve it from `ModelEntry` at the call site.
5. Preserve `cached_input_tokens` in `infinity_protocol::TokenUsage` and daemon display.
6. Never derive a per-turn total by subtracting cached tokens from input unless the provider explicitly documents that behavior. Providers differ.

## Failure and retry accounting

- A retry that produced no `Final` has no billable usage known to the runtime. Record a row with `source="unmetered"` only if the host has provider-side billing data.
- `CompletionFinished { usage: None }` is ambiguous between “provider omitted usage”, “cancelled”, and “retry exhausted”. Persist a reason alongside the turn:
  - `completed_with_usage`
  - `completed_without_usage`
  - `cancelled`
  - `failed`
- Sync-tool loop-back rounds must each produce a row; the last round is not the whole step.
- Context-overflow recovery attempts that fail before `Final` are unmetered; do not copy the previous round’s usage.
- An interrupted stream may have consumed input tokens with no usage returned. Mark the turn unmetered rather than zero.

## Acceptance tests

1. Two sync-tool rounds in one step create two usage rows and a summed step usage.
2. Auto-compaction uses the latest round’s `total_tokens`, not the sum.
3. `/compact` resets context occupancy but not cumulative spend.
4. Restart reports the last persisted context occupancy.
5. An interrupted turn creates an explicit unmetered/cancelled state.
6. Browser IndexedDB survives a reload with usage rows and reports the same context percentage.
7. Android/desktop SQLite and browser SQLite produce identical aggregates for the same event log.
8. Cached tokens do not increase any billed total.
9. A provider that reports `total_tokens` different from `input+output` is trusted, with the raw values retained.
10. Token rows are linked to the assistant turn and survive compaction.
