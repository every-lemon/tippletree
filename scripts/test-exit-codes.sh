#!/usr/bin/env bash
# Fixture test for scripts/check-exit-codes.sh, run in CI.
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
survey="$script_dir/check-exit-codes.sh"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

fail() {
  echo "FAIL: $1" >&2
  exit 1
}

expect_exit() {
  want="$1"
  shift
  set +e
  out="$("$@" 2>&1)"
  code=$?
  set -e
  [ "$code" -eq "$want" ] || fail "expected exit $want, got $code: $out"
  printf '%s' "$out"
}

stub="$tmp/tipple"
cat > "$stub" <<'SHIM'
#!/usr/bin/env bash
mode="${STUB_MODE:-ok}"
if [ "${1:-}" = "--help" ]; then
  case "$mode" in
    help-fails)
      echo "boom while printing help" >&2
      exit 3
      ;;
    no-commands)
      echo "Usage: tipple [options]"
      exit 0
      ;;
    *)
      echo "Usage: tipple [options]"
      echo
      echo "Commands:"
      echo "  alpha    first command"
      echo "  beta     second command"
      exit 0
      ;;
  esac
fi
case "$mode" in
  mismatched)
    exit 0
    ;;
  *)
    echo "error: unknown flag" >&2
    exit 2
    ;;
esac
SHIM
chmod +x "$stub"

out="$(STUB_MODE=ok expect_exit 0 "$survey" "$stub")"
case "$out" in
  *"checked 2 commands, 0 mismatches"*) ;;
  *) fail "expected both commands surveyed clean: $out" ;;
esac

out="$(STUB_MODE=mismatched expect_exit 1 "$survey" "$stub")"
case "$out" in
  *"checked 2 commands, 2 mismatches"*) ;;
  *) fail "expected two mismatches reported: $out" ;;
esac

out="$(STUB_MODE=help-fails expect_exit 2 "$survey" "$stub")"
case "$out" in
  *"exited 3"*) ;;
  *) fail "a failing --help must be reported: $out" ;;
esac

out="$(STUB_MODE=no-commands expect_exit 2 "$survey" "$stub")"
case "$out" in
  *"no commands found"*) ;;
  *) fail "an empty command listing must not pass: $out" ;;
esac

echo "check-exit-codes fixtures passed"
