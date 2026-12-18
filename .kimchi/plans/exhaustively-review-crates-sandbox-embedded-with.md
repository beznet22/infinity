<!-- kimchi-work-id: 42266538-80b1-4a3a-9b23-5feb170d934f -->
## Goal

Exhaustively review `crates/sandbox-embedded` without changing existing production code, and add a new cross-platform API-scenario harness that is implemented and executed desktop-first, then in a real browser with WASM/OPFS and on a physical Android device through `adb`.

## Constraints

- Do not modify existing production source, manifests, integration tests, or platform applications.
- Add only new example/harness files, runner scripts, and review/verification documents.
- Add no project dependencies; use the crate's existing dependencies/dev-dependencies and installed platform tooling.
- Keep behavior changes and defect remediation out of the implementation: findings and recommended fixes are report-only.
- Read every `sandbox-embedded` source and test file; inspect related crates only where needed for trait contracts, consumers, or parity.
- Every reported issue must receive root-cause investigation, web research into production-proven solutions, a cited recommended fix, and an alternatives comparison where relevant. If no proven fix applies, explicitly identify the required design decision.
- Desktop execution comes first. Actual browser/WASM and physical-device Android execution are mandatory acceptance gates; compilation alone is insufficient.
- Never claim platform success from cross-compilation, documentation claims, or an unexecuted runner.

## Chunks

### 1. Build and execute the desktop API-scenario harness

**Scope**

Create an auto-discovered, multi-file Cargo example with a shared scenario model and structured per-scenario reporting. The desktop/full-feature run will exercise every README API-reference item through realistic workflows:

- `BACKEND_ID`, `has_code_runtime`, `SandboxFs`/`CapFs`, all filesystem operations, atomic `create_new`, `resolve`, and `SandboxPath`.
- `Shell`/`CommandOutput`, command routing, pipelines, quoting, redirection, virtual `cd`, feature-gated commands, and expected refusals.
- `EmbeddedExecutor`: run/read/write, display segments, `cwd`, and explicit `stdin`/`env` refusal.
- `EmbeddedBackend`: supported operations, capability predicates, lifecycle behavior, and deliberate unsupported-operation errors.
- `EmbeddedMetadataStore`: put/get/list/delete and JSON interoperability shape.
- `Snapshot`/`SnapshotFile`: capture, encode/decode, truncation rejection, lengths, and native OPFS error behavior.
- `segments`: text/image/diff production, magic-byte detection, media types, rendering, and base64.
- `js`: filesystem/shell globals and runtime limits.
- `vcs`: object store, refs, commits/trees, git/jj command workflows, and documented limitations.

The runner will use isolated temporary workspaces, execute independent scenarios even after another scenario fails, distinguish expected errors from unexpected failures, emit deterministic machine-readable results, and verify persistence with two desktop process invocations against one workspace.

**Files Changed**

- `crates/sandbox-embedded/examples/api_scenarios/main.rs`
- `crates/sandbox-embedded/examples/api_scenarios/report.rs`
- `crates/sandbox-embedded/examples/api_scenarios/scenarios.rs`
- `crates/sandbox-embedded/examples/api_scenarios/README.md`
- `crates/sandbox-embedded/examples/api_scenarios/scripts/run-desktop.bash`
- `.kimchi/docs/sandbox-embedded-verification.md`

**Depends On**

None.

**Accept When**

- `cargo run -p sandbox-embedded --example api_scenarios` compiles without any Cargo manifest edit and executes the complete desktop scenario registry.
- The desktop script performs prepare/restart/verify runs and records each API scenario's actual outcome, including any defect-driven failure rather than hiding it or stopping the remaining independent scenarios.
- `bash -n crates/sandbox-embedded/examples/api_scenarios/scripts/run-desktop.bash` passes.
- Desktop is demonstrably the first runtime target executed.

**Test Coverage**

- New executable coverage in `crates/sandbox-embedded/examples/api_scenarios/main.rs`, `report.rs`, and `scenarios.rs`.
- No existing test file is modified.

**Open Questions**

None. Target-unavailable APIs use explicit target-specific expectations rather than being omitted silently.

### 2. Run the shared scenarios in a real browser with WASM and OPFS

**Scope**

