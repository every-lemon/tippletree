#!/usr/bin/env bash
# Fixture test for scripts/package-version.sh, run in CI.
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
script="$script_dir/package-version.sh"

fail() {
  echo "FAIL: $1" >&2
  exit 1
}

expect() {
  local input="$1" expected="$2" actual
  actual="$(bash "$script" "$input")"
  [ "$actual" = "$expected" ] || fail "package-version.sh $input printed '$actual', expected '$expected'"
}

expect "0.0.1" "0.0.1"
expect "v0.0.1" "0.0.1"
expect "0.0.1-beta.1" "0.0.1~beta.1"
expect "1.2.3-rc.1" "1.2.3~rc.1"
expect "0.0.1-beta-2" "0.0.1~beta~2"
expect "0.0.1+build.5" "0.0.1+build.5"

set +e
bash "$script" >/dev/null 2>&1
code=$?
set -e
[ "$code" -eq 2 ] || fail "a missing version exited $code, expected 2"

if command -v dpkg >/dev/null 2>&1; then
  beta="$(bash "$script" "0.0.1-beta.1")"
  dpkg --compare-versions "$beta" lt "0.0.1" \
    || fail "dpkg sorts $beta above the plain release 0.0.1"
  dpkg --compare-versions "$beta" lt "$(bash "$script" "0.0.1-beta.2")" \
    || fail "dpkg does not sort beta.1 below beta.2 once converted"
fi

echo "package version: prereleases sort below their release"
