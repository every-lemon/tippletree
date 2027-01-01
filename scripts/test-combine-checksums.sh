#!/usr/bin/env bash
# Fixture test for scripts/combine-checksums.sh, run in CI.
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
combine="$script_dir/combine-checksums.sh"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

fail() {
  echo "FAIL: $1" >&2
  exit 1
}

dist="$tmp/dist"
mkdir -p "$dist"
printf 'linux-bytes' > "$dist/tipple-linux-x86_64.tar.gz"
printf 'windows-bytes' > "$dist/tipple-windows-x86_64.zip"
hash_of() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  else
    shasum -a 256 "$1" | awk '{print $1}'
  fi
}
linux_hash="$(hash_of "$dist/tipple-linux-x86_64.tar.gz")"
windows_hash="$(hash_of "$dist/tipple-windows-x86_64.zip")"
printf '%s  %s\n' "$linux_hash" "tipple-linux-x86_64.tar.gz" > "$dist/tipple-linux-x86_64.tar.gz.sha256"
printf '%s  %s\r\n' "$windows_hash" "tipple-windows-x86_64.zip" > "$dist/tipple-windows-x86_64.zip.sha256"

out="$("$combine" "$dist")"
case "$out" in *"combined 2 checksum files"*) ;; *) fail "unexpected output: $out" ;; esac
[ -f "$dist/SHA256SUMS" ] || fail "SHA256SUMS not written"
if grep -q $'\r' "$dist/SHA256SUMS"; then
  fail "SHA256SUMS still contains CR characters"
fi
[ "$(wc -l < "$dist/SHA256SUMS")" -eq 2 ] || fail "expected 2 lines in SHA256SUMS"
grep -q "tipple-windows-x86_64.zip$" "$dist/SHA256SUMS" || fail "windows entry missing"
if command -v sha256sum >/dev/null 2>&1; then
  ( cd "$dist" && sha256sum -c SHA256SUMS ) || fail "sha256sum -c rejected SHA256SUMS"
else
  ( cd "$dist" && shasum -a 256 -c SHA256SUMS ) || fail "shasum -c rejected SHA256SUMS"
fi

empty="$tmp/empty"
mkdir -p "$empty"
if "$combine" "$empty" >/dev/null 2>&1; then
  fail "empty directory should fail"
fi

echo "combine-checksums fixtures passed"
