#!/usr/bin/env bash
# Build and execute the API scenarios in a real browser Worker, including an
# actual page reload that reads the OPFS snapshot written by the first phase.
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CRATE_DIR="$(cd "$SCRIPT_DIR/../../.." && pwd)"
REPO_ROOT="$(cd "$CRATE_DIR/../.." && pwd)"
OUT_DIR="$REPO_ROOT/.kimchi/docs/sandbox-embedded-runs"
WEB_OUT="$REPO_ROOT/target/sandbox-embedded-api-web"
PORT="${SANDBOX_API_WASM_PORT:-8765}"
BROWSER="${GOOGLE_CHROME:-/usr/bin/google-chrome}"
TOOL_BIN="$HOME/.local/share/sandbox-embedded-tools/bin/wasm-bindgen"
WASM_BINDGEN_BIN="${WASM_BINDGEN:-$TOOL_BIN}"
mkdir -p "$OUT_DIR" "$WEB_OUT"
export CARGO_TARGET_DIR="$REPO_ROOT/target/api-scenarios-standalone"

if [[ ! -x "$WASM_BINDGEN_BIN" ]]; then
  WASM_BINDGEN_BIN="$(command -v wasm-bindgen)"
fi
expected_version="$(awk '/^name = "wasm-bindgen"$/{getline; gsub(/version = |"/, ""); print; exit}' "$REPO_ROOT/Cargo.lock")"
actual_version="$($WASM_BINDGEN_BIN --version | awk '{print $2}')"
if [[ "$actual_version" != "$expected_version" ]]; then
  printf 'wasm-bindgen CLI %s does not match lockfile %s\n' "$actual_version" "$expected_version" >&2
  exit 2
fi
if [[ ! -x "$BROWSER" ]]; then
  printf 'browser not executable: %s\n' "$BROWSER" >&2
  exit 2
fi

cd "$REPO_ROOT"
FEATURES="${SANDBOX_API_WASM_FEATURES-vcs}"
feature_args=()
if [[ -n "$FEATURES" ]]; then
  feature_args=(--features "$FEATURES")
fi
cargo build --manifest-path "$CRATE_DIR/examples/api_scenarios/Cargo.toml" \
  --target wasm32-unknown-unknown --no-default-features "${feature_args[@]}" \
  >"$OUT_DIR/wasm-build.log" 2>&1
build_status=$?
cat "$OUT_DIR/wasm-build.log"
if ((build_status != 0)); then
  exit "$build_status"
fi

"$WASM_BINDGEN_BIN" \
  target/api-scenarios-standalone/wasm32-unknown-unknown/debug/api_scenarios.wasm \
  --target web --out-dir "$WEB_OUT" --out-name api_scenarios \
  >"$OUT_DIR/wasm-bindgen.log" 2>&1
bindgen_status=$?
cat "$OUT_DIR/wasm-bindgen.log"
if ((bindgen_status != 0)); then
  exit "$bindgen_status"
fi

PROFILE="$(mktemp -d "${TMPDIR:-/tmp}/sandbox-embedded-chrome.XXXXXX")"
python3 -m http.server "$PORT" --bind 127.0.0.1 --directory "$REPO_ROOT" \
  >"$OUT_DIR/wasm-server.log" 2>&1 &
SERVER_PID=$!
cleanup() {
  kill "$SERVER_PID" 2>/dev/null || true
  wait "$SERVER_PID" 2>/dev/null || true
  rm -rf "$PROFILE"
}
trap cleanup EXIT

ready=0
for _ in $(seq 1 50); do
  if python3 -c "import urllib.request; urllib.request.urlopen('http://127.0.0.1:$PORT/', timeout=1).close()" 2>/dev/null; then
    ready=1
    break
  fi
  sleep 0.1
done
if ((ready == 0)); then
  printf 'local web server did not become ready\n' >&2
  exit 1
fi

MODE="${SANDBOX_API_WASM_MODE-scenarios}"
case "$MODE" in
  scenarios)
    suffix=""
    page="index.html"
    driver="browser-driver.mjs"
    log="wasm-browser.log"
    ;;
  opfs)
    suffix="?mode=opfs"
    page="index.html"
    driver="browser-driver.mjs"
    log="wasm-opfs.log"
    ;;
  quota)
    suffix="?mode=quota"
    page="index.html"
    driver="browser-driver.mjs"
    log="wasm-quota.log"
    ;;
  contention)
    suffix=""
    page="lock.html"
    driver="contention-driver.mjs"
    log="wasm-contention.log"
    ;;
  matrix)
    suffix=""
    page=""
    driver="cross-browser.mjs"
    log="wasm-matrix.log"
    ;;
  *)
    printf 'unknown WASM mode: %s\n' "$MODE" >&2
    exit 2
    ;;
esac
SANDBOX_API_QUOTA_BYTES="${SANDBOX_API_QUOTA_BYTES:-1048576}" \
  GOOGLE_CHROME="$BROWSER" node \
  "$CRATE_DIR/examples/api_scenarios/web/$driver" \
  "http://127.0.0.1:$PORT/crates/sandbox-embedded/examples/api_scenarios/web/$page$suffix" \
  "$PROFILE" >"$OUT_DIR/$log" 2>&1
browser_status=$?
"$BROWSER" --version >"$OUT_DIR/wasm-browser-version.txt" 2>&1
cat "$OUT_DIR/$log"
if ((browser_status != 0)); then
  exit "$browser_status"
fi
if [[ "$MODE" == "contention" || "$MODE" == "matrix" ]]; then
  if ! grep -q '"passed":true' "$OUT_DIR/$log"; then
    printf 'browser matrix or lock contention did not pass\n' >&2
    exit 1
  fi
elif ! grep -q '"title":"SANDBOX_API_DONE_PASS"' "$OUT_DIR/$log"; then
  printf 'browser scenarios did not report SANDBOX_API_DONE_PASS\n' >&2
  exit 1
fi
