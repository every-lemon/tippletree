#!/usr/bin/env bash
# Fixture test for scripts/install.sh, run in CI.
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
installer="$script_dir/install.sh"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

archive_name="tipple-linux-x86_64.tar.gz"
fixtures="$tmp/fixtures"
shim="$tmp/shim"
mkdir -p "$fixtures" "$shim"

cat > "$shim/curl" <<'SHIM'
#!/bin/sh
out=""
url=""
while [ $# -gt 0 ]; do
  case "$1" in
    -o) out="$2"; shift 2 ;;
    -*) shift ;;
    *) url="$1"; shift ;;
  esac
done
name="${url##*/}"
cp "${FIXTURE_DIR}/${name}" "${out}"
SHIM
chmod +x "$shim/curl"

fail() {
  echo "FAIL: $1" >&2
  exit 1
}

write_checksum() {
  (
    cd "$fixtures"
    if command -v sha256sum >/dev/null 2>&1; then
      sha256sum "$archive_name" > "$archive_name.sha256"
    else
      shasum -a 256 "$archive_name" > "$archive_name.sha256"
    fi
  )
}

run_install() {
  local prefix="$1"
  shift
  PATH="$shim:$PATH" \
    FIXTURE_DIR="$fixtures" \
    TIPPLETREE_ARCHIVE="$archive_name" \
    MANDIR="$tmp/man" \
    sh "$installer" --version v0.0.1 --prefix "$prefix" "$@"
}

stage="$tmp/stage"
mkdir -p "$stage/man" "$stage/completions"
cat > "$stage/tipple" <<'BIN'
#!/bin/sh
if [ "$1" = "--version" ]; then
  echo "tipple 0.0.1"
  exit 0
fi
exit 0
BIN
chmod +x "$stage/tipple"
echo "license" > "$stage/LICENSE"
echo "readme" > "$stage/README.md"
echo "log" > "$stage/CHANGELOG.md"
echo ".TH TIPPLE 1" > "$stage/man/tipple.1"
echo "complete -W tipple tt" > "$stage/completions/tipple.bash"

tar -czf "$fixtures/$archive_name" -C "$stage" tipple LICENSE README.md CHANGELOG.md man completions
write_checksum

prefix="$tmp/prefix"
if ! out="$(run_install "$prefix" 2>&1)"; then
  fail "valid install failed: $out"
fi
[ -x "$prefix/tipple" ] || fail "tipple binary not installed"
[ -L "$prefix/tt" ] || fail "tt symlink not created"
[ "$(readlink "$prefix/tt")" = "tipple" ] || fail "tt symlink target wrong"
[ -f "$tmp/man/tipple.1" ] || fail "man page not installed"
case "$out" in *"Installed tipple and tt"*) ;; *) fail "missing install message: $out" ;; esac

comp_fixtures="$tmp/comp-prefix"
comp_dir="$tmp/completions"
if ! out="$(run_install "$comp_fixtures" --completions "$comp_dir" 2>&1)"; then
  fail "install with completions failed: $out"
fi
[ -f "$comp_dir/tipple.bash" ] || fail "completion not copied into --completions dir"
case "$out" in *"Installed shell completions into"*) ;; *) fail "missing completions message: $out" ;; esac

link_stage="$tmp/link-stage"
mkdir -p "$link_stage/man"
ln -s /etc/hostname "$link_stage/tipple"
echo "license" > "$link_stage/LICENSE"
echo "readme" > "$link_stage/README.md"
echo "log" > "$link_stage/CHANGELOG.md"
echo ".TH TIPPLE 1" > "$link_stage/man/tipple.1"
tar -czf "$fixtures/$archive_name" -C "$link_stage" tipple LICENSE README.md CHANGELOG.md man
write_checksum
link_prefix="$tmp/link-prefix"
if out="$(run_install "$link_prefix" 2>&1)"; then
  fail "symlink archive installed: $out"
fi
case "$out" in *"regular tipple binary"*) ;; *) fail "unexpected symlink error: $out" ;; esac
[ ! -e "$link_prefix/tipple" ] || fail "prefix touched on symlink archive"

tar -czf "$fixtures/$archive_name" -C "$stage" tipple LICENSE README.md CHANGELOG.md man completions
echo "0000000000000000000000000000000000000000000000000000000000000000  $archive_name" > "$fixtures/$archive_name.sha256"
mismatch_prefix="$tmp/mismatch-prefix"
if out="$(run_install "$mismatch_prefix" 2>&1)"; then
  fail "checksum mismatch installed: $out"
fi
case "$out" in *"checksum verification failed"*) ;; *) fail "unexpected checksum error: $out" ;; esac
[ ! -e "$mismatch_prefix/tipple" ] || fail "prefix touched on checksum mismatch"

echo "install.sh fixtures passed"
