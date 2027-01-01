#!/usr/bin/env bash
# End-to-end smoke test for a clean checkout: builds the CLI and exercises the
# commands that work without network access, failing on any non-zero exit.
# Usage: scripts/smoke.sh
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CARGO_CMD="${CARGO_CMD:-cargo}"
TARGET_DIR="${CARGO_TARGET_DIR:-$REPO_ROOT/target}"
BIN="$TARGET_DIR/debug/tipple"

step() {
  printf '\n== %s\n' "$1"
}

fail() {
  printf 'smoke: FAIL: %s\n' "$1" >&2
  exit 1
}

run() {
  local label="$1"
  shift
  step "$label: $*"
  if ! "$@" >"$LOG" 2>&1; then
    sed 's/^/  | /' "$LOG" >&2
    fail "$label exited non-zero"
  fi
  cat "$LOG"
}

expect_contains() {
  local label="$1"
  local needle="$2"
  grep -q -- "$needle" "$LOG" || fail "$label output did not contain: $needle"
}

step "build tipple-cli"
( cd "$REPO_ROOT" && $CARGO_CMD build -p tipple-cli ) || fail "cargo build -p tipple-cli failed"
[ -x "$BIN" ] || fail "binary not found at $BIN"

TMP="$(mktemp -d "${TMPDIR:-/tmp}/tipple-smoke-XXXXXX")"
export HOME="$TMP/home"
export XDG_CONFIG_HOME="$HOME/.config"
export XDG_STATE_HOME="$HOME/.local/state"
export TIPPLETREE_OFFLINE=1
mkdir -p "$HOME"
LOG="$TMP/step.log"
trap 'rm -rf "$TMP"' EXIT

run "version" "$BIN" --version
expect_contains "version" "tippletree"

PROJECT="$TMP/project"
run "init" "$BIN" init "$PROJECT"
[ -d "$PROJECT/.tippletree" ] || fail "init did not create .tippletree"

cd "$PROJECT"

run "config validate" "$BIN" config validate

run "sessions list" "$BIN" sessions list
expect_contains "sessions list" "sessions"

run "docs check" "$BIN" docs check --dir "$REPO_ROOT/docs"

run "man list" "$BIN" man --list
expect_contains "man list" "sessions"

MAN_DIR="$TMP/man"
run "man pages" "$BIN" man --dir "$MAN_DIR"
[ -n "$(ls -A "$MAN_DIR" 2>/dev/null)" ] || fail "man --dir wrote no pages"

run "man run" "$BIN" man run
expect_contains "man run" "tipple run"

for SHELL_NAME in bash zsh fish powershell elvish; do
  run "completions $SHELL_NAME" "$BIN" completions "$SHELL_NAME"
  [ -s "$LOG" ] || fail "completions $SHELL_NAME wrote nothing"
done

run "doctor" "$BIN" doctor

step "smoke test passed"
printf 'All smoke checks passed. Binary: %s\n' "$BIN"
