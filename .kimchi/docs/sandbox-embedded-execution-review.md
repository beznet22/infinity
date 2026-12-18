# Executor, dispatch, commands, and JavaScript review

Scope: every file in `src/executor.rs`, `src/dispatch/`, `src/commands/`, and `src/js.rs`, including
inline tests and `text/transforms.rs`. `sandbox-core`'s executor contract and the Android/desktop
runtime results were cross-checked. No dispatch arms were skipped.

## High

### `src/executor.rs:114-133` — rejected `stdin`/`env` requests execute first

- **Wrong/impact:** `shell.run(&line)` happens before checking `request.stdin` and `request.env`.
  A request that is subsequently rejected with `Err` or a failed status can already have created,
  changed or deleted files, run VCS commands, or consumed unbounded JS/shell work. This is a
  correctness and authorization-invariant failure: callers reasonably associate refusal with no
  execution.
- **Root cause:** request preconditions were added after dispatch rather than before any side-effect.
- **Recommended fix:** validate `argv`, `cwd`, `stdin` and `env` completely before constructing or
  running a shell. Return one consistent contract for both unsupported fields (prefer a typed
  `CommandError`, matching the PARITY claim), then dispatch only a valid request. Regression tests
  must place a write command in `argv` and assert its target remains absent/unchanged for both
  rejected fields.
- **Evidence/proven rationale:** the sibling `ProcessSandboxExecutor` in
  `sandbox-core/src/executor.rs` validates paths and configures `stdin`/`env` before `spawn`, the
  established preflight pattern. Fail-before-side-effects is the same capability-security rule.

### `src/dispatch/parse.rs:142`, `src/commands/text/mod.rs:59` — read errors become successful empty input/search results

- **Wrong/impact:** `read_or_empty` resolves/reads then converts every error into `String::new()`.
  `head`, `wc`, `sort`, `uniq`, `cut`, `awk`, and file/stdin consumers can therefore succeed with
  empty output for missing files, escapes, directories, or I/O failures. `grep::search_file` likewise
  skips every read error and returns a successful “no matches” result. These are exactly the silent
  empty-result defects the crate says it avoids.
- **Root cause:** nullable/empty input was chosen over `Result` at helper boundaries, so callers
  cannot distinguish valid empty input from failure.
- **Recommended fix:** return `Result<String, SandboxError>` from `input_for`/file helpers and `grep`,
  and propagate it as a nonzero command result. Missing file and no-match are different states;
  preserve that distinction throughout pipelines. Add missing-file, directory-as-file, malformed
  path, and injected-I/O-error tests for each affected command family.
- **Evidence/proven rationale:** standard utility/shell errors must affect exit status; this also
  follows the repository's explicit rule never to ignore `Result::Err`.

### `src/dispatch/commands.rs:48`, `:196`, `:320`, `:357` — generic operand parsing consumes option values as filenames

- **Wrong/impact:** `operands` removes only strings starting with `-`, not their values. For example,
  `cut -d , -f 1 fields.csv` sends `,` to `input_for` as the filename; the read then silently becomes
  empty input. `awk -F , ...` has the same defect. `grep --include md needle src` takes `md` as the
  regex and `needle` as the root path rather than using `needle/src` as intended. Invalid `-n` counts
  silently become ten (`:130-134`), and malformed cut fields disappear (`:384-388`).
- **Root cause:** each command reuses a loose operand extractor while separately looking up flags;
  no command-specific option parser tracks consumed arguments.
- **Recommended fix:** implement command-specific parsing that consumes each option and its value
  exactly once before resolving input files, supports `--`, and errors on missing/invalid values and
  unsupported options. Then assert stdout content, not just status, in all command tests.
