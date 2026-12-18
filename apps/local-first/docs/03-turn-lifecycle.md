> **Event-by-event turn lifecycle of the local Infinity runtime.**
> Mirrors `event_processor.rs`, `system/thread.rs`, `system/local/driver.rs`, and `system/events.rs`.
> Includes cancellation, deferral, subscriptions, compaction, and external-host obligations.

## Event vocabulary

`AgentEvent` is defined in [`system/events.rs`](../../../crates/infinity-agent-core/src/system/events.rs). It is `Debug + Clone`, **not serde** and not `PartialEq`.

| Event | Payload | Emitted when | Where |
|---|---|---|---|
| `UserInput` | `{text}` | A ready user text was accepted. A leading `<interrupt>` is stripped for display. | `prepare_one` → `emit_input_echo` |
| `ToolResult` | `{segments: DisplaySegment[]}` | A ready asynchronous tool result is accepted, or a synchronous tool returns text. | `emit_input_echo`; `handle_completion_event(SyncToolResult)` |
| `SubscriptionEvent` | `{name, text}` | An **inlined** subscription event/thread report/parent message enters history. Spawned-child events emit nothing in the parent. | `emit_input_echo` |
| `OAuthRequired` | `{auth_url}` | A tool server sent an OAuth challenge. Not added to history. | `prepare_one` |
| `CompactionApplied` | `{}` | The prepare phase applied a stored compaction summary (even if the split was a no-op). | `prepare_one` |
| `CompletionStarted` | `{}` | Immediately before the model stream starts. Once per **step**, not per inner model round. | `step_no_defer` |
| `TextChunk` | `{text}` | Assistant text delta. | `handle_completion_event` |
| `ThinkingStarted` | `{}` | First reasoning delta in a thinking block. | `handle_completion_event` |
| `ThinkingChunk` | `{text}` | Reasoning text or “Invoking tool: …” delta. | `handle_completion_event` |
| `ThinkingEnded` | `{}` | End of reasoning or turn abort. | `handle_completion_event` |
| `ToolCall` | `{name, args, display_as}` | Model requested a tool, sync or async. | `handle_completion_event` |
| `CompletionFinished` | `{usage: Usage?}` | After history is committed to the store. Once per step. | `step_no_defer`, after `history.sync()` |
| `UserChoiceRequired` | `{choice: UserChoice}` | A tool server requested a choice; persisted before emission. | `prepare_one` |
| `UserChoiceDismissed` | `{choice_id}` | A choice was answered or its pending tool call was interrupted; removed from state first. | `prepare_one`, `step_no_defer` |
| `Info` | `{text}` | Retry, error, auto-compaction notice, or other diagnostic. | driver/thread/event processor |

Supporting live state:

```rust
pub struct ReplaySnapshot {
    pub history: Vec<InfinityMessage>,      // committed + in-flight buffered turn
    pub current_thinking: Option<String>,   // accumulated reasoning text
    pub in_progress: bool,                  // true while a completion streams
    pub pending_choices: Vec<UserChoice>,
}
```

