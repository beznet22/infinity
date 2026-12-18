> **Complete tool inventory and local execution contracts.**
> Covers core tools, RAP/sandbox tools, MCP adapters, and the embedded command surface.
> Each entry separates the model contract, platform execution path, and filesystem capability.

> **Scope:** the target consumer is an external app. The tool contracts are crate-level; local transport and capability-gating decisions belong to the consumer host. No prototype application is treated as a tool registry.

## Tool layers

The harness has three distinct tool paths. They must not be conflated in the local host.

| Layer | What the model sees | Transport | Source |
|---|---|---|---|
| Core tools | A Rust `Tool<M>` registered on `ThreadConfig` | In-process | [`tools/mod.rs`](../../../crates/infinity-agent-core/src/tools/mod.rs) |
| RAP tools | One tool per `ToolDef` in a remote manifest | HTTP POST + asynchronous callback | [`tools/rap_tool.rs`](../../../crates/infinity-agent-core/src/tools/rap_tool.rs), [`rap-protocol`](../../../crates/rap-protocol/src/lib.rs) |
| MCP adapters | Exactly two tools per MCP server: `{server}_list_tools`, `{server}_invoke_tool` | JSON-RPC over stdio or Streamable HTTP | [`infinity-mcp-bridge`](../../../crates/infinity-mcp-bridge/src/lib.rs) |

`Tool` contract ([`tools/mod.rs`](../../../crates/infinity-agent-core/src/tools/mod.rs)):

```rust
pub trait Tool<M: InputSender> {
    fn name(&self) -> &str;
    fn description(&self) -> &str;
    fn parameters(&self) -> serde_json::Value;
    async fn execute(&self, args: serde_json::Value,
                     id: ToolCallId, call_id: Option<ProviderCallId>,
                     context: &ToolContext<M>) -> Result<(), ToolError>;
    fn supports_sync(&self) -> bool { false }
    fn is_passive(&self) -> bool { false }
    fn display_script(&self) -> Option<&str> { None }
    async fn execute_synchronous(&self, /* ... */) -> Option<ToolResult> { None }
}
```

Native and WASM traits differ only in `Send + Sync`/`Send` bounds; the method set is identical. `ToolContext` carries `message_sender`, current `group_id`, `callback_url`, optional `user_id`, `thread_stack`, and the sync-only `safe_spawn_point`.

## Core tools

These are registered in [`system/thread.rs`](../../../crates/infinity-agent-core/src/system/thread.rs) when `builtin_tools` is enabled. The default is enabled.

| Tool | Exact contract | Behavior and return | Local platform path |
|---|---|---|---|
| `spawn_thread` | `{instructions: string, child_of: string[], fresh_context: boolean}` | Sync tool. Verifies `child_of` exactly equals `context.thread_stack`; calls `ConversationStore::spawn_thread`; copies the spawn call into the child; enqueues instructions. Returns a tool result naming the child id. | Core on all platforms. Needs durable `ConversationStore` and an input sender. |
| `report_to_parent` | `{report: string}` | Enqueues a `ThreadReport` synthetic to the parent and acknowledges to self. Errors on a root thread. | Core on all platforms. Needs parent lookup and queue injection. |
| `close_thread` | `{thread_id: string, report_to_parent: string?}` | Rejects roots and mismatched ids; closes the thread; sends a report or saves a compaction summary; notifies the RAP server best-effort. No tool result is expected. | Core on all platforms. Needs close/summary store and notifier capability. |
| `send_message_to_child` | `{thread_id: string, message: string}` | Verifies the target’s parent is the caller; enqueues a `ParentMessage` synthetic. | Core on all platforms. |
| `cancel_subscription` | `{tool_call_id: string}` | Sync tool. Requires the id in `StateStore::get_active_subscriptions`; notifies `/cancel_tool_call`; removes it. Returns a text tool result. | Core plus a notifier. Without a remote server the notification can be a local no-op **only if it is explicit**, not silently successful. |
| `sleep_until_event_or_input` | `{type:"object", properties:{}, required:[]}` | Passive tool; logs and stops the turn. No result. | Core. It is the portable wait mechanism because it never calls `tokio::time`. |
| `sleep` | `{seconds: number, reason?: string}` | Passive. `tokio::spawn` + `tokio::time::sleep`, then enqueues a result. | Native only when registered via `tokio_sleep_tools`. Not safe in a browser worker as written. |
| `sleep_until` | `{date:"YYYY-MM-DD", time:"HH:MM[:SS]", timezone?: IANA}` | Passive. Parses with `chrono`/`chrono-tz`, spawns a sleep, then enqueues a result. | Same constraint as `sleep`; needs a platform timer abstraction on browser/mobile background. |

Daemon-only:

