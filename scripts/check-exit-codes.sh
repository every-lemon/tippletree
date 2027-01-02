#!/usr/bin/env bash
# Survey every top-level tipple command with an unknown flag and report any
# command that does not exit 2 (bad usage). Commands that pass arguments
# through to a child process are listed as expected exceptions.
# Usage: scripts/check-exit-codes.sh [path-to-tipple-binary]
set -uo pipefail

BIN=${1:-target/debug/tipple}
if [ ! -x "$BIN" ]; then
  echo "check-exit-codes: no tipple binary at $BIN (build it first or pass a path)" >&2
  exit 2
fi

PASSTHROUGH=" git env remote test watch "

home=$(mktemp -d)
work=$(mktemp -d)
trap 'rm -rf "$home" "$work"' EXIT

help_output=$(HOME="$home" "$BIN" --help 2>&1)
help_status=$?
if [ "$help_status" -ne 0 ]; then
  echo "check-exit-codes: '$BIN --help' exited $help_status" >&2
  printf '%s\n' "$help_output" | head -1 >&2
  exit 2
fi

mapfile -t commands < <(printf '%s\n' "$help_output" | awk '/^Commands:/{flag=1;next} flag&&/^  [a-z]/{print $1}')

if [ "${#commands[@]}" -eq 0 ]; then
  echo "check-exit-codes: no commands found in the '$BIN --help' listing" >&2
  exit 2
fi

failures=0
checked=0
for command in "${commands[@]}"; do
  case "$PASSTHROUGH" in
    *" $command "*) continue ;;
  esac
  checked=$((checked + 1))
  output=$(cd "$work" && HOME="$home" timeout 20 "$BIN" "$command" --definitely-not-a-flag 2>&1)
  code=$?
  if [ "$code" -ne 2 ]; then
    failures=$((failures + 1))
    printf 'exit %s (want 2): %s :: %s\n' "$code" "$command" "$(printf '%s' "$output" | head -1)"
  fi
done

if [ "$checked" -eq 0 ]; then
  echo "check-exit-codes: every command was skipped as passthrough, nothing was surveyed" >&2
  exit 2
fi

printf 'checked %s commands, %s mismatches\n' "$checked" "$failures"
[ "$failures" -eq 0 ]