Extend only the newly created harness with WASM entry points and a browser driver. Build `wasm32-unknown-unknown`, generate browser bindings, serve from localhost, and execute in a real installed browser. Cover the browser-applicable shared APIs with `MemoryFs`, shell/dispatch, executor/backend/metadata, segments, snapshots, and VCS; assert feature-derived behavior for APIs omitted from the browser build.

The OPFS scenario will perform clear → initial empty read → snapshot write/read → `MemoryFs::restore`, then reload the page in the same browser profile and verify that persisted data survives the reload before cleanup. Results will be placed in a stable DOM marker/machine-readable output so the runner fails on missing, malformed, or unsuccessful reports.

**Files Changed**

- `crates/sandbox-embedded/examples/api_scenarios/main.rs`
- `crates/sandbox-embedded/examples/api_scenarios/scenarios.rs`
- `crates/sandbox-embedded/examples/api_scenarios/web/index.html`
- `crates/sandbox-embedded/examples/api_scenarios/web/runner.js`
- `crates/sandbox-embedded/examples/api_scenarios/scripts/run-wasm.bash`
- `crates/sandbox-embedded/examples/api_scenarios/README.md`
- `.kimchi/docs/sandbox-embedded-verification.md`

**Depends On**

Chunk 1.

**Accept When**

- The script builds the example for `wasm32-unknown-unknown`, generates web bindings with a CLI compatible with the lockfile's `wasm-bindgen` version, and exits unsuccessfully on build, browser, assertion, or timeout failure.
- An actual browser executes all browser-applicable scenarios, not merely a WASM compile/check.
- The OPFS read/write/restore sequence succeeds across a real page reload, or the observed failure is retained as verified evidence for the review; OPFS cleanup is attempted and its result recorded.
- Browser/version, exact commands, and scenario results are recorded in the verification report.

**Test Coverage**

- New browser driver coverage in `crates/sandbox-embedded/examples/api_scenarios/web/runner.js`.
- Shared browser scenarios in `crates/sandbox-embedded/examples/api_scenarios/scenarios.rs`.
- No existing test file is modified.

**Open Questions**

None. If required browser/CLI tooling is unavailable, this acceptance gate remains explicitly blocked rather than being replaced by cross-compilation.

### 3. Build and execute the full harness on physical Android through `adb`

**Scope**

Add an Android runner for the same native example and full feature set. Locate the NDK using the repository's established environment conventions, cross-build for the requested ABI/serial, push the executable to a unique `/data/local/tmp` workspace on the selected physical device, and run prepare/restart/verify phases through `adb shell`. Capture standard output/error and the structured scenario report, clean up only the harness-owned paths, and verify desktop/Android behavioral parity with target-appropriate expectations.

**Files Changed**

- `crates/sandbox-embedded/examples/api_scenarios/main.rs`
- `crates/sandbox-embedded/examples/api_scenarios/scenarios.rs`
- `crates/sandbox-embedded/examples/api_scenarios/scripts/run-android.bash`
- `crates/sandbox-embedded/examples/api_scenarios/README.md`
- `.kimchi/docs/sandbox-embedded-verification.md`

**Depends On**

Chunk 1; independent of Chunk 2.

**Accept When**

- `bash -n` passes for the Android script, and the script requires an explicit reachable physical-device serial rather than silently accepting an emulator or compile-only result.
- The example actually executes on the selected Android device through `adb`, including all full-build APIs and a separate-process persistence check.
- Device model/ABI/Android version, commands, exit statuses, and per-scenario results are recorded; missing NDK/device tooling remains a visible acceptance blocker.

**Test Coverage**

- Physical-device execution of `crates/sandbox-embedded/examples/api_scenarios/scenarios.rs`.
- New device orchestration in `crates/sandbox-embedded/examples/api_scenarios/scripts/run-android.bash`.
- No existing Android application or test file is modified.

**Open Questions**

None.

### 4. Audit filesystem, persistence, rendering, and target parity; research each finding

**Scope**

Read and trace every path through:

- `src/lib.rs`
- `src/fs/mod.rs`
- `src/fs/wasm.rs`
- `src/opfs.rs`
- `src/snapshot.rs`
- `src/segments.rs`

Trace entry points and consumers from `lib.rs`/`executor.rs`, and inspect related contract/call-site code in `sandbox-core`, `sandbox-local`, `sandbox-remote`, and `infinity-wasm` only as required. Reconcile implementation behavior with README/PARITY claims and the desktop/browser/Android observations.

