> **Storage and optional sync blueprint for an external consumer.**
> Defines the canonical local schema, transactional projections, snapshots, ordering, and lease rules.
> No prototype app database is treated as a contract.

> **Scope:** the external consumer owns its database and worker placement. Browser/Android/desktop can choose different SQLite bindings, but must implement the same logical tables and semantics. Sync is optional; local operation must be complete without a relay.

## Current crate-level persistence

| System | Backing | Scope | Status |
|---|---|---|---|
| Browser conversation store | IndexedDB `infinity-agent-history`, store `threads` | Full thread records | ◐ works, but append rewrites the record |
| Browser state store | IndexedDB `infinity-agent-state`, store `thread_state` | Dedup, metadata, subscriptions, choices | ◐ works, with contract deviations |
| Native reference store | In-memory maps + daemon JSON files | Thread snapshots and metadata | ◐ useful reference, not a canonical portable store |
| Embedded sandbox | OPFS or native `CapFs` | Files and empty directories | ✅ snapshots and persistence |
| Target sync | No target crate | Multi-device replication | — to build |

There is no shared SQLite schema implementing the agent store traits on Android and desktop. That is the primary storage gap.

## Browser IndexedDB contract

### `infinity-agent-history.threads`

```ts
interface ThreadRecord {
  messages: InfinityMessage[];
  message_ids: string[];
  parent: string | null;
  root: string | null;
  spawn_order: number | null;
  spawn_tool_call: string | null;
  closed: boolean;
  subscription_event: boolean;
  compaction: boolean;
  fresh_context: boolean;
  summaries: [string, number][];
}
```

Key: thread id. `append_messages` loads the entire record, pushes messages and ids, and rewrites it. `load_history_up_to` slices the materialized array. `message_ids` has no reader.

### `infinity-agent-state.thread_state`

```ts
interface ThreadState {
  processed_ids: string[];
  metadata: unknown | null;
  subscriptions: string[];
  pending_choices: UserChoice[];
}
```

Key: thread id. `is_thread_stopped` is not implemented. `add_pending_user_choice` ignores a duplicate id instead of replacing it.

### Required corrections

| Current issue | Required behavior |
|---|---|
| Append is O(history), full serde rewrite | Append-only rows keyed by `(thread_id, order_index)` |
| Boolean getters deserialize full history | Scalar columns |
| Append creates thread records | Explicit create versus append |
| Duplicate choice ignored | Replace by choice id |
| Negative history bounds diverge from memory | One clamped/rejected contract |
| No stopped state | Persist `stopped` |
| No migrations, swallowed upgrade errors | Versioned migrations + blocking handler |
| No delete/retention | Per-thread delete and orphan cleanup |
| No usage | Persist per-round token rows |

## Canonical local schema

**LF-D1:** one SQLite database is the source of truth. `sync_events` is the append-only log; conversation/state/usage tables are transactional projections.

### Thread and message projections

```sql
CREATE TABLE schema_version (version INTEGER NOT NULL);

CREATE TABLE threads (
  thread_id             TEXT PRIMARY KEY,
  root_thread_id        TEXT NOT NULL,
  parent_thread_id      TEXT,
  spawn_order           INTEGER,
  spawn_tool_call_id    TEXT,
  closed                INTEGER NOT NULL DEFAULT 0,
  subscription_event    INTEGER NOT NULL DEFAULT 0,
  compaction_thread     INTEGER NOT NULL DEFAULT 0,
  fresh_context         INTEGER NOT NULL DEFAULT 0,
  stopped               INTEGER NOT NULL DEFAULT 0,
  title                 TEXT,
  selected_provider_id  TEXT,
  selected_model_id     TEXT,
  last_updated_ms       INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX idx_threads_root ON threads(root_thread_id);
CREATE INDEX idx_threads_parent ON threads(parent_thread_id);

CREATE TABLE messages (
  thread_id     TEXT NOT NULL,
  order_index   INTEGER NOT NULL,
  message_id    TEXT NOT NULL,
  kind          TEXT NOT NULL,
  payload       TEXT NOT NULL,
  created_at_ms INTEGER NOT NULL,
  PRIMARY KEY (thread_id, order_index),
  UNIQUE (thread_id, message_id)
);
CREATE INDEX idx_messages_thread_order ON messages(thread_id, order_index);

CREATE TABLE processed_ids (
  thread_id  TEXT NOT NULL,
  message_id TEXT NOT NULL,
  PRIMARY KEY (thread_id, message_id)
);

CREATE TABLE compaction_summaries (
  thread_id     TEXT NOT NULL,
  up_to_order   INTEGER NOT NULL,
  summary       TEXT NOT NULL,
  created_at_ms INTEGER NOT NULL,
  PRIMARY KEY (thread_id, up_to_order)
);

CREATE TABLE metadata (
  root_thread_id TEXT PRIMARY KEY,
  value          TEXT NOT NULL
);

CREATE TABLE active_subscriptions (
  thread_id    TEXT NOT NULL,
  tool_call_id TEXT NOT NULL,
  PRIMARY KEY (thread_id, tool_call_id)
);

CREATE TABLE pending_choices (
  thread_id TEXT NOT NULL,
  choice_id TEXT NOT NULL,
  value     TEXT NOT NULL,
  PRIMARY KEY (thread_id, choice_id)
);
```

