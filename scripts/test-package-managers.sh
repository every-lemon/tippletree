#!/usr/bin/env bash
# Fixture test for the Homebrew formula and Scoop manifest generators, run in
# CI: the release workflow feeds them the published archives and checksums, so
# a missing checksum or a wrong URL has to fail here rather than in a release.
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

fail() {
  echo "FAIL: $1" >&2
  exit 1
}

dist="$tmp/dist"
mkdir -p "$dist"
write_checksum() {
  printf '%s  %s\n' "$2" "$1" > "$dist/$1.sha256"
}
write_checksum tipple-macos-universal.tar.gz aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111
write_checksum tipple-linux-x86_64.tar.gz bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222
write_checksum tipple-linux-aarch64.tar.gz cccc3333cccc3333cccc3333cccc3333cccc3333cccc3333cccc3333cccc3333
write_checksum tipple-windows-x86_64.zip dddd4444dddd4444dddd4444dddd4444dddd4444dddd4444dddd4444dddd4444
write_checksum tipple-windows-aarch64.zip eeee5555eeee5555eeee5555eeee5555eeee5555eeee5555eeee5555eeee5555

tag="v0.0.1-beta.2"
formula="$tmp/out/tipple.rb"
manifest="$tmp/out/tipple.json"

bash "$script_dir/homebrew-formula.sh" "$tag" "$dist" "$formula" >/dev/null
bash "$script_dir/scoop-manifest.sh" "$tag" "$dist" "$manifest" >/dev/null

grep -q 'class Tipple < Formula' "$formula" || fail "formula class missing"
grep -q 'version "0.0.1-beta.2"' "$formula" || fail "formula version is not the tag without v"
grep -q 'releases/download/v0.0.1-beta.2/tipple-macos-universal.tar.gz' "$formula" || fail "macOS url missing"
grep -q 'releases/download/v0.0.1-beta.2/tipple-linux-x86_64.tar.gz' "$formula" || fail "linux x86_64 url missing"
grep -q 'releases/download/v0.0.1-beta.2/tipple-linux-aarch64.tar.gz' "$formula" || fail "linux aarch64 url missing"
grep -q 'aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111' "$formula" || fail "macOS checksum missing"
grep -q 'bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222' "$formula" || fail "linux x86_64 checksum missing"
grep -q 'cccc3333cccc3333cccc3333cccc3333cccc3333cccc3333cccc3333cccc3333' "$formula" || fail "linux aarch64 checksum missing"
grep -q 'bin.install "tipple"' "$formula" || fail "formula does not install the binary"

python3 - "$manifest" "$tag" <<'PY'
import json
import sys

manifest = json.load(open(sys.argv[1]))
tag = sys.argv[2]
if manifest["version"] != tag.lstrip("v"):
    raise SystemExit(f"FAIL: manifest version is {manifest['version']}")
for arch, archive, digest in (
    ("64bit", "tipple-windows-x86_64.zip", "dddd4444dddd4444dddd4444dddd4444dddd4444dddd4444dddd4444dddd4444"),
    ("arm64", "tipple-windows-aarch64.zip", "eeee5555eeee5555eeee5555eeee5555eeee5555eeee5555eeee5555eeee5555"),
):
    entry = manifest["architecture"][arch]
    if not entry["url"].endswith(f"releases/download/{tag}/{archive}"):
        raise SystemExit(f"FAIL: {arch} url is {entry['url']}")
    if entry["hash"] != digest:
        raise SystemExit(f"FAIL: {arch} hash is {entry['hash']}")
if manifest["bin"] != "tipple.exe":
    raise SystemExit(f"FAIL: manifest bin is {manifest['bin']}")
PY

rm -f "$dist/tipple-windows-aarch64.zip.sha256"
if bash "$script_dir/scoop-manifest.sh" "$tag" "$dist" "$tmp/missing.json" >/dev/null 2>&1; then
  fail "a missing Windows checksum did not fail the manifest generator"
fi

rm -f "$dist/tipple-macos-universal.tar.gz.sha256"
if bash "$script_dir/homebrew-formula.sh" "$tag" "$dist" "$tmp/missing.rb" >/dev/null 2>&1; then
  fail "a missing macOS checksum did not fail the formula generator"
fi

echo "package managers: the Homebrew formula and Scoop manifest point at the release archives with their published checksums"
