# infinity-conformance

Cross-platform conformance scenarios for the agent host. The same scenario
functions run on native Rust (Android and desktop) and on `wasm32` with
platform store adapters.

## Scope

This is a contract suite, not a complete consumer host. It currently verifies:

- streamed assistant text and completion usage through `AgentSystemBuilder::new_local`;
- a synchronous tool call, its result, the second model round, and persisted history;
- user-text interruption of an active completion;
- replay snapshots after completion.

Native runs use `InMemoryConversationStore` / `InMemoryStateStore`. Browser runs
use `IndexedDbConversationStore` / `IndexedDbStateStore`. A native durable-store
run is not included until a portable native store exists.

## Commands

```bash
# Desktop
crates/infinity-conformance/scripts/run-desktop.bash

# Android (physical device)
ANDROID_HOME=/path/to/android-sdk \
  crates/infinity-conformance/scripts/run-android.bash <adb-serial>

# Browser/WASM (headless Firefox through wasm-bindgen-test)
cargo test -p infinity-conformance --target wasm32-unknown-unknown
```

The browser test requires `wasm-bindgen-test-runner` to match the
`wasm-bindgen` version in `Cargo.lock` (`0.2.126` at the time of writing).

## Report

The native binary prints:

```text
CONFORMANCE_REPORT_BEGIN
{"platform":"...","checks":[...]}
CONFORMANCE_REPORT_END
```

It exits non-zero if any scenario fails.
