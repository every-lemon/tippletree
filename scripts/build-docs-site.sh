#!/usr/bin/env bash
# Build the static documentation site from docs/ into site/ (or the given dir).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT="${1:-$ROOT/site}"

if [ -z "${TIPPLE:-}" ] || [ ! -x "${TIPPLE:-}" ]; then
  cargo build --manifest-path "$ROOT/Cargo.toml" -p tipple-cli --bin tipple
  TIPPLE="${CARGO_TARGET_DIR:-$ROOT/target}/debug/tipple"
fi

"$TIPPLE" docs site --dir "$ROOT/docs" --out "$OUT"
echo
echo "Serve it locally with:"
echo "  python3 -m http.server --directory ${OUT#"$ROOT"/} 8000"
