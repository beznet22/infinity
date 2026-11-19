# Cross-platform `sandbox-embedded` API scenarios

This example executes realistic workflows through the crate's public API. It is intentionally
implemented entirely under `examples/` and `scripts/`; it changes no production source or Cargo
manifest and adds no project dependency.

## Scenario coverage

The native full-feature run covers public identity/capability data, `SandboxPath` and all
`SandboxFs` operations, both native constructors, the complete base command surface and optional
`jq`, shell parsing/redirection/pipelines, `EmbeddedExecutor`, `EmbeddedBackend`,
`EmbeddedMetadataStore`, snapshots, native OPFS refusal, all display-segment producers, JavaScript
and its runtime limits, and the public git/jj object and command APIs. Expected unsupported behavior
is asserted as an error; it is not counted as an unexpected failure.

Every scenario emits a JSON result between `SANDBOX_API_REPORT_BEGIN` and
`SANDBOX_API_REPORT_END`. Independent scenarios continue after an ordinary assertion failure, and
the process exits nonzero when any scenario fails. A nonzero result therefore meaningfully reports
a library defect rather than hiding it or skipping subsequent API groups.

## Desktop

```bash
crates/sandbox-embedded/examples/api_scenarios/scripts/run-desktop.bash
```

The runner creates an isolated temporary directory, runs the `prepare` phase, then launches a new
process in the `verify` phase against the same `CapFs` directory to prove restart persistence.
Raw logs are saved under `.kimchi/docs/sandbox-embedded-runs/`.

For a direct disposable full run:

```bash
cargo run -p sandbox-embedded --example api_scenarios
```

For a retained workspace:

```bash
cargo run -p sandbox-embedded --example api_scenarios -- \
  --workspace /path/to/workspace --phase prepare
cargo run -p sandbox-embedded --example api_scenarios -- \
  --workspace /path/to/workspace --phase verify
```

## Browser/WASM/OPFS

```bash
crates/sandbox-embedded/examples/api_scenarios/scripts/run-wasm.bash
```

The script uses the standalone `Cargo.toml` in this directory to avoid central example
dev-dependencies enabling native-only networking on WASM. It builds for
`wasm32-unknown-unknown`, generates bindings with the matching CLI, and drives a real Chrome
browser/page through the DevTools protocol. The page runs a **dedicated Web Worker** and attempts a
prepare/reload/verify OPFS sequence. Any panic or failed scenario is retained in the JSON result.

Additional supported configurations:

```bash
# Base feature set only (useful when isolating VCS).
SANDBOX_API_WASM_FEATURES='' \
  crates/sandbox-embedded/examples/api_scenarios/scripts/run-wasm.bash

# Direct OPFS transport smoke test with a manually constructed Snapshot (no MemoryFs).
SANDBOX_API_WASM_FEATURES='' SANDBOX_API_WASM_MODE=opfs \
  crates/sandbox-embedded/examples/api_scenarios/scripts/run-wasm.bash
```

## Physical Android

Attach the real device and pass its explicit serial (a Wi-Fi `host:port` serial is supported):

```bash
crates/sandbox-embedded/examples/api_scenarios/scripts/run-android.bash 192.168.3.249:34989
```

The runner builds for `aarch64-linux-android` with the configured NDK, pushes the standalone binary
to a unique `/data/local/tmp` directory, executes full prepare and separate-process verify phases,
and removes that directory afterward. Emulator serials and `ro.kernel.qemu=1` are refused. Build,
device, and raw execution reports are saved under `.kimchi/docs/sandbox-embedded-runs/`.

All three targets return nonzero in the presence of real API defects. Passing compilation alone is
never treated as platform readiness.
