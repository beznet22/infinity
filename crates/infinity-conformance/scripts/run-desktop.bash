#!/usr/bin/env bash
# Run the native conformance scenarios on the desktop host.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../../.." && pwd)"
OUT_DIR="$REPO_ROOT/.kimchi/docs/conformance-runs"
mkdir -p "$OUT_DIR"
cd "$REPO_ROOT"
cargo run -p infinity-conformance | tee "$OUT_DIR/desktop-run.log"
if grep -q '"passed": false' "$OUT_DIR/desktop-run.log"; then
  exit 1
fi
