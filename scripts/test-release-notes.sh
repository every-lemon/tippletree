#!/usr/bin/env bash
# Fixture test for scripts/release-notes.sh, run in CI.
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
extractor="$script_dir/release-notes.sh"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

cat > "$tmp/CHANGELOG.md" <<'EOF'
# Changelog

## 0.2.0

Second release notes.

- second change

### CLI
- detail under a sub-heading

## 0.1.0

First release notes.

- first change
EOF

fail() {
  echo "FAIL: $1" >&2
  exit 1
}

extract() {
  "$extractor" "$1" "$tmp/CHANGELOG.md"
}

out="$(extract v0.2.0)"
case "$out" in *"## 0.2.0"*) ;; *) fail "v0.2.0 heading missing" ;; esac
case "$out" in *"Second release notes."*) ;; *) fail "v0.2.0 body missing" ;; esac
case "$out" in *"First release notes."*) fail "v0.2.0 leaked into the older section" ;; esac
case "$out" in *"### CLI"*) ;; *) fail "v0.2.0 dropped a sub-heading" ;; esac
case "$out" in *"# Changelog"*) fail "the document title leaked into a section" ;; esac

out="$(extract 0.1.0)"
case "$out" in *"First release notes."*) ;; *) fail "tag without a v prefix did not match" ;; esac
case "$out" in *"Second release notes."*) fail "0.1.0 leaked into the newer section" ;; esac

out="$(extract v0.2.0-beta.1)"
case "$out" in *"## 0.2.0"*) ;; *) fail "prerelease tag did not fall back to the base section" ;; esac
case "$out" in *"Second release notes."*) ;; *) fail "prerelease fallback lost the section body" ;; esac
case "$out" in *"First release notes."*) fail "prerelease fallback leaked into the older section" ;; esac

if out="$(extract v9.9.9)"; then
  fail "a missing version should exit nonzero"
fi
if [ -n "$out" ]; then
  fail "a missing version should print nothing"
fi

if "$extractor" >/dev/null 2>&1; then
  fail "a missing tag argument should exit nonzero"
fi

cat > "$tmp/ORDERED.md" <<'EOF'
# Changelog

## 0.3.0

Stable three.

## 0.3.0-beta.1

Beta one.

EOF

out="$("$extractor" v0.3.0-beta.1 "$tmp/ORDERED.md")"
case "$out" in *"## 0.3.0-beta.1"*) ;; *) fail "exact prerelease section was not preferred over the base section" ;; esac
case "$out" in *"Beta one."*) ;; *) fail "exact prerelease section body missing" ;; esac
case "$out" in *"Stable three."*) fail "the base section leaked into an exact prerelease match" ;; esac

echo "release-notes.sh: all checks passed"