Evaluate all six requested dimensions, with a dedicated end-to-end FS audit of backend-trait design, capability bounds and locking, sync/async mismatch, atomic create/write/rename, flush/close/durability semantics, crash recovery, snapshot integrity and resource bounds, quota/persistence handling, path/symlink/NUL/Unicode concerns, OPFS lifecycle, full three-target parity, and `segments`/`snapshot` integration.

For every issue, trace its root cause and research authoritative sources and mature implementations—such as the File System API/WHATWG or W3C specifications where applicable, MDN, Rust std/Tokio docs, `cap-std`/`cap-primitives`, OPFS-backed projects, SQLite/LMDB durability patterns, and established snapshot formats. Compare credible proven alternatives and select one for this architecture without inventing an untested design.

**Files Changed**

- `.kimchi/docs/sandbox-embedded-fs-review.md`
- `.kimchi/docs/sandbox-embedded-research.md`
- `.kimchi/docs/sandbox-embedded-verification.md`

**Depends On**

Chunks 1–3 for runtime evidence; static reading can begin once the desktop harness exists.

**Accept When**

- Every listed source file is read, all `SandboxFs` operations and OPFS/snapshot call chains are traced, and the three-target parity matrix is explicit.
- Each finding includes severity, exact current `file:line`, symptom, impact, root cause, recommended fix, cited source, and why the source's approach is production-proven.
- The production-ready FS gap list explicitly addresses async design, atomicity/durability, quota, path sanitization, locking/concurrency, crash recovery, and snapshot/segments integration; clean subareas are named.
- Any lack of a proven universal solution is labeled as a design decision rather than filled with speculative advice.

**Test Coverage**

- Assess inline unit tests in all listed modules, relevant cases in `tests/parity.rs`, and corresponding scenarios in `examples/api_scenarios/scenarios.rs`.
- Identify missing security, crash, quota, concurrency, persistence, and cross-target tests; do not modify existing tests.

**Open Questions**

None.

### 5. Audit executor, dispatch, commands, and JavaScript; research each finding

**Scope**

Read and trace:

- `src/executor.rs`
- `src/dispatch/mod.rs`
- `src/dispatch/parse.rs`
- `src/dispatch/commands.rs`
- `src/commands/mod.rs`
- `src/commands/files.rs`
- `src/commands/text/mod.rs`
- `src/commands/text/transforms.rs`
- `src/js.rs`

Cross-check `sandbox-core/src/executor.rs`, error types, and relevant host/local/remote/WASM call sites. Account for every command and dispatch arm, all unsupported forms, feature gates, stream/redirection behavior, and entry-point-to-filesystem propagation. Audit correctness, swallowed errors and panic paths, resource/complexity limits, parser and regex behavior, allocations/copies, sync blocking on async APIs, filesystem consistency, JS isolation and interrupt/loop/recursion enforcement, unsafe code, and missing adversarial tests.

Research each concrete finding against primary documentation and mature solutions—for example POSIX/shell parsing rules, established shell implementations, Rust regex/security guidance, Boa's official execution/interruption APIs, and proven resource-limiting patterns. Cite sources per finding and justify the recommended option for an in-process, no-spawn sandbox.

**Files Changed**

- `.kimchi/docs/sandbox-embedded-execution-review.md`
- `.kimchi/docs/sandbox-embedded-research.md`
- `.kimchi/docs/sandbox-embedded-verification.md`

**Depends On**

Chunk 1; incorporates browser/Android evidence from Chunks 2–3 when available.

**Accept When**

- Every file is read, every dispatch/command arm is accounted for, and `SandboxExecutor` conformance is checked against actual consumers rather than only the trait signature.
- Findings cover correctness, gaps, hot-path overhead, design, security, portability, and test evidence, each with exact location, root cause, impact, and researched recommended fix.
- Deliberate unsupported commands/features are clearly separated from accidental stubs or broken successful paths; clean command/runtime areas are explicitly listed.

**Test Coverage**

- Audit inline dispatch/command/JS tests and `commands/text/transforms.rs`.
- Cross-reference the new executable scenario registry and identify missing parser, limit, adversarial-input, cancellation, and concurrency tests without altering existing tests.

