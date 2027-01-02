#!/usr/bin/env bash
# Fixture test for scripts/check-release-version.sh, run in CI.
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
check="$script_dir/check-release-version.sh"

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

workspace="$tmp/workspace.toml"
cat > "$workspace" <<'EOF'
[workspace]
members = ["part/core"]

[workspace.package]
version = "0.2.0"
edition = "2021"

[package]
version = "9.9.9"
EOF

package="$tmp/package.toml"
cat > "$package" <<'EOF'
[package]
name = "demo"
version = "1.4.0"
EOF

member="$tmp/member.toml"
cat > "$member" <<'EOF'
[package]
name = "core"
version.workspace = true
EOF

out="$(expect_exit 0 "$check" v0.2.0 "$workspace")"
case "$out" in *"release version 0.2.0 matches"*) ;; *) fail "unexpected success output: $out" ;; esac

out="$(expect_exit 0 "$check" 0.2.0 "$workspace")"
case "$out" in *"matches"*) ;; *) fail "bare version tag should match: $out" ;; esac

out="$(expect_exit 1 "$check" v0.3.0 "$workspace")"
case "$out" in *"tag v0.3.0 does not match manifest version 0.2.0"*) ;; *) fail "unexpected mismatch output: $out" ;; esac

expect_exit 0 "$check" v1.4.0 "$package" > /dev/null
expect_exit 1 "$check" v1.4.1 "$package" > /dev/null

beta="$tmp/beta.toml"
cat > "$beta" <<'EOF'
[workspace.package]
version = "0.0.1-beta.1"
EOF

out="$(expect_exit 0 "$check" v0.0.1-beta.1 "$beta")"
case "$out" in *"release version 0.0.1-beta.1 matches"*) ;; *) fail "unexpected prerelease output: $out" ;; esac
expect_exit 1 "$check" v0.0.1 "$beta" > /dev/null
expect_exit 1 "$check" v0.0.1-beta.2 "$beta" > /dev/null

expect_exit 2 "$check" v0.2.0 "$member" > /dev/null
expect_exit 2 "$check" v0.2.0 "$tmp/missing.toml" > /dev/null
expect_exit 2 "$check" > /dev/null

echo "check-release-version: all cases passed"