- **Evidence/proven rationale:** [POSIX Utility Conventions](https://pubs.opengroup.org/onlinepubs/9799919799.2024edition/basedefs/V1_chap12.html)
  explicitly distinguishes option-arguments from operands and points implementations to the proven
  `getopt` model. A small table-driven parser is appropriate here; a permissive substring filter is
  not.

### `src/dispatch/mod.rs:181-196`, `src/dispatch/commands.rs:241-260` — append paths lose data and bytes

- **Wrong/impact:** `>`/`>>` and `tee -a` read existing data through `String::from_utf8_lossy` and
  default on any read error. An unreadable existing file can be overwritten with only new output,
  despite append semantics. Valid non-UTF-8 bytes are changed and allocations grow by the entire
  existing file. Read-append races also allow two writers to lose each other's updates.
- **Root cause:** append is emulated as a byte-insensitive read/concatenate/rewrite through the
  limited trait rather than a real append operation.
- **Recommended fix:** add a byte-preserving `SandboxFs::append` operation using atomic end-position
  writes, propagate all read/open/write failures, and avoid lossy text conversion for arbitrary
  files. If the pluggable backend cannot support true append, refuse `>>`/`tee -a` rather than
  approximating incorrectly.
- **Evidence/proven rationale:** Rust [`OpenOptions::append`](https://doc.rust-lang.org/std/fs/struct.OpenOptions.html#method.append)
  guarantees writes at current end even with other threads/processes appending, and documents the
  separate interleaving limits. `cap_std::fs::OpenOptions` offers the same capability-scoped model.

### `src/executor.rs:121-135`, `src/backend.rs:69-151`, `src/metadata.rs:41-87` — synchronous filesystem/shell work runs inside async tasks

- **Wrong/impact:** every public async method executes synchronous `cap-std`, `vfs`, string/regex,
  recursive traversal, or full-shell work without a yield. Large reads/writes, recursive commands or
  JS execution can stall all tasks on a Tokio worker/shared executor. JS is additionally callable on
  async hosts through the same in-process design.
- **Root cause:** making `SandboxFs` synchronous was correctly kept simple at the internal shell
  boundary, but no native offload boundary was added at async public APIs.
- **Recommended fix:** on native, move bounded blocking work through `tokio::task::spawn_blocking`
  using owned `Arc`/request values, with concurrency limits; keep direct local execution on wasm.
  Apply this consistently to executor/backend/metadata, not only one entry point. Cancellation must
  be described as stop-waiting, not assumed to stop an already-running OS write.
- **Evidence/proven rationale:** [Tokio's task documentation](https://docs.rs/tokio/latest/tokio/task/)
  requires blocking work to yield/offload, and [`spawn_blocking`](https://docs.rs/tokio/latest/tokio/task/fn.spawn_blocking.html)
  documents both the recommended solution and its limits/cancellation behavior.

### `src/js.rs:37-48`, `:87-120`, and recursive command paths — limits do not bound memory or all compute

- **Wrong/impact:** the custom limits expose only loop iterations and recursion depth. Large source,
  array/string/object allocations, regex/JSON filters, full-file reads, and output/transcript size
  are unbounded; recursive grep/find/VCS walks can exhaust stack or run indefinitely on deep trees.
  A while-loop test does not protect the process from OOM or expensive builtins.
- **Root cause:** one successful loop-limit test was treated as a general resource-safety contract.
- **Recommended fix:** immediately add source/input/output/file/depth caps and expose Boa stack-size
  limits alongside loop/recursion. **A design decision is required for stronger isolation:** Boa's
  public limits do not provide a general memory quota or guaranteed cancellation of every native
  allocation/builtin, and `spawn_blocking` tasks cannot be forcibly cancelled either. Do not claim
  hostile-code safety from an in-process watchdog; choose and document either cooperative limits for
  trusted/model-generated code or a separately isolated runtime architecture with a real resource
  supervisor.
- **Evidence/proven rationale:** [Boa `RuntimeLimits`](https://docs.rs/boa_engine/latest/boa_engine/vm/struct.RuntimeLimits.html)
  lists loop, backtrace, stack-size and recursion operations, not heap quotas. Tokio likewise
  documents that blocking work cannot generally be aborted. No single existing API solves the full
  isolation problem here.

## Medium

### `src/commands/text/mod.rs:216-219` — advertised sed `i` flag is ignored

- **Wrong/impact:** the documented `s/.../.../[gi]` support parses flags but reads only `g`; `i`
  silently performs case-sensitive substitution. Unsupported flag characters are also accepted.
- **Root cause:** regex compilation does not receive the parsed case-insensitive option.
- **Recommended fix:** either compile with a proven case-insensitive regex builder and reject every
  unknown flag, or explicitly refuse `i` until the WASM-size budget permits the fuller `regex`
  implementation. Never accept-and-ignore it; add `g`, `i`, `gi`, and invalid-flag tests.
- **Evidence/proven rationale:** [`regex::RegexBuilder::case_insensitive`](https://docs.rs/regex/latest/regex/struct.RegexBuilder.html)
  is the established correct implementation and exposes `size_limit` controls; explicitly rejecting
  the flag is the smaller alternative when binary size dominates.

### `src/commands/text/mod.rs:151-186` and `:313-359` — documented unsupported tr/awk forms succeed with invented output

- **Wrong/impact:** the README promises refusal for `tr` classes such as `[:alpha:]`, but `tr`
  treats class characters as a literal set instead of rejecting them. `awk` checks only that an action
  begins with `print`; forms such as `{print $1+$2}` are rendered as arbitrary text rather than
  rejected arithmetic, contradicting the documented limitation.
- **Root cause:** transformations operate on partial syntax without a complete grammar/feature check.
- **Recommended fix:** validate the entire supported grammar before evaluation. Explicitly recognize
  and reject POSIX classes/repetition and any non-supported awk expression/action; add named tests
  for every advertised refusal. Prefer errors over approximation when implementing full awk/tr is
  out of scope.
- **Evidence/proven rationale:** the crate's correct explicit-refusal policy, together with [POSIX
  utility conventions](https://pubs.opengroup.org/onlinepubs/9799919799.2024edition/basedefs/V1_chap12.html),
  avoids silently redefining familiar command syntax.

### `src/dispatch/parse.rs:20-44`, `:64-99` — quote/operator/redirect parser defines different shell syntax

- **Wrong/impact:** top-level splitting tracks quote characters but not backslash escaping, so
  escaped special characters inside double quotes can incorrectly start a split/redirect. A single
  `&` is treated like `&&` and executed sequentially instead of rejected as unsupported. Invalid or
  escaping redirects are returned as ordinary command text, allowing messages such as `echo hi >
  ../x` to succeed instead of reporting the failed redirect. Redirect targets are not shell-word
  decoded, so quoted filenames/spaces are misread.
- **Root cause:** independent character scanners define syntax separately from `shell_words::split`,
  producing two incompatible lexers.
- **Recommended fix:** tokenize once into a small command AST (words, `&&`, `;`, `|`, redirects)
  with a maintained shell-word parser plus explicit operator states. Reject unsupported `&`, missing
  targets, malformed quoting, multiple redirects, and path-resolution failures before execution.
- **Evidence/proven rationale:** [POSIX Shell Command Language §2](https://pubs.opengroup.org/onlinepubs/9799919799.2024edition/utilities/V3_chap02.html)
  defines escaping, quoting and redirect operators. Use the existing `shell_words` tokenization
  rather than adding another incompatible hand-written lexer.

### `src/commands/files.rs:96-117` — `mktemp` is racy

- **Wrong/impact:** candidate selection uses `exists` followed by non-exclusive `write`. Two native
  shells can both select the same candidate and both succeed/overwrite, contrary to unique temporary
  file semantics. The predictable per-workspace counter also gives other writers trivial names to
  win.
- **Root cause:** uniqueness is inferred from a directory scan rather than atomic creation.
- **Recommended fix:** delegate atomic temporary creation to capability-scoped `cap_tempfile` (and a
  backend create-exclusive path for in-memory implementations); never use `exists` as the proof of
  uniqueness. Add a real concurrent barrier test.
- **Evidence/proven rationale:** [`cap_tempfile::TempFile`](https://docs.rs/cap-tempfile/latest/cap_tempfile/struct.TempFile.html)
  is the staged capability-native equivalent of `NamedTempFile`, already used in the ecosystem.

### `src/executor.rs:71` — diff generation treats every prior-read error as an empty old file

- **Wrong/impact:** `write_segments` cannot distinguish missing from unreadable/corrupt/I/O failure;
  it computes a creation diff and may replace existing data while hiding the initial failure.
- **Root cause:** `unwrap_or_default` erases error state at the read-before-write boundary.
- **Recommended fix:** map only a concrete not-found error to empty old contents; propagate every
  other error and avoid writing. Keep binary writes out of text diff generation.

### `src/js.rs:112-120`, `:202-216`, `:277` — scalar conversion and poison errors are hidden

- **Wrong/impact:** JS value-to-string errors become empty return values; host argument conversion
  errors become “missing argument”; poisoned cwd/transcript locks fall back to root/empty text.
  Falling back to root after poisoning can direct subsequent file operations at an unintended
  directory.
- **Root cause:** `Option`/default recovery is used for errors that need to abort the operation.
- **Recommended fix:** propagate conversion failures as `JsError` and lock poisoning as a
  `SandboxError`/`JsError` with context. Never recover cwd from lock poison; remove the unused realm
  and attribute-silencing scaffolding while simplifying this path.
- **Evidence/proven rationale:** these are ordinary Rust `Result` error-propagation semantics and the
  repository explicitly forbids ignored errors. Default values are valid for empty files, not failed
  conversions.

## Low

### `src/executor.rs:124-128`, `PARITY.md` executor table — environment refusal has two contracts

- **Wrong/impact:** env produces `Ok(ExecOutput{status:1})`, while PARITY says `Err` like stdin; hosts
  cannot rely on the documented shape.
- **Recommended fix:** use the same typed error behavior for both and test it. The important
  side-effect ordering fix above is separate.

### `src/dispatch/mod.rs:149`, `src/dispatch/parse.rs:41` — avoidable whole-output allocations

- **Wrong/impact:** every pipeline stage clones prior stdout and every separator clones the buffer
  being accumulated. Large text workloads therefore copy output unnecessarily. These are lower
  priority than correctness but avoidable in the command hot path.
- **Recommended fix:** transfer ownership with `std::mem::take` when the old result is no longer
  needed and move segment buffers rather than cloning. Benchmark representative large pipelines
  before/after.
- **Evidence/proven rationale:** [`std::mem::take`](https://doc.rust-lang.org/std/mem/fn.take.html)
  exists for ownership transfer without `Clone`.

## Clean areas

- All 27 base command names plus feature-gated `jq`, `git`, and `jj` have explicit dispatch arms and
  are sorted/deduplicated in `Shell::supported()`; unknown process programs return a nonzero typed
  message instead of spawning.
- `EmbeddedExecutor` preserves argv words through `shell_words::quote`, rejects empty argv and path
  escapes, and returns byte-oriented `ExecOutput`.
- `cd` mutates only `Shell` state; no process-wide `chdir` was found.
- Pipeline execution stops at failed stages and `&&`/`;` stop on failure in ordinary forms. Quoted
  pipes/semicolons without escapes work as intended in tested cases.
- The `TextDiff`/unified-diff producers work for ordinary text and unchanged files are handled
  deliberately.
- The `unsafe Trace` implementation for `HostHandle` contains only Arc/Rust values and no GC-managed
  JS references; its safety comment is consistent with the inspected fields. No other unsafe blocks
  were found in this crate.
- Feature-disabled `jq` returns an explicit message; full feature-enabled `Default` runtime limits
  are applied consistently to new Boa contexts (subject to Android compatibility and resource gaps).