| Tool | Contract | Behavior | Local status |
|---|---|---|---|
| `set_title` | `{title: string}` | Calls `PersistentConversationStore::set_thread_title`; display script formats the title. | To port as a local conversation-store operation; not in core. |

Lambda-only durable timers (`apps`-external, worth not dropping): `sleep` and `sleep_until` backed by EventBridge/SQS. A local mobile/desktop host needs an equivalent durable scheduler rather than a process-local `tokio::spawn` if sleep must survive restart.

## RAP and sandbox tools

The canonical sandbox toolset is served by [`sandbox-core/src/server.rs`](../../../crates/sandbox-core/src/server.rs), toolset name `sandbox-tools`. Invocation returns `200` immediately; the result arrives as `RapCallback::ToolResult` at `callback_url`.

| Tool | Exact contract | Side effect / output | Embedded local mapping |
|---|---|---|---|
| `clone_repo` | `{repo: string, base_thread_id?: string}` | Creates `RepoState` and a repo worktree/bookmark. | **Not supported** by `EmbeddedBackend`: `detect_mode` is `None`, `push_sandbox` errors. Do not expose unless a repo-capable backend is selected. |
| `open_sandbox_direct` | `{repo: string}` | Opens the original directory in `SandboxMode::Direct`; writes gated by `write_orig_granted`/`write_path_grants`. | Map to an explicit local root plus a permission policy. Browser has no host directory; expose a chosen OPFS workspace only. |
| `execute_command` | `{command: string, additional_permissions?: string[]}` | Streams command output; cancellable by `/cancel_tool_call`; display script is `"$ " + command`. | Direct adapter over `EmbeddedExecutor`/`Shell`. It is a **shell line**, not argv. Refuse if `supports_spawn()` is false only for process semantics; the embedded shell is a different contract. |
| `read_file` | `{path: string, start_line?: number, end_line?: number}` | Numbered text or image content; can return `DisplaySegment::Image`. | `SandboxFs::read` + `read_segments`; bound total bytes and lines. |
| `edit_file` | `{path: string, old_str: string, new_str: string}` | Exact-once replacement; absent from embedded parity today. | Implement as a local tool using read/validate/write. The embedded backend has no `edit_file` matcher; do not claim semantic equivalence to `sandbox-local` without tests. |
| `create_file` | `{path: string, content: string}` | `O_CREAT|O_EXCL` equivalent. | `SandboxFs::create_new`; IndexedDB/OPFS path is single-writer. |
| `grep` | `{query: string, includePattern?: string, excludePattern?: string, caseSensitive?: boolean}` | Up to 50 matches with context; desktop uses ripgrep, embedded uses in-crate grep. | Direct adapter over `EmbeddedBackend::grep`; no `rg` requirement. |
| `describe_overall_changes` | `{message: string}` | Records a description on the sandbox. | Metadata/state field, not a file write. |
| `squash_sandbox` | `{from_thread_id: string}` | Repo/bookmark squash. | Unsupported by embedded backend; keep behind capability flag. |

Other in-tree RAP servers:

| Server | Tools | Contract | Local relevance |
|---|---|---|---|
| `steering-tools` | `list_steering {root}`, `load_steering {root, path}` | Read/load steering files. | Optional local toolset; can run as a native sidecar or direct adapter. |
| `github-events` | `subscribe_github_events {owner, repo, event_type?, sha?, pr_number?, issue_number?}` | Delivers subscription events; requires network and a callback receiver. | Optional online-only tool. Never required for local operation. |

## MCP tools

MCP is client-only ([`infinity-mcp-bridge/src/lib.rs`](../../../crates/infinity-mcp-bridge/src/lib.rs)).

| Tool | Contract | Behavior | Platform |
|---|---|---|---|
| `{server}_list_tools` | `{}` | JSON-RPC `tools/list`; returns formatted names, descriptions, schemas; display segment `Loaded N tools`. | Native stdio; HTTP on all targets that can POST. |
| `{server}_invoke_tool` | `{tool_name: string, arguments: object}` | JSON-RPC `tools/call`; returns text, `[Image: mime]`, `[Resource: uri]`; prefixes failure when MCP `isError`. | Same as above. |

MCP transport facts:

- `StdioMcpTransport` is native-only and spawns the server.
- `HttpMcpTransport` accepts JSON or SSE response bodies, echoes `mcp-session-id`, and sends `notifications/initialized`.
- Discovery is not flattened into one model tool per MCP tool.
- The browser has no MCP consumer today, and `McpTool::execute` using `spawn_local` needs a `LocalSet`.
- `McpClient::http` hardcodes a default `reqwest::Client`; Android should use `McpClient::new` with a host-built transport factory so the portable TLS client is used.

## Embedded command surface

`Shell::supported()` in a full build returns 30 programs. The browser build through `infinity-wasm` currently enables neither `jq` nor `vcs`, so it returns 27.