**Open Questions**

None.

### 6. Audit backend, metadata, VCS, public claims, and the complete test surface

**Scope**

Read and trace:

- `src/backend.rs`
- `src/metadata.rs`
- `src/vcs/mod.rs`
- `src/vcs/commands.rs`
- `src/vcs/commit.rs`
- `src/vcs/objects.rs`
- `tests/harness/mod.rs`
- `tests/parity.rs`
- `README.md`
- `PARITY.md`

Cross-check all applicable methods and semantics against `sandbox-core/src/sandbox.rs`, `metadata.rs`, `server.rs`, `types.rs`, and `error.rs`, then inspect relevant `sandbox-local`, `sandbox-remote`, and `infinity-wasm` call sites. Verify capability predicates, path validation boundaries, atomicity/error mappings, async blocking, lifecycle and cleanup behavior, metadata corruption handling, git object/ref/tree correctness, jj claims, and whether every documented parity/test claim is supported by code and executed evidence.

For every finding, research proven approaches in official Git documentation/specifications, `gitoxide`/Git behavior, metadata-store patterns, mature sandbox/server implementations, and authoritative Rust async guidance. Do not treat README/PARITY assertions as proof.

**Files Changed**

- `.kimchi/docs/sandbox-embedded-backend-vcs-review.md`
- `.kimchi/docs/sandbox-embedded-research.md`
- `.kimchi/docs/sandbox-embedded-verification.md`

**Depends On**

Chunk 1; uses platform results from Chunks 2–3 where relevant.

**Accept When**

- Every listed source/test/document file is read, every relevant `SandboxBackend`/`MetadataStore` implementation is cross-checked, and all VCS public entry points are traced.
- Documentation claims are classified as verified, overstated, stale, or unsupported using code, call sites, tests, and runtime observations.
- Every finding follows the required location/impact/root-cause/researched-fix format; clean contract/VCS/test areas are named explicitly.

**Test Coverage**

- Exhaustively assess `tests/parity.rs`, `tests/harness/mod.rs`, and inline backend/metadata/VCS tests.
- Cross-reference harness scenarios and identify missing RAP, lifecycle, corruption, interoperability, and failure-path tests without editing them.

**Open Questions**

None.

### 7. Synthesize the review, validate it, and run final checks

**Scope**

Merge and deduplicate all static, researched, and runtime findings into the requested final report:

1. One-paragraph overall readiness assessment.
2. Critical / High / Medium / Low findings with `file:line`, defect, impact, root cause, recommended fix, citation, and battle-tested rationale.
3. Explicit clean areas and known limitations that are intentional rather than defective.
4. A concrete production-ready pluggable-FS requirements list.
5. A final prioritized "must implement" list in recommended order, naming the proven solution per entry and flagging genuine design decisions.

Validate each citation against the actual issue, recheck exact locations against the unchanged source, separate verified facts from hypotheses, and ensure no defect is dropped because another finding has the same root cause. Run the repository's prescribed checks and record environment-related failures without misattributing them.

**Files Changed**

- `.kimchi/docs/sandbox-embedded-review.md`
- `.kimchi/docs/sandbox-embedded-verification.md`
- `.kimchi/docs/sandbox-embedded-research.md`

**Depends On**

Chunks 1–6.

**Accept When**

- The report contains every discovered defect however small, all findings have researched fixes or explicit design-decision flags, and no source file remains unreviewed.
- The final blocker list is ordered by dependency and production risk, with FS work covered end to end.
- Desktop, browser/WASM, and physical Android execution evidence is present; any unavailable mandatory gate leaves the overall work explicitly incomplete/blocked.
- `./check.bash` is run, and crate-specific test/lint/configuration results plus harness results are accurately recorded. The only created/changed files are the approved new harness and `.kimchi/docs` artifacts.

**Test Coverage**

- Run and record:
  - `cargo test -p sandbox-embedded`
  - `cargo test -p sandbox-embedded --no-default-features`
  - `cargo clippy -p sandbox-embedded --all-targets -- -D warnings`
  - The crate's documented WASM and Android checks.
  - All three new platform runner scripts.
  - `./check.bash`
- No existing test file is modified.

**Open Questions**

None.

## Verification Strategy

