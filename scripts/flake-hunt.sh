#!/usr/bin/env bash
# Repeat a test invocation to surface intermittent failures.
# Usage: scripts/flake-hunt.sh [rounds] -- <command...>
set -uo pipefail

rounds="${1:-5}"
shift || true
if [ "${1:-}" = "--" ]; then
  shift
fi
if [ "$#" -eq 0 ]; then
  echo "usage: scripts/flake-hunt.sh [rounds] -- <command...>" >&2
  exit 2
fi

for round in $(seq 1 "$rounds"); do
  echo "[flake-hunt] round $round/$rounds: $*" >&2
  if ! "$@"; then
    echo "[flake-hunt] round $round failed: $*" >&2
    exit 1
  fi
done

echo "[flake-hunt] $rounds round(s) passed: $*" >&2
