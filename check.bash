#!/usr/bin/env bash
set -euo pipefail

RED='\033[0;31m'
GREEN='\033[0;32m'
BOLD='\033[1m'
RESET='\033[0m'

pass() { echo -e "${GREEN}✓${RESET} $1"; }
fail() { echo -e "${RED}✗${RESET} $1"; exit 1; }
step() { echo -e "\n${BOLD}▸ $1${RESET}"; }

step 'Prerequisites'
command -v git > /dev/null 2>&1 || fail 'Cannot find `git`'

# `jj` and a sandboxing tool are only needed by `sandbox-local`'s tests. Treat
# them as optional so a clean machine (and CI) can still run everything else —
# the affected tests are excluded below instead of failing the whole run.
HAS_JJ=1
if ! command -v jj > /dev/null 2>&1; then
    HAS_JJ=0
    echo '  (optional: jujutsu `jj` not found — sandbox-local tests will be skipped; install with `cargo install --locked jj-cli --bin jj`)'
fi
HAS_SANDBOX=1
if ! command -v bwrap > /dev/null 2>&1 && ! command -v sandbox-exec > /dev/null 2>&1; then
    HAS_SANDBOX=0
    echo '  (optional: no `bwrap`/`sandbox-exec` — sandboxed process tests will be skipped)'
fi
pass 'Required prerequisites found'

# Set all local crates to DEBUG, keeping any existing RUST_LOG.
export RUST_LOG="${RUST_LOG:-warn},$(cargo tree --workspace --depth 0 | grep -oE '^[a-z][a-z0-9_-]+' | sed 's/-/_/g' | sed 's/$/=debug/' | paste -sd, -)"
export RUST_BACKTRACE=1

step "Formatting"
# Suppress diff output so AI agents run `cargo fmt` instead of manually applying each diff.
cargo fmt --all --check > /dev/null 2>&1 || fail "formatting issues found (run 'cargo fmt --all' to fix)"
pass "All Rust code is formatted"

step "Docs formatting"
if [ -f docs/node_modules/.bin/prettier ]; then
    (cd docs && npm run format:check) || fail "docs formatting issues found (run 'cd docs && npm run format' to fix)"
    pass "All docs code is formatted"
else
    echo '  (skipped: run `npm ci --prefix docs` to initialize `node_modules`)'
fi

step "infinity-ui formatting"
if [ -f infinity-ui/node_modules/.bin/prettier ]; then
    (cd infinity-ui && npm run format:check) || fail "infinity-ui formatting issues found (run 'cd infinity-ui && npm run format' to fix)"
    pass "All infinity-ui code is formatted"
else
    echo '  (skipped: run `npm ci --prefix infinity-ui` to initialize `node_modules`)'
fi

step "Clippy (warnings denied)"
cargo clippy --all-targets -- -D warnings || fail "clippy warnings found"
pass "No clippy warnings"

step "Check"
cargo check --all-targets || fail "test targets failed to compile"
pass "Test targets compile"

step "Tests"
if [ "$HAS_JJ" = 1 ] && [ "$HAS_SANDBOX" = 1 ]; then
    cargo test --all-targets || fail "tests failed"
else
    # `sandbox-local` shells out to `jj` and needs a sandboxing tool.
    cargo test --all-targets --workspace --exclude sandbox-local || fail "tests failed"
fi
pass "All tests passed"

step "Host conformance (desktop)"
crates/infinity-conformance/scripts/run-desktop.bash || fail "desktop host conformance failed"
pass "Desktop streaming, tool round-trip, and interrupt scenarios passed"

step "Doctests"
# `--all-targets` does not include doctests. This covers rustdoc examples in
# library crates and the documentation code examples, which the
# infinity-mdtests crate turns into doctests via `include_mdtests`.
cargo test --doc || fail "doctests failed"
pass "All doctests passed"

step "WASM readiness (wasm32-unknown-unknown)"
# Phase 0 gate for the wasm foundation crates. While the fork is migrating
# crate-by-crate this script tracks the expected-red set instead of requiring
# everything to pass; see docs/docs/WASM/implementation-plan.md chunk 0.
if rustup target list --installed | grep -qx wasm32-unknown-unknown; then
    bash scripts/check-wasm.bash || fail "WASM readiness gate failed"
    pass "WASM readiness gate matches the expected Phase 0 state"
    cargo test -p infinity-conformance --target wasm32-unknown-unknown \
        || fail "WASM host conformance failed (check wasm-bindgen-test-runner version)"
    pass "Browser streaming, tool round-trip, and interrupt scenarios passed"
else
    echo '  (skipped: run `rustup target add wasm32-unknown-unknown`)'
fi