- **Chunk 1:** Run the desktop example twice against a retained workspace; validate the structured scenario totals, expected-refusal cases, restart persistence, and nonzero-on-unexpected-failure behavior. Run `bash -n` and `cargo fmt --check`.
- **Chunk 2:** Run `scripts/run-wasm.bash`; inspect the real browser report and browser/version data. Require explicit OPFS phase markers before and after reload, not a same-page read alone.
- **Chunk 3:** Run `scripts/run-android.bash <serial>`; verify the selected device with `adb`, confirm remote process exit statuses, and inspect separate-invocation persistence evidence.
- **Chunks 4–6:** Maintain a file-by-file checklist, call-chain notes, and a finding ledger linking every finding to source lines, dynamic evidence where available, and external primary sources. Research is performed per finding and recorded in `.kimchi/docs/sandbox-embedded-research.md`.
- **Chunk 7:** Re-read final findings against the completion criteria, deduplicate without losing distinct impacts, run all available tests/lints/checks, and compare repository status against the approved new-file boundary. Pre-existing or unrelated workspace failures will be reported separately.

The harness design is supported by [Cargo's target-discovery documentation](https://doc.rust-lang.org/cargo/reference/cargo-targets.html), which confirms that examples use package dependencies/dev-dependencies and are auto-discovered; the [`wasm-bindgen` CLI guide](https://rustwasm.github.io/docs/wasm-bindgen/reference/cli.html), which documents `--target web` and `--out-dir`; and [MDN's OPFS documentation](https://developer.mozilla.org/en-US/docs/Web/API/File_System_API/Origin_private_file_system), which establishes secure-context, worker, quota, and browser-runtime constraints.

## Decision Log

- **New auto-discovered example, not a manifest-wired binary.** This satisfies the approved "new harness files only" boundary while using existing dependencies. Rejected alternative: modify `Cargo.toml` or existing applications, which the user did not allow.
- **One shared scenario registry with target adapters.** This makes coverage comparable across desktop, browser, and Android. Rejected alternative: three unrelated smoke tests, which would make API omissions and behavioral drift difficult to detect.
- **Desktop first.** It gives the shortest build/debug cycle and establishes expected full-feature behavior before browser and device execution.
- **Real browser plus OPFS reload, not WASM compilation.** Compilation cannot establish JS bindings, OPFS behavior, restore correctness, or persistence.
- **Physical Android executable driven by `adb`, not a new Tauri/APK integration.** This directly runs the same Rust APIs on-device without touching the existing app. Rejected alternative: modify an existing APK/product, violating scope and slowing the desktop-first feedback loop.
- **Independent scenario results and expected-error assertions.** A real defect must not prevent unrelated APIs from being exercised, and documented unsupported behavior must not be mislabeled as an unexpected failure.
- **Research is mandatory per finding.** Official specifications/docs and mature implementations take precedence over intuition. Multiple proven fixes will be compared for fit; no novel fix will be presented as established practice.
- **No production fixes.** The harness exposes defects and the report recommends fixes; implementation remains unchanged for a later approved task.

## Risks

- **Physical Android device, `adb`, NDK, browser, or matching `wasm-bindgen` CLI is unavailable — High.** Detect and record exact tool/device prerequisites early. Do not substitute compilation or emulation for the selected acceptance gate; mark completion blocked and request the missing environment.
- **Version mismatch between `wasm-bindgen-cli` and the lockfile — Medium.** Read the resolved crate version from `Cargo.lock`, check the CLI version, and keep generated artifacts under `target/`; record the exact versions used.
- **Existing defects cause harness scenarios to fail — High.** Continue independent scenarios, preserve outputs and exit failures, and convert failures into investigated findings. Do not silently weaken assertions or modify production code to make the harness pass.
- **Browser storage is cleared or OPFS differs in headless mode — Medium.** Reuse one browser profile within the run, serve from a secure localhost origin, verify before/after-reload markers, and report browser-specific behavior rather than generalizing it.
- **Large crate/research scope introduces omissions or stale citations — Medium.** Use file/finding ledgers, primary sources, exact-line rechecks, and the final synthesis checklist before declaring completion.
- **Repository-wide checks expose unrelated pre-existing failures — Medium.** Capture focused crate evidence and `./check.bash` output separately; attribute only failures demonstrated to belong to this review/harness.