`ReplaySnapshot` is **not** an on-disk snapshot. Durable export is described in [Storage & sync](06-storage-and-sync.md#three-kinds-of-snapshot).

## Input contract

[`InputMessage`](../../../crates/infinity-agent-core/src/message.rs) is the unit accepted by the router:

```rust
pub struct InputMessage {
    pub content: InputMessageContent, // OAuth | UserChoice | User(UserContent)
    pub group_id: ThreadId,
    pub metadata: Option<serde_json::Value>,
    pub synthetic: Option<SyntheticKind>,
    pub display_as: Option<Vec<DisplaySegment>>,
    pub subscription: bool,
}
```

`SyntheticKind` variants:

- `SubscriptionEvent { tool_call_id, associative, final }`
- `ThreadReport { tool_call_id, child_thread_id }`
- `ParentMessage { tool_call_id }`
- `Compaction`
- `CompactionComplete`
- Legacy bare `SubscriptionEvent(ToolCallId)`

The dedup id is supplied separately to `InputSender::send_to_input_queue(message, dedup_id)`.

## State machine

```mermaid
stateDiagram-v2
  [*] --> Queued: input sender enqueues dedup id
  Queued --> Routed: router selects/spawns driver
  Routed --> Deferred: pending active tool + deferrable synthetic
  Deferred --> Routed: matching tool result or user text
  Routed --> Prepare: driver batch

  state Prepare {
    [*] --> Closed
    Closed --> Handled: closed thread
    Closed --> Compaction: compaction complete
    Compaction --> Handled: apply summary
    Closed --> Metadata
    Metadata --> OAuth: OAuth input
    Metadata --> Choice: user-choice input
    Metadata --> Synthetic
    Synthetic --> Handled: spawn child / stale event
    Synthetic --> Dedup
    Metadata --> Dedup
    Dedup --> Handled: duplicate / already answered
    Dedup --> Ready: accepted into history
  }

  Prepare --> Handled: no ready input
  Handled --> Idle
  Ready --> Streaming: completion starts

  state Streaming {
    [*] --> ModelRound
    ModelRound --> ModelRound: sync tool / unknown tool / retry
    ModelRound --> StreamDone: Done
    ModelRound --> ToolAction: ExecuteToolCall
    ModelRound --> Interrupted: cancel
  }

  Streaming --> Commit: text/tool turn flushed
  Streaming --> Commit: cancel flushes partial text
  Interrupted --> Commit
  Commit --> CompletionFinished
  CompletionFinished --> ToolDispatch: async action
  ToolDispatch --> Idle
  CompletionFinished --> Idle
  Idle --> Queued: next input or subscription
```

`CompletionStarted`/`CompletionFinished` bracket the whole **step**. A step can contain several model rounds because synchronous tools and retry paths loop inside `run_completion`.

## Phase 1 — intake and routing

Source: [`system/local/sender.rs`](../../../crates/infinity-agent-core/src/system/local/sender.rs), [`router.rs`](../../../crates/infinity-agent-core/src/system/local/router.rs), [`driver.rs`](../../../crates/infinity-agent-core/src/system/local/driver.rs).

1. Caller enqueues `(InputMessage, dedup_id)` on an unbounded channel.
2. Router selects over shutdown, driver exits, input, subscriptions.
3. Admission gate for **non-user-text** input:
   - `conversation_store.thread_exists(thread)`; `Ok(false)` drops.
   - `state_store.is_thread_stopped(thread)`; `Ok(true)` drops.
   - Store errors fail open with `tracing::warn!`, so the input is processed.
   - User text bypasses both gates because it is how a thread is created/resumed.
4. Live driver reused when its input sender is open; otherwise a driver future is spawned.
5. Driver emits `ThreadLifecycleEvent::Live`, loads `Thread`, installs a drop guard that emits `Idle`.
6. If no step is in flight, the driver drains the queue and flushes ready deferred events.
7. If a step is in flight:
   - A completion is selected against input and subscription.
   - Any user text cancels the step’s one-shot token and awaits it.
   - The first user text is prefixed with `<interrupt>` so the model sees the reason for the partial round; later user texts in the same batch are not prefixed.
   - Non-user input is batched without interruption.
   - A subscription request receives `ReplaySnapshot` and is acknowledged.
8. `CompactionComplete` input resets driver-local `compaction_triggered=false` and `total_tokens=0` before deferral filtering.

## Phase 2 — prepare and dedup

Source: [`event_processor.rs::prepare_input`](../../../crates/infinity-agent-core/src/event_processor.rs), [`thread.rs::prepare_one`](../../../crates/infinity-agent-core/src/system/thread.rs).

Exact order:

1. **Closed thread:** `is_thread_closed` → `Handled`. No events.
2. **Compaction complete:** `HistoryManager::apply_compaction` → `CompactionApplied`. The return bool is ignored; a no-summary/no-op split still emits the event.
3. **Compaction request:** spawn a child, mark it as a compaction thread, append a harness tool call and summarization instructions, enqueue the child seed → `Handled`. No parent event.
4. **Metadata:** `update_metadata` writes to `StateStore` for the **root** thread and updates in-memory metadata. This happens before OAuth, choices, and dedup, so even a duplicate can update metadata.
5. **OAuth:** assert `content_type == "oauth_required"` → `OAuthRequired { auth_url }`.
6. **User choice:** assert `content_type == "user_choice_required"` → `UserChoiceRequired`.
7. **Non-user content:** `Handled` after noting subscription status.
8. **Synthetic resolution:** find the original tool call by id in history, then persisted thread rows. Missing → warn + `Handled`.
   - `ThreadReport`, associative subscription, parent message: mint a new tool-call id, rewrite the result id, synthesize a `receive_event__injected` call, and mark final subscriptions for removal.
   - Non-associative subscription: spawn a child, seed it, optionally remove the subscription → `Handled`. Parent history is untouched.
9. Build `InfinityMessage` (`SubscriptionEvent` or `ToolResult`/`User`), then `HistoryManager::handle_content`.
10. `handle_content` returns:
    - `false` for an already processed id, an already answered tool result, or a stale tool result with no pending call. Stale results are **not** recorded as processed.
    - `true` after appending to unvalidated history and recording the dedup id.
11. If the input is a subscription result, record `add_active_subscription`.
12. `Ready` triggers `emit_input_echo`:
    - User text → `UserInput`.
    - Tool result → `ToolResult` with `build_display_segments(display_as, text)`.
    - Inlined subscription/report/parent → `SubscriptionEvent`.
    - If the result id matches a pending choice, remove it durably and emit `UserChoiceDismissed`.
13. Prepare errors emit `Info("Error: …")` and are treated as “not ready”; they do not fail the step.

## Phase 3 — completion and streaming

Source: [`Thread::step_no_defer`](../../../crates/infinity-agent-core/src/system/thread.rs), [`event_processor::run_completion`](../../../crates/infinity-agent-core/src/event_processor.rs).

Before the model call:

1. Resolve thread config and model (`ResolvedModel { provider, model_id, context_window, supports_image_input }`).
2. Drain interrupted tool calls:
   - Best-effort `notify_tool_cancelled` to the RAP server.
   - Await `remove_pending_user_choice`.
   - Emit `UserChoiceDismissed`.
3. If no input was ready, `history.sync()` and return `StepOutcome::Skipped` (no `CompletionStarted/Finished`).
4. Build tool definitions/registry and `ToolContext`.
5. Emit `CompletionStarted`; set `in_flight=true`.

Model stream:

1. Preamble = compiled default prompt + current thread identity/root + optional extra prompt.
2. Invoke provider with `max_tokens: None` and current tool list.
3. Initiation errors:
   - `Throttled`: `Info`, 30 s, retry.
   - `Transient`: `Info`, 5 s, retry.
   - `ContextOverflow`: recovery path.
   - Other: error.
4. Chunks:
   - First accepted chunk marks fresh inputs model-validated.
   - `Text` → history chunk + `TextChunk`.
   - `ToolCall` → `history.flush_turn()` then one of: inline sync execution, injected-tool rejection, unknown-tool rejection, or `CompletionAction::ExecuteToolCall`.
   - `ToolCallDelta` → thinking text (“Invoking tool: …” and argument deltas).
   - `Reasoning`/`ReasoningDelta` → `ThinkingStarted`/`ThinkingChunk`; unsigned reasoning is skipped.
   - `Final` → `ThinkingEnded` if needed, `flush_turn`, `Action(Done)`, then loop back if a sync/rejection round was injected.
5. Unexpected end: discard turn and retry up to 10 times; after that flush and error.
6. Transient/throttled chunk error: discard turn and retry. Overflow: discard and recover. Fatal: flush and error.
7. Cancel: flush partial text trimming reasoning, emit `ThinkingEnded` if thinking, return without `Done`.

## Phase 4 — commit and dispatch

1. Stream ends (normal, error, or cancel).
2. `in_flight=false`, `current_thinking=None`.
3. `history.sync()` writes pending messages and dedup ids to `ConversationStore`/`StateStore`.
4. Emit `CompletionFinished { usage }` **after** the commit barrier.
5. If the terminal action is `ExecuteToolCall`:
   - Execute after commit, so the call is durable before any result can arrive.
   - `Tool::execute` or `execute_synchronous` depending on `supports_sync`.
   - Transport error: enqueue `"Error: Tool call failed"` and emit `Info`.
6. Return `StepOutcome::Completed { usage, context_window }`.

The commit barrier is the key local-first invariant: a persisted tool call may be resumed after restart, but a dispatched call may never refer to unpersisted history.

## Event sequences

### Normal text turn

```text
UserInput
CompletionStarted
TextChunk*
ThinkingStarted? / ThinkingChunk* / ThinkingEnded?
CompletionFinished { usage? }
```

### Async tool call

```text
UserInput
CompletionStarted
TextChunk*
ToolCall
CompletionFinished
[tool executes remotely]
ToolResult            <- next step, after callback
CompletionStarted
TextChunk*
CompletionFinished
```

`ToolResult` is prepared in a later driver step. The runtime does not keep the step open waiting for it.

### Synchronous tool loop

```text
CompletionStarted            (once)
TextChunk* / ToolCall
ToolResult                   (sync result, emitted immediately)
TextChunk* / ToolCall
ToolResult
CompletionFinished           (once, last Done usage)
```

The inner model rounds do not emit additional `CompletionStarted/Finished`.

### User interrupt while streaming

```text
CompletionStarted
TextChunk* [partial]
Info?                        (optional error/retry context)
ThinkingEnded?               (if reasoning active)
CompletionFinished { usage: None or partial }
UserInput                    (interrupting text, next step)
```

The user text itself is prepared on the next step; its `<interrupt>` prefix is stripped from the display event.

### Pending tool call interrupted by user text

```text
ToolCall                     (previous turn, unanswered)
UserInput
UserChoiceDismissed?         (if the call id had a pending choice)
ToolResult ["Tool call interrupted by user"]  (synthetic)
CompletionStarted
...
```

The RAP `notify_tool_cancelled` request is best-effort; durable choice dismissal is awaited.

### Compaction

```text
Info ["✦ Auto-compaction triggered (context > 75%)"]?   (driver, auto only)
CompactionApplied                                       (parent prepare)
[child thread runs summarization; no parent stream events]
CompactionComplete                                      (parent input, not an AgentEvent)
CompactionApplied                                       (next prepare, if summary applies)
```

## Subscriptions and deferral

- A tool result with `subscription=true` records `add_active_subscription`.
- Non-associative subscription events spawn a child with `SpawnContext::InheritUpTo(safe_spawn_point)`.
- Associative events, thread reports, and parent messages inline into the subscriber.
- If the last history entry is an unanswered call to a non-passive tool, deferrable synthetic events are held in `InMemoryDeferQueue`.
- A matching non-synthetic tool result or any user text releases the block.
- A call is treated as active conservatively if the tool config cannot be resolved.
- Deferral is volatile; process death loses held events.

## Interruption and cancellation paths

| Path | Trigger | Behavior | Gap |
|---|---|---|---|
| Stream cancel | User text while streaming; driver shutdown | One-shot cancel; flush partial text; no `Done`; `CompletionFinished` may carry `None` | No “cancel without sending a message” API |
| Pending tool interrupt | Later user text or non-tool-result input | Injects “Tool call interrupted by user”, notifies server, dismisses choice | `close_thread` is excluded from awaiting-result logic but can still be interrupted by user text |
| Stop thread | `StateStore::is_thread_stopped` in router | Drops non-user input | Default is `false`; browser store never persists stopped state |
| Subscription cancel | `cancel_subscription` tool | Removes active id and notifies server | Requires a notifier; no local no-op policy |
| Dispatch failure | Tool `execute` error | Error result + `Info` | An earlier call may already be pending; no general recovery policy |

**LF-D9 recommendation:** add a host-level `StopThread` command distinct from user text. It should set a durable stopped flag, cancel the in-flight step, settle every unanswered call with a typed interrupted result, and clear pending choices. Do not overload “user typed something” as the only cancellation mechanism.

## Known lifecycle defects the implementation must not reproduce

1. **Consumed-but-unpersisted input on fatal error.** There is a `#[should_panic]` regression test describing a child thread that never receives parent messages after a provider failure during an active tool call. The local host must persist the input batch before the model round or retry it after failure.
2. **Committed-history overflow.** `recover_from_overflow` has a `TODO(deferral)`: if shrinking fresh inputs is insufficient, it errors instead of waiting for compaction.
3. **Dangling tool calls after a crash.** `filter_deferrable` can defer every later event forever. A recovery pass must settle or expire unanswered calls on startup.
4. **Multiple terminal actions panic.** A sync loop-back that emits a second `ExecuteToolCall` trips `assert!(action.is_none())`. The driver is contained by the router panic log, but the thread dies.
5. **Compaction no-op still resets token counters.** `CompactionApplied` is unconditional.
6. **`close_thread` leaves an unanswered call.** It is special-cased out of waiting but remains in history; a later user text can inject an interruption result for it.
7. **Injected error results are invisible to subscribers.** Unknown/injected tool rejections append to history directly and do not emit `ToolResult`.

## Local host requirements

The browser/Android/desktop host must add only integration code, not a second agent loop:

1. Build `AgentSystemBuilder::new_local` with durable `ConversationStore`, durable `StateStore`, a streaming `ModelProvider`, and a `ThreadConfigSource`.
2. Serialize `AgentEvent` and `ReplaySnapshot` for the UI boundary (LF-D2).
3. Persist input batches before model invocation, or make retry explicit.
4. Provide a startup recovery pass for open tool calls and interrupted choices.
5. Keep the commit barrier: never deliver a tool call to an external executor before `history.sync()`.
6. Implement one turn executor per session and enforce it with a lease.
7. Route local sandbox tools directly (LF-D3), not through a loopback server.
8. Expose stop/cancel separately from message input (LF-D9).

## Acceptance tests

- Duplicate user input produces no second completion and persists its processed id.
- Duplicate tool result produces no second history row.
- Metadata on a duplicate updates before dedup.
- User text during streaming flushes a partial assistant message and emits no `Done`.
- Pending tool call plus user text produces the synthetic interrupted result and dismisses choices.
- Sync tool loop emits one `CompletionStarted/Finished` pair and two tool calls.
- A callback result arrives only after the tool call is durable.
- Restart during a pending call produces a defined recovery outcome.
- Compaction preserves summary + tail and does not re-trigger immediately.