`append_messages` must, in one transaction:

1. Verify the thread row.
2. Append at `max(order_index)+1`.
3. Insert processed ids for user/subscription messages.
4. Append corresponding `sync_events`.
5. Commit.

`load_history_up_to` is a range query. Boolean/metadata reads are scalar queries.

### Event log

```sql
CREATE TABLE sync_events (
  session_id       TEXT NOT NULL,
  event_id         TEXT NOT NULL,
  thread_id        TEXT,
  device_id        TEXT NOT NULL,
  seq              INTEGER NOT NULL,
  hlc_physical_ms  INTEGER NOT NULL,
  hlc_counter      INTEGER NOT NULL,
  origin_device    TEXT NOT NULL,
  kind             TEXT NOT NULL,
  payload          TEXT NOT NULL,
  payload_version  INTEGER NOT NULL DEFAULT 1,
  created_at_ms    INTEGER NOT NULL,
  fence            INTEGER,
  relay_position   INTEGER,
  rejected_reason  TEXT,
  PRIMARY KEY (session_id, event_id)
);
CREATE INDEX idx_sync_events_session_order
  ON sync_events(session_id, hlc_physical_ms, hlc_counter, origin_device, event_id);
CREATE INDEX idx_sync_events_thread ON sync_events(thread_id);
```

`relay_position` is the cross-device cursor order. HLC is the deterministic semantic order before sync. `seq` is per `(session, device)`.

### Cursors, outbox, leases

```sql
CREATE TABLE sync_cursors (
  device_id     TEXT NOT NULL,
  session_id    TEXT NOT NULL,
  last_position INTEGER NOT NULL DEFAULT 0,
  last_seq      INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (device_id, session_id)
);

CREATE TABLE sync_outbox (
  event_id    TEXT PRIMARY KEY,
  attempts    INTEGER NOT NULL DEFAULT 0,
  next_try_ms INTEGER NOT NULL DEFAULT 0,
  last_error  TEXT
);

CREATE TABLE session_leases (
  session_id    TEXT PRIMARY KEY,
  owner_device  TEXT NOT NULL,
  fence         INTEGER NOT NULL,
  expires_at_ms INTEGER NOT NULL
);
```

`session_leases` is a projection from `lease_claim` events; the log remains authoritative.

### Token ledger

