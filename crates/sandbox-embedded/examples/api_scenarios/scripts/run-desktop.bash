#!/usr/bin/env bash
# Execute all full-feature desktop scenarios, then prove disk persistence in a
# separate process against the same capability-scoped workspace.
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CRATE_DIR="$(cd "$SCRIPT_DIR/../../.." && pwd)"
REPO_ROOT="$(cd "$CRATE_DIR/../.." && pwd)"
OUT_DIR="$REPO_ROOT/.kimchi/docs/sandbox-embedded-runs"
mkdir -p "$OUT_DIR"
export CARGO_TARGET_DIR="$REPO_ROOT/target/api-scenarios-standalone"
WORKSPACE="$(mktemp -d "${TMPDIR:-/tmp}/sandbox-embedded-desktop.XXXXXX")"
trap 'rm -rf "$WORKSPACE"' EXIT

cd "$REPO_ROOT"

cargo run --manifest-path "$CRATE_DIR/examples/api_scenarios/Cargo.toml" -- \
  --workspace "$WORKSPACE" --phase prepare \
  >"$OUT_DIR/desktop-prepare.log" 2>&1
prepare_status=$?

cargo run --manifest-path "$CRATE_DIR/examples/api_scenarios/Cargo.toml" -- \
  --workspace "$WORKSPACE" --phase verify \
  >"$OUT_DIR/desktop-verify.log" 2>&1
verify_status=$?

printf '=== desktop prepare (exit %s) ===\n' "$prepare_status"
cat "$OUT_DIR/desktop-prepare.log"
printf '=== desktop restart verification (exit %s) ===\n' "$verify_status"
cat "$OUT_DIR/desktop-verify.log"

if ((prepare_status != 0 || verify_status != 0)); then
  exit 1
fi
