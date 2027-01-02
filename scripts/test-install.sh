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
fail_on_http=""
while [ $# -gt 0 ]; do
  case "$1" in
    -o) out="$2"; shift 2 ;;
    -f*) fail_on_http=1; shift ;;
    -*) shift ;;
    *) url="$1"; shift ;;
  esac
done
name="${url##*/}"
if [ "$name" = "latest" ]; then
  if [ -n "${NO_STABLE:-}" ] && [ -n "$fail_on_http" ]; then
    exit 22
  fi
  echo '{"tag_name":"v0.0.1"}'
  exit 0
fi
case "$name" in
  releases\?*)
    if [ -n "${NO_STABLE:-}" ]; then
      echo '[{"tag_name":"v0.0.1-beta.1","prerelease":true,"draft":false}]'
    else
      echo '[{"tag_name":"v0.0.1","prerelease":false,"draft":false}]'
    fi
    exit 0
    ;;
esac
cp "${FIXTURE_DIR}/${name}" "${out}"
SHIM
chmod +x "$shim/curl"

fail() {
  echo "FAIL: $1" >&2
  exit 1
}

write_checksum() {
  name="${1:-$archive_name}"
  (
    cd "$fixtures"
    if command -v sha256sum >/dev/null 2>&1; then
      sha256sum "$name" > "$name.sha256"
    else
      shasum -a 256 "$name" > "$name.sha256"
    fi
  )
}

run_install() {
  local prefix="$1"
  PATH="$shim:$PATH" \
    FIXTURE_DIR="$fixtures" \
    TIPPLETREE_ARCHIVE="$archive_name" \
    MANDIR="$tmp/man" \
    sh "$installer" --version v0.0.1 --prefix "$prefix"
}

stage="$tmp/stage"
mkdir -p "$stage/man"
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

tar -czf "$fixtures/$archive_name" -C "$stage" tipple LICENSE README.md CHANGELOG.md man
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

musl_shim="$tmp/musl-shim"
mkdir -p "$musl_shim"
cat > "$musl_shim/ldd" <<'SHIM'
#!/bin/sh
echo "musl libc (x86_64)"
SHIM
cat > "$musl_shim/uname" <<'SHIM'
#!/bin/sh
case "$1" in
  -s) echo Linux ;;
  -m) echo x86_64 ;;
  *) /usr/bin/uname "$@" ;;
esac
SHIM
chmod +x "$musl_shim/ldd" "$musl_shim/uname"
musl_archive="tipple-linux-x86_64-musl.tar.gz"
cp "$fixtures/$archive_name" "$fixtures/$musl_archive"
write_checksum "$musl_archive"
musl_prefix="$tmp/musl-prefix"
if ! out="$(PATH="$musl_shim:$shim:$PATH" FIXTURE_DIR="$fixtures" MANDIR="$tmp/musl-man" sh "$installer" --prefix "$musl_prefix" 2>&1)"; then
  fail "musl install failed: $out"
fi
case "$out" in *"Downloading ${musl_archive}"*) ;; *) fail "musl archive not selected: $out" ;; esac
[ -x "$musl_prefix/tipple" ] || fail "musl tipple binary not installed"

macos_shim="$tmp/macos-shim"
mkdir -p "$macos_shim"
cat > "$macos_shim/uname" <<'SHIM'
#!/bin/sh
case "$1" in
  -s) echo Darwin ;;
  -m) echo arm64 ;;
  *) /usr/bin/uname "$@" ;;
esac
SHIM
chmod +x "$macos_shim/uname"
macos_archive="tipple-macos-universal.tar.gz"
cp "$fixtures/$archive_name" "$fixtures/$macos_archive"
write_checksum "$macos_archive"
macos_prefix="$tmp/macos-prefix"
if ! out="$(PATH="$macos_shim:$shim:$PATH" FIXTURE_DIR="$fixtures" MANDIR="$tmp/macos-man" sh "$installer" --prefix "$macos_prefix" 2>&1)"; then
  fail "macos install failed: $out"
fi
case "$out" in *"Downloading ${macos_archive}"*) ;; *) fail "universal macos archive not selected: $out" ;; esac
[ -x "$macos_prefix/tipple" ] || fail "macos tipple binary not installed"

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

tar -czf "$fixtures/$archive_name" -C "$stage" tipple LICENSE README.md CHANGELOG.md man
echo "0000000000000000000000000000000000000000000000000000000000000000  $archive_name" > "$fixtures/$archive_name.sha256"
mismatch_prefix="$tmp/mismatch-prefix"
if out="$(run_install "$mismatch_prefix" 2>&1)"; then
  fail "checksum mismatch installed: $out"
fi
case "$out" in *"checksum verification failed"*) ;; *) fail "unexpected checksum error: $out" ;; esac
[ ! -e "$mismatch_prefix/tipple" ] || fail "prefix touched on checksum mismatch"

tar -czf "$fixtures/$archive_name" -C "$stage" tipple LICENSE README.md CHANGELOG.md man
write_checksum

beta_prefix="$tmp/beta-prefix"
if ! out="$(NO_STABLE=1 PATH="$shim:$PATH" FIXTURE_DIR="$fixtures" TIPPLETREE_ARCHIVE="$archive_name" \
  MANDIR="$tmp/beta-man" sh "$installer" --prefix "$beta_prefix" 2>&1)"; then
  fail "install without a stable release failed: $out"
fi
case "$out" in
  *"newest prerelease"*"Downloading ${archive_name} (v0.0.1-beta.1)"*) ;;
  *) fail "prerelease fallback did not pick the beta tag: $out" ;;
esac
[ -x "$beta_prefix/tipple" ] || fail "prerelease tipple binary not installed"

windows_shim="$tmp/windows-shim"
mkdir -p "$windows_shim"
cat > "$windows_shim/uname" <<'SHIM'
#!/bin/sh
case "$1" in
  -s) echo MINGW64_NT ;;
  -m) echo x86_64 ;;
  *) /usr/bin/uname "$@" ;;
esac
SHIM
chmod +x "$windows_shim/uname"
if ! out="$(PATH="$windows_shim:$PATH" sh "$installer" --help 2>&1)"; then
  fail "--help failed on an unsupported platform: $out"
fi
case "$out" in
  *"Install Tipple from GitHub releases."*) ;;
  *) fail "--help did not print usage on an unsupported platform: $out" ;;
esac
case "$out" in
  *"unsupported operating system"*) fail "--help reported an unsupported platform instead of printing usage" ;;
  *) ;;
esac

echo "install.sh fixtures passed"