Use the [token ledger](04-token-accounting.md#schema) in the same database and same transaction as the turn commit.

### Schema rules

- WAL + `synchronous=FULL` on native. Browser can use `NORMAL` only with an explicit crash-window statement.
- Every change has a `schema_version` migration and backup/rollback.
- `messages.payload` is `InfinityMessage` JSON; do not duplicate all fields.
- `sync_events.payload` is versioned by kind.
- Do not store mutable cumulative token totals; query usage rows.
- One writer per database file.

## Event kinds for full agent state

The event envelope must carry enough information for another device to reconstruct a thread without replaying model calls.

| Kind | Payload | Status |
|---|---|---|
| `user_message` | `{text, at, reply_to?, edited_from?}` | Defined by app-layer model; adopt into target |
| `assistant_message` | `{text, usage?, model?}` | Required |
| `assistant_chunk` | `{text, index}` | Optional streaming replication |
| `tool_call` | `{tool_call_id, name, args, display_as?}` | Required |
| `tool_result` | `{tool_call_id, text, content?, display_segments?}` | Required |
| `state_change` | versioned op: metadata/stop/title/model/choice/subscription | Required |
| `snapshot` | `{state, covered_through_position}` | Required for fast resume |
| `lease_claim` | `{owner, action, expires_at_ms, fence}` | Required for single writer |
| `message_queued`/`message_sent`/`message_dequeued` | queue payload/target | UI-specific, optional in agent log |
| `conversation_truncated`/`conversation_restored` | truncation ids/targets | UI-specific, optional |

Do not use an unversioned free-form `state_change` payload for multiple semantics.

## Three kinds of snapshot

| Snapshot | Source | Purpose | Persistence |
|---|---|---|---|
| `ReplaySnapshot` | `system/events.rs` | Attach a live subscriber with partial text/thinking and pending choices | Memory only |
| Compaction summary | `ConversationStore::save_compaction_summary` | Replace old history with summary + tail | Durable agent store |
| Sync snapshot | Consumer event log | Let a device skip a long log | Durable event payload |

They are not interchangeable.

### Sync snapshot rules

- Covers a concrete relay position/sequence and lists the events it subsumes.
- Apply only if the cursor is at or before the covered range.
- Original events remain; snapshot is an optimization.
- Include thread metadata, messages, summaries, pending choices, subscriptions, and usage needed to resume.
- Never serialize a live `MemoryFs` into a conversation snapshot.

## Ordering and conflicts

Current crate surface provides immutable messages, per-thread history, dedup, and compaction. It does not provide a merge protocol.

Recommended rules:

1. Deterministic sort: `(hlc_physical_ms, hlc_counter, origin_device, event_id)`.
2. Relay `position` for cursors only.
3. No wall-clock transcript ordering.
4. Lease before agent/model/tool writes.
5. Reject stale fence locally and at the relay.
6. Immutable events; corrections are new events.
7. Metadata conflicts: last HLC wins, with audit retained.
8. Two assistant results for one turn are a conflict, not a silent merge.
9. The edit/truncate/queue folds are deterministic UI policies, not a general CRDT.

## Sync algorithm

```mermaid
sequenceDiagram
  participant Agent
  participant DB
  participant Sync
  participant Relay

  Agent->>DB: transaction: messages + sync_events + usage
  DB-->>Sync: outbox event ids
  Sync->>Relay: POST push {events}
  Relay-->>Sync: accepted/stale + last_seq
  Sync->>DB: mark accepted or stale
  Sync->>Relay: GET pull?session&after=position&limit=n
  Relay-->>Sync: stored events
  Sync->>DB: transaction: apply + advance cursor
```

Requirements:

- One push per session/device at a time; exponential backoff with jitter.
- Cursor advances only after the batch transaction commits.
- Duplicate events are no-ops by `(session_id,event_id)`.
- Stale fence is surfaced, not retried forever.
- Pull is paginated.
- Relay requires authentication and CORS for the auth header.
- No relay participation in local turns.

### Optional relay contract

A relay is a durable append-only log plus a fence floor. It must not be required for local use. Recommended endpoints:

| Endpoint | Contract |
|---|---|
| `POST /v1/sync/push` | Authenticated batch; dedupe by `(session,event)`; reject fence below floor |
| `GET /v1/sync/pull?session&after&limit` | Ordered stored events with relay positions |
| `GET /v1/sync/sessions` | Authorized session list |
| `GET /health` | Liveness |

Do not expose an unauthenticated open relay.

## Migration plan

1. Export current browser thread/state records and native daemon JSON.
2. Insert canonical thread/message/state/summary rows.
3. Rebuild local events with HLC defaults.
4. Preserve known relay positions; unknown positions stay null.
5. Compare counts, dedup ids, thread tree, summary cutoffs, subscriptions, choices.
6. Keep the old database read-only for one release, then delete.
7. Never migrate by replaying model calls.

## Acceptance tests

- Browser and native consumers produce the same `SessionView` for the same events.
- Crash between message append and sync-event append is impossible.
- Applying a pull batch twice changes nothing.
- A stale-fence push is surfaced.
- Edit/truncate/queue folds match on all platforms.
- Snapshot apply is idempotent and range-checked.
- IndexedDB upgrade failure is visible and blocks operation.
- Per-thread delete removes projections, usage, and outbox entries; shared events remain per retention.