step "Android readiness (aarch64-linux-android)"
# Same idea for Android: the foundation crates must compile for the NDK target.
# Requires the rust target plus an NDK (NDK_HOME, or ANDROID_HOME/ndk/*); see
# docs/docs/WASM/README.md → "Building for Android".
if rustup target list --installed | grep -qx aarch64-linux-android \
    && { [ -n "${NDK_HOME:-}" ] || [ -d "${ANDROID_HOME:-/nonexistent}/ndk" ]; }; then
    bash scripts/check-android.bash || fail "Android readiness gate failed"
    pass "Android readiness gate passed"
    if [ -n "${CONFORMANCE_ANDROID_SERIAL:-}" ]; then
        ANDROID_HOME="${ANDROID_HOME:-$HOME/Android/Sdk}" \
            crates/infinity-conformance/scripts/run-android.bash "$CONFORMANCE_ANDROID_SERIAL" \
            || fail "physical Android host conformance failed"
        pass "Android streaming, tool round-trip, and interrupt scenarios passed"
    else
        echo '  (skipped: set CONFORMANCE_ANDROID_SERIAL for the device leg)'
    fi
else
    echo '  (skipped: needs `rustup target add aarch64-linux-android` and an NDK)'
fi

step "Embedded sandbox scenarios"
SCRIPTS=crates/sandbox-embedded/examples/api_scenarios/scripts
WEB=crates/sandbox-embedded/examples/api_scenarios/web
"$SCRIPTS/run-desktop.bash" || fail "desktop embedded-sandbox scenarios failed"
if [ ! -d "$WEB/node_modules/playwright" ]; then
    fail "Playwright is not installed for the embedded-sandbox matrix (run 'npm ci --prefix $WEB --include=dev')"
fi
if ! ls "${HOME}/.cache/ms-playwright"/chromium*-1223 > /dev/null 2>&1 \
    || ! ls "${HOME}/.cache/ms-playwright"/firefox-* > /dev/null 2>&1 \
    || ! ls "${HOME}/.cache/ms-playwright"/webkit-* > /dev/null 2>&1; then
    fail "headless browsers are missing (run 'npx playwright@1.60.0 install chromium firefox webkit')"
fi
SANDBOX_API_WASM_MODE=matrix "$SCRIPTS/run-wasm.bash" \
    || fail "Chromium/Firefox/WebKit embedded-sandbox matrix failed"
if [ -n "${SANDBOX_ANDROID_SERIAL:-}" ]; then
    "$SCRIPTS/run-android.bash" "$SANDBOX_ANDROID_SERIAL" \
        || fail "physical Android embedded-sandbox scenarios failed"
    pass "Desktop, browser matrix and physical Android passed"
else
    pass "Desktop and browser matrix passed (set SANDBOX_ANDROID_SERIAL for the device leg)"
fi

step "Web UI e2e (Playwright)"
# Requires npm (the bundled-web build script runs vite) and the Playwright
# chromium build matching playwright-rs's bundled driver (1.60 → r1223):
#   npx playwright@1.60.0 install chromium
if ! command -v npm > /dev/null 2>&1 || ! ls "${HOME}/.cache/ms-playwright"/chromium*-1223 > /dev/null 2>&1; then
    fail "Web UI e2e prerequisites missing: install npm and run 'npx playwright@1.60.0 install chromium'"
fi
# npm needs a writable cache; fall back to a temp dir when ~/.npm isn't
# writable (e.g. sandboxed environments).
if ! [ -w "${HOME}/.npm" ]; then
    export npm_config_cache="${npm_config_cache:-${TMPDIR:-/tmp}/npm-cache}"
fi
# Some hosts set `omit=dev` globally; the bundled UI build needs tsc/vite.
export npm_config_include=dev
cargo clippy -p infinity-daemon --features e2e-web --all-targets -- -D warnings || fail "web e2e clippy warnings found"
cargo test -p infinity-daemon --features e2e-web --test web_e2e || fail "web e2e tests failed"
pass "Web UI e2e tests passed"

step "THIRD-PARTY file"
if ! command -v cargo-about > /dev/null 2>&1; then
    fail "cargo-about is missing (run 'cargo install cargo-about --features cli')"
fi
EXPECTED="$(mktemp)"
cp THIRD-PARTY "$EXPECTED" 2>/dev/null || true
bash scripts/generate-third-party.sh > /dev/null 2>&1
if [ -f "$EXPECTED" ] && diff -q "$EXPECTED" THIRD-PARTY > /dev/null 2>&1; then
    pass "THIRD-PARTY file is up to date"
elif [ ! -f "$EXPECTED" ] || [ ! -s "$EXPECTED" ]; then
    pass "THIRD-PARTY file generated (commit it)"
else
    fail "THIRD-PARTY file is stale (run 'bash scripts/generate-third-party.sh' and commit)"
fi
rm -f "$EXPECTED"

echo -e "\n${GREEN}${BOLD}All checks passed.${RESET}"