| Programs | Notes |
|---|---|
| `awk basename cat cd cp cut diff dirname echo find grep head ls mkdir mktemp mv printf pwd rm sed sort tail tee touch tr uniq wc` | Base 27, no process spawning. |
| `jq` | Feature `jq`; jaq 3 stack. |
| `git` | Feature `vcs`; real loose objects, refs, and index v2. Limited to `init/status/add/commit/log/diff`. |
| `jj` | Feature `vcs`; a state file, not interoperable jujutsu. Limited to `init/st/diff/describe/log/new/bookmark/undo`. |

Important semantic limits from [`dispatch/mod.rs`](../../../crates/sandbox-embedded/src/dispatch/mod.rs) and `commands/*`:

- No globbing, variable expansion, subshells, background jobs, heredocs, `||`, or `2>`.
- `;`, `&&`, `|`, `>`, `>>` are supported; only the last segment’s output is returned.
- Per-stage output cap is 4 MiB; text input cap is 8 MiB for commands that enforce it.
- The workspace does **not** provide search-pattern globs in `find`; `grep --include` is a substring filter.
- `git diff` reports untracked files only; `git log` prints the head commit only.
- Unknown commands return status 1 and a message that currently tells the user to run `help`; `help` itself is not implemented. A local host should not advertise `help` until it exists.

## Filesystem requirements by tool class

| Capability | Needed by | Contract |
|---|---|---|
| `read(path)` | read/edit/diff/grep/read_file | Bounded, UTF-8 or binary/image detection. |
| `write(path, bytes)` | edit/write/execute redirects | Creates parents; atomic/durable boundary on native. |
| `create_new(path)` | create_file, `mktemp` | Must refuse an existing path. |
| `list(dir)` | ls/find/grep/git | Sorted entries, name/is_dir/size. |
| `remove`, `remove_dir_all`, `rename`, `copy` | shell and VCS | Must remain inside the workspace. |
| `snapshot_guard()` | capture/persist | Holds a read lease so a file cannot change mid-snapshot. |
| `commit(path)` | durable native writes | Sync file and parent directory; `MemoryFs::commit` is not durable. |
| OPFS workspace lock | browser persistence | `infinity-sandbox:{workspace}` Web Lock around read/write/clear. |
| Quota awareness | browser persistence | `storage_health`, `request_persistence`, typed `StorageQuota`. |

## Local transport decision

**LF-D3:** use direct `Tool` adapters for on-device tools; keep RAP for remote servers and plugins.

Why the current RAP path cannot be the only local path:

1. `sandbox-core`’s HTTP server is behind its `native` feature.
2. `rap_client::callback_server` is `#[cfg(not(target_arch = "wasm32"))]`.
3. The browser has no callback ingress, so an asynchronous RAP result cannot enter the page.
4. Starting a loopback server inside a mobile app or browser adds a network permission and lifecycle for no benefit.

Recommended adapter rules:

- One `LocalSandboxTool` family per operation, using the same names and JSON schemas as the RAP tools.
- Results go through `InputMessageContent::User(UserContent::ToolResult(...))` with the original `ToolCallId`.
- Use `send_tool_error` for transport-level failures so the model can recover.
- Preserve `display_as` and image content.
- Expose only capabilities the backend reports (`supports_spawn`, `publishes_on_push`, `requires_ripgrep`, repo mode).
- Direct tools may be async; they must not block the local driver’s `LocalSet`.

Result channel by platform:

| Platform | Direct tool execution | Result delivery |
|---|---|---|
| Browser | Agent worker calls sandbox worker via message RPC | Agent worker enqueues a tool result into `ChannelSender`; UI gets serialized events. |
| Android | Rust host calls `EmbeddedExecutor`/`CapFs` directly | Same in-process channel; Tauri event to webview. |
| Desktop | Native host calls `CapFs` directly; optional `sandbox-local` RAP for process tools | Same in-process channel or RAP callback. |

## Error and display contract

- A tool’s `Err` means dispatch failed; `execute_action_with_error_result` enqueues `"Error: Tool call failed"` and emits `AgentEvent::Info`.
- A non-2xx RAP response is converted to a text error result and returned as `Ok(())`; the model sees it.
- `send_tool_error` uses the tool-call id as dedup id.
- `SyncToolResult` currently discards `display_segments` and emits one text segment. A local implementation should fix that if rich output is required.
- `ToolCall.args` may contain provider-specific JSON; validate schema before the filesystem is touched.

## Tool registration acceptance criteria

- Tool names are unique and stable across platforms.
- The model-visible schema is identical for local and remote variants of the same tool.
- Capability checks happen before registration, not at call time.
- Sandbox tools never escape the workspace root.
- Every tool result has a dedup id and survives replay.
- A tool that is not implemented returns a typed “not supported on this backend” result, not a silent success.
