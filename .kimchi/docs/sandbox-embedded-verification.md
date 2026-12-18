# sandbox-embedded verification ledger

## Environment inventory

- Rust: `rustc 1.92.0 (ded5c06cf 2025-12-08)`, Cargo 1.92.0.
- Installed targets include `wasm32-unknown-unknown` and `aarch64-linux-android`.
- The workspace lockfile resolves `wasm-bindgen` 0.2.126. Matching CLI 0.2.126 was installed under
  `~/.local/share/sandbox-embedded-tools/` (the existing global 0.2.130 was not replaced).
- Browser: Google Chrome `157.0.8103.38`, driven through its DevTools protocol by Node 22's native
  WebSocket client. A dedicated Web Worker is used for all scenarios.
- Android: `adb`, `ANDROID_HOME=/home/beznet/Android/Sdk`, and
  `NDK_HOME=/home/beznet/Android/Sdk/ndk/29.0.13113456` are available.
- Physical Android: `192.168.3.249:34989`, model `SM-T875`, device `gts7l`, ABI `arm64-v8a`,
  Android 13. The first connection timed out; a user-requested retry connected successfully.

## Desktop API harness

Implementation is under `crates/sandbox-embedded/examples/api_scenarios/`. The initial direct full
run compiled and executed all 13 scenarios. Two mismatches were retained for review:

1. `filesystem_contract`: `CapFs::list` did not satisfy the documented zero `DirEntry.size` for a
   directory.
2. `backend_contract`: files written through `SandboxBackend::write_file` were not included by
   `diff_files` for the supplied sandbox directory.

The public identity, path, shell workflow, complete shell surface, executor, metadata, snapshot,
native OPFS refusal, segments, JavaScript, and VCS groups passed their exercised workflows. These
results are evidence for those workflows only, not a blanket correctness claim.

Final desktop runner command:

```bash
crates/sandbox-embedded/examples/api_scenarios/scripts/run-desktop.bash
```

- `prepare`: all 13 scenarios executed; 11 passed and the two documented mismatches failed; exit 1.
- Separate-process `verify`: `persist/restart.txt` returned `survived restart`; exit 0.
- Overall runner: exit 1, preserving the two real failures rather than reporting false readiness.
- Raw logs: `.kimchi/docs/sandbox-embedded-runs/desktop-prepare.log` and `desktop-verify.log`.
- `bash -n` passed for the runner.

## Browser/WASM

Command:

```bash
crates/sandbox-embedded/examples/api_scenarios/scripts/run-wasm.bash
```

The standalone harness build succeeded for `wasm32-unknown-unknown` with matching CLI 0.2.126.
The actual Chrome worker run failed before `memory_fs_created`: progress reached only `wasm_entry`,
then Rust aborted inside `vfs::MemoryFS::new()`. Source tracing identified `SystemTime::now()` in
`MemoryFsImpl::new`; Rust issue #48564 documents the same unsupported operation on this target.
Because constructor abort uses the WASM `panic=abort` model, no scenario report or OPFS reload was
possible. The base feature set was tested without VCS as a controlled experiment and failed the
same way.

A separate direct transport run avoided `MemoryFs` entirely:

```bash
SANDBOX_API_WASM_FEATURES='' SANDBOX_API_WASM_MODE=opfs \
  crates/sandbox-embedded/examples/api_scenarios/scripts/run-wasm.bash
```

Its `opfs_transport_smoke` executed `clear` and initial `read`, then failed `write` with
`opfs: could not create the snapshot file`. This dynamically confirms the worker transport failure
caused by using `web_sys::window()` rather than worker globals. Logs:
`.kimchi/docs/sandbox-embedded-runs/wasm-build.log`, `wasm-bindgen.log`, `wasm-browser.log`, and
`wasm-browser-version.txt`.

## Physical Android

Command:

```bash
crates/sandbox-embedded/examples/api_scenarios/scripts/run-android.bash 192.168.3.249:34989
```

The full standalone harness built for `aarch64-linux-android`, was pushed to `/data/local/tmp`,
and actually executed on the attached physical device:

- All 13 scenarios produced a JSON report: 10 passed; filesystem directory-size, backend scoping,
  and JavaScript execution failed.
- JavaScript panic is Boa 0.22.0's NaN-box compatibility assertion at
  `boa_engine/src/value/inner/nan_boxed.rs:284`, recommending its `jsvalue-enum` feature.
- All shared shell, executor, metadata, snapshot, native OPFS refusal, segments, and VCS scenarios
  passed on-device; these are limited to the harness's workflows.
- Separate-process `verify` passed; on-device `CapFs` restart payload was `survived restart`.
- Overall runner exit 1 preserves the three defects. Raw logs are under
  `.kimchi/docs/sandbox-embedded-runs/android-*.log` and `android-device.txt`.

## Final checks

- `cargo test -p sandbox-embedded`: 131 passed (120 unit + 11 parity integration), zero failures.
- `cargo test -p sandbox-embedded --no-default-features`: 106 passed (96 unit + 10 parity), zero
  failures.
- `cargo clippy -p sandbox-embedded --all-targets -- -D warnings`: passed, including the new
  desktop example.
- `cargo check -p sandbox-embedded --target wasm32-unknown-unknown --no-default-features`: passed.
- Runner `bash -n` checks: desktop, WASM, and Android scripts all passed.
- Harness-only `rustfmt --check`: passed.
- Workspace `cargo fmt --all --check`: failed on pre-existing production formatting differences.
  Existing production files were not modified because this task is report-only for them.
- `./check.bash`: stopped at the same formatting gate with exit 1; subsequent repository-wide gates
  were therefore not run by that script. This is distinct from the focused passing checks above.
- Repository `scripts/check-wasm.bash`: passed; WASM readiness matched the expected state.
- Repository `scripts/check-android.bash`: passed; all foundation crates compiled for
  `aarch64-linux-android` with NDK 29.0.13113456.

No browser or Android runtime failure above was waived because compilation/lint/readiness checks
passed. The readiness assessment is based on the actual runtime evidence.
