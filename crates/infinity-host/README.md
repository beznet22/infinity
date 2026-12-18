# `infinity-host`

Host assembly point for the Infinity hybrid fork: one `HostCtx` bundle carrying
the capabilities a host environment provides to `infinity-agent-core`
(conversation store, state store, HTTP client, toolset cache, sandbox executor)
plus an optional MCP transport factory.

The same type is used on native (desktop, Android) and in the browser
(`wasm32-unknown-unknown`): every capability is **injected**, never created
internally, so the same core runs on any target and consumers assemble their
platform pieces once instead of threading generics through their own code.

| | |
|---|---|
| Crate | `infinity-host` (`crates/infinity-host`) |
| Targets | native + `wasm32-unknown-unknown` |
| Published | no (`publish = false`) |
| Licence | Apache-2.0 |

---

## Contents

- [What it is (and is not)](#what-it-is-and-is-not)
- [The bundle: `HostCtx<C, S, H, T, E>`](#the-bundle-hostctxc-s-h-t-e)
  - [The five capabilities](#the-five-capabilities)
  - [Capability traits and implementations](#capability-traits-and-implementations)
- [Feature flags](#feature-flags)
- [Usage](#usage)
  - [Native (desktop / Android)](#native-desktop--android)
  - [Browser (`wasm32-unknown-unknown`)](#browser-wasm32-unknown-unknown)
  - [Attaching an MCP transport](#attaching-an-mcp-transport)
  - [Handing the capabilities to the core](#handing-the-capabilities-to-the-core)
  - [Reading capabilities back](#reading-capabilities-back)
- [API reference](#api-reference)
- [Notes and pitfalls](#notes-and-pitfalls)
- [Testing](#testing)
- [Related docs](#related-docs)

---

## What it is (and is not)

`HostCtx` is a **plain dependency-injection bundle** — a struct with a
constructor, accessors and `into_parts`. It deliberately does **not**:

- create the stores or clients (the host chooses in-memory, durable, browser
  IndexedDB, SQLite, etc.);
- start an agent system, a thread, or a turn loop (that is
  `infinity_agent_core::system::AgentSystemBuilder` / `RunningSystem`);
- own lifecycle, logging, panic hooks, or a runtime — the host does.

It exists because its capabilities live in crates that do not depend on each
other (`infinity-agent-core`, `rap-client`, `sandbox-core`,
`infinity-mcp-bridge`). Bundling them here keeps the upstream crates free of new
coupling while giving hosts a single contract (fork decision **D20**).

## The bundle: `HostCtx<C, S, H, T, E>`

```rust
pub struct HostCtx<C, S, H, T, E> {
    conversation_store: C,
    state_store: S,
    http: H,
    toolset_cache: T,
    sandbox: E,
    mcp_transport: Option<McpTransportFactory>,
}
```

Type parameters (all required unless noted):

| Param | Bound | Role |
|---|---|---|
| `C` | `infinity_agent_core::traits::ConversationStore` | Durable conversation history: threads, messages + dedup ids, ancestry, spawn/compaction state. |
| `S` | `infinity_agent_core::traits::StateStore` | Per-thread execution state: processed ids, metadata, active subscriptions, pending user choices. |
| `H` | `rap_client::http::HttpClient` | HTTP used for RAP tool calls / toolset discovery from the agent core. |
| `T` | `rap_client::http::ToolsetCache` | Cache of discovered toolset manifests. |
| `E` | `sandbox_core::executor::SandboxExecutor` | Where model-requested commands / file IO run. |
| — | `Option<McpTransportFactory>` (not a type param) | Lazily-created MCP transport, attached with `with_mcp_transport`; `None` by default. |

### The five capabilities

| Capability | Trait | Native examples | Browser examples |
|---|---|---|---|
| Conversation store | `infinity_agent_core::traits::ConversationStore` | `InMemoryConversationStore` (prototype), a durable SQLite/actor implementation (consumer) | `infinity_wasm::IndexedDbConversationStore` |
| State store | `infinity_agent_core::traits::StateStore` | `InMemoryStateStore`, durable consumer store | `infinity_wasm::IndexedDbStateStore` |
| HTTP client | `rap_client::http::HttpClient` | `SimpleHttpClient` (or `with_client` with a host-owned reqwest client) | host impl over reqwest on the JS stack |
| Toolset cache | `rap_client::http::ToolsetCache` | `InMemoryToolsetCache` | `InMemoryToolsetCache` |
| Sandbox executor | `sandbox_core::executor::SandboxExecutor` | `ProcessSandboxExecutor` (spawns OS processes) | a host-supplied in-process executor (e.g. an adapter over `edapex-sandbox`); there is no browser process sandbox in this workspace |

### Capability traits and implementations

**`ConversationStore` / `StateStore`** (from `infinity-agent-core`) are the
durable-model-memory contract. Both are `Send + Sync + Clone` on **every**
target, which is why the browser stores are actor handles (an `mpsc::Sender`
with the IndexedDB connection in a `LocalSet` task) rather than raw
`!Send` handles (fork decisions **D27/D38**). Reuse these traits; do not invent
a parallel store abstraction.

**`HttpClient`** is `Send + Sync + Clone` on native and `Clone` (no send bounds)
on `wasm32-unknown-unknown`; its async trait has the matching `#[async_trait]` /
`#[async_trait(?Send)]` split. `SimpleHttpClient::new()` uses reqwest defaults;
hosts that need a specific TLS stack call `SimpleHttpClient::with_client(...)`
(Android in particular — reqwest's default TLS stack stalls on Android unless a
portable client is supplied, **D21/D34**).

**`ToolsetCache`** is a small async key/value cache (`get_cached`, `put_cache`);
`InMemoryToolsetCache::new()` is the provided implementation.

**`SandboxExecutor`** (`sandbox_core::executor`) is the portable exec seam:

```rust
pub trait SandboxExecutor {            // native: Send + Sync; wasm: #[async_trait(?Send)]
    async fn run(&self, request: ExecRequest) -> Result<ExecOutput, SandboxError>;
    async fn read_file(&self, path: &str) -> Result<Vec<u8>, SandboxError>;
    async fn write_file(&self, path: &str, contents: &[u8]) -> Result<(), SandboxError>;
}
```

- Native: `ProcessSandboxExecutor::new(root)` (behind `sandbox-core`'s `native`
  feature) runs `argv` inside `root`.
- Browser: **the host supplies the executor.** `infinity-wasm` deliberately no
  longer ships a sandbox; an in-process browser sandbox must be supplied by the
  consumer (for EdApex that is `edapex-sandbox`, wrapped in a small adapter).

## Feature flags

| Feature | Default | Effect |
|---|---|---|
| `native` | yes | Forwards `sandbox-core/native` (HTTP server, git/jj plumbing, `ProcessSandboxExecutor`, `tokio::process`) and `infinity-mcp-bridge/native` (stdio MCP transport). |

A browser (`wasm32-unknown-unknown`) consumer **must** disable it:

```toml
infinity-host = { path = "../infinity-host", version = "^0.2.0", default-features = false }
```

The same switch must be applied to the other crates that carry a `native`
feature (`sandbox-core`, `infinity-mcp-bridge`); see
[`docs/docs/WASM/README.md`](../../docs/docs/WASM/README.md). Disabling `native`
also on native targets is safe — it just drops the server/git/jj (and stdio-MCP)
surface.

## Usage

### Dependencies

Inside the fork workspace:

```toml
[dependencies]
infinity-host = { path = "../infinity-host", version = "^0.2.0" }
infinity-agent-core = { path = "../infinity-agent-core" }
rap-client = { path = "../rap-client" }
sandbox-core = { path = "../sandbox-core" }
```

From another repository, pin the fork revision and turn `native` off for a wasm
consumer:

```toml
infinity-host = { git = "https://github.com/beznet22/infinity.git", rev = "<rev>", version = "0.2.0", default-features = false }
```

### Native (desktop / Android)

```rust
use infinity_agent_core::stores::{InMemoryConversationStore, InMemoryStateStore};
use infinity_host::HostCtx;
use rap_client::http::{InMemoryToolsetCache, SimpleHttpClient};
use sandbox_core::executor::ProcessSandboxExecutor;

type AppHost = HostCtx<
    InMemoryConversationStore,
    InMemoryStateStore,
    SimpleHttpClient,
    InMemoryToolsetCache,
    ProcessSandboxExecutor,
>;

fn build_host() -> AppHost {
    HostCtx::new(
        InMemoryConversationStore::new(),
        InMemoryStateStore::new(),
        SimpleHttpClient::new(), // Android: SimpleHttpClient::with_client(portable_http_client()?)
        InMemoryToolsetCache::new(),
        ProcessSandboxExecutor::new(std::env::temp_dir().join("app-sandbox-root")),
    )
}
```

### Browser (`wasm32-unknown-unknown`)

```rust
use std::sync::Arc;
use async_trait::async_trait;
use infinity_host::HostCtx;
use infinity_wasm::{IndexedDbConversationStore, IndexedDbStateStore};
use rap_client::http::{HttpClient, InMemoryToolsetCache};
use sandbox_core::error::SandboxError;
use sandbox_core::executor::{ExecOutput, ExecRequest, SandboxExecutor};

#[derive(Clone)]
struct BrowserHttp(reqwest::Client);

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl HttpClient for BrowserHttp {
    type Error = reqwest::Error;
    async fn post(&self, url: &str, body: &str) -> Result<u16, Self::Error> {
        Ok(self.0.post(url).body(body.to_owned()).send().await?.status().as_u16())
    }
    async fn get(&self, url: &str) -> Result<(u16, Vec<u8>), Self::Error> {
        let response = self.0.get(url).send().await?;
        let status = response.status().as_u16();
        Ok((status, response.bytes().await?.to_vec()))
    }
}

/// Delegates to the consumer's in-process sandbox (e.g. an `edapex-sandbox` adapter).
struct BrowserSandboxAdapter { /* ... */ }

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl SandboxExecutor for BrowserSandboxAdapter {
    async fn run(&self, _request: ExecRequest) -> Result<ExecOutput, SandboxError> {
        Err(SandboxError::Other("wire your sandbox here".into()))
    }
    async fn read_file(&self, _path: &str) -> Result<Vec<u8>, SandboxError> {
        Err(SandboxError::Other("wire your sandbox here".into()))
    }
    async fn write_file(&self, _path: &str, _contents: &[u8]) -> Result<(), SandboxError> {
        Err(SandboxError::Other("wire your sandbox here".into()))
    }
}

// Inside a LocalSet / `spawn_local` context: `open()` starts actor tasks.
let host = HostCtx::new(
    IndexedDbConversationStore::open().await?,
    IndexedDbStateStore::open().await?,
    BrowserHttp(reqwest::Client::new()),
    InMemoryToolsetCache::new(),
    BrowserSandboxAdapter { /* ... */ },
);
```

Notes:

- The store traits require `Send + Sync`, so the browser stores are actor handles
  you open once and clone freely; **do not** open them outside the page's
  `LocalSet` (the actors use `wasm_bindgen_futures::spawn_local`).
- `wasm32` builds disable the `native` feature, so `ProcessSandboxExecutor` is
  not available; the sandbox is whatever the consumer injects.
- A browser cannot make an HTTP request to an endpoint that lacks CORS headers;
  use a relay for those (see `docs/docs/WASM/HANDOFF.md`).

### Attaching an MCP transport

MCP is optional (`None` by default). The factory is a lazy closure that creates a
boxed `infinity_mcp_bridge::McpTransport` the first time it is needed:

```rust
use std::sync::Arc;
use infinity_mcp_bridge::McpTransportFactory;

let factory: McpTransportFactory = Arc::new(|| {
    Box::pin(async move {
        // Return your `Box<dyn McpTransport>` (stdio on native via
        // `McpClient::stdio`, Streamable HTTP via `McpClient::http`, or a
        // custom transport — do not open a connection eagerly).
        todo!("construct and return Box<dyn McpTransport>")
    })
});

let host = host.with_mcp_transport(factory);
```

On native the closure/future must be `Send` (the alias carries the bounds); on
`wasm32` the bounds are dropped, matching the browser runtime.

### Handing the capabilities to the core

Accessors borrow each capability, and `into_parts()` consumes the bundle for
hosts that wire the core's builder directly:

```rust
// Borrowed access:
let http = host.http();
let sandbox = host.sandbox();

// Or split into owned parts:
let (conversation_store, state_store, http, toolset_cache, sandbox, mcp) = host.into_parts();
```

Example of wiring the split stores into the core (the `HttpClient` generic goes
on the builder when you register RAP toolsets):

```rust
use infinity_agent_core::system::{AgentSystemBuilder, StaticModel};

let (conversation_store, state_store, _http, _cache, _sandbox, _mcp) = host.into_parts();
let system = AgentSystemBuilder::new_local(conversation_store, state_store, model).start();
```

### Reading capabilities back

```rust
host.conversation_store(); // &C
host.state_store();        // &S
host.http();               // &H
host.toolset_cache();      // &T
host.sandbox();            // &E
host.mcp_transport();      // Option<&McpTransportFactory>
```

## API reference

| Item | Signature |
|---|---|
| `HostCtx::new` | `new(conversation_store: C, state_store: S, http: H, toolset_cache: T, sandbox: E) -> Self` |
| `HostCtx::with_mcp_transport` | `with_mcp_transport(self, factory: McpTransportFactory) -> Self` |
| `HostCtx::conversation_store` | `(&self) -> &C` |
| `HostCtx::state_store` | `(&self) -> &S` |
| `HostCtx::http` | `(&self) -> &H` |
| `HostCtx::toolset_cache` | `(&self) -> &T` |
| `HostCtx::sandbox` | `(&self) -> &E` |
| `HostCtx::mcp_transport` | `(&self) -> Option<&McpTransportFactory>` |
| `HostCtx::into_parts` | `(self) -> (C, S, H, T, E, Option<McpTransportFactory>)` |

## Notes and pitfalls

- **One host per process, shared by reference.** `HostCtx` itself is not
  `Clone`; the capabilities are handles and can be cloned out (stores, caches,
  HTTP clients) where a task needs its own copy.
- **`in-memory` stores are prototypes.** They do not survive a restart. Use a
  durable `ConversationStore`/`StateStore` implementation for production; see
  `docs/docs/WASM/HANDOFF.md` §3 for the two-layer persistence contract and the
  stopped-thread policy (`is_thread_stopped`).
- **No built-in MCP servers.** `with_mcp_transport` only attaches the factory;
  the host decides what servers exist and how they connect.
- **Target-specific `Send` bounds.** Any custom `HttpClient` or
  `SandboxExecutor` implementation must be annotated with
  `#[cfg_attr(not(target_arch = "wasm32"), async_trait)]` +
  `#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]` to satisfy the
  target-split traits.
- **Feature unification.** Any crate in the same build that enables
  `sandbox-core/native` or `infinity-mcp-bridge/native` re-enables the native
  surface for everyone; browser consumers must keep `default-features = false`
  consistently across the graph.
- **No sandbox in this crate or `infinity-wasm`.** The in-process browser
  sandbox (`sandbox-embedded`) was removed from the fork; EdApex vendors it as
  `edapex-sandbox`. Implement `SandboxExecutor` by delegating to your sandbox.

## Testing

```bash
cargo test -p infinity-host
# browser target (library compiles; no tests run off wasm):
cargo check -p infinity-host --target wasm32-unknown-unknown --no-default-features
```

The crate has two unit tests: every capability is reachable through the bundle
(`MockHttp`, `MockSandbox`), and the optional MCP factory is `None` by default
and round-trips through `into_parts()`.

## Related docs

- [`docs/docs/WASM/README.md`](../../docs/docs/WASM/README.md) — target-dependent
  compilation rules (`default-features = false`, getrandom/uuid, `Send` bounds).
- [`docs/docs/WASM/HANDOFF.md`](../../docs/docs/WASM/HANDOFF.md) — consumer
  integration guide (persistence layers, stable `ThreadId`, host questions).
- [`docs/docs/WASM/decisions.md`](../../docs/docs/WASM/decisions.md) — fork
  decisions D15/D20/D21/D27/D34/D38/D39.
- [`crates/infinity-wasm/README.md`](../infinity-wasm/README.md) — the browser
  stores and timer that fill the `C`/`S`/`T` slots on `wasm32`.
