#!/usr/bin/env bash
# Print the CHANGELOG.md section for a release tag.
#
# Usage: scripts/release-notes.sh <tag> [changelog]
#
# Prints the "## <version>" section, heading included, and exits 0 when the
# changelog has one. A prerelease tag such as v0.0.1-beta.1 falls back to the
# base "## 0.0.1" section when no exact prerelease heading exists. Exits 1 with
# no output when it does not, so a caller can fall back to generated notes.
# Exits 2 when the tag argument is missing.
set -euo pipefail

tag="${1:-}"
changelog="${2:-CHANGELOG.md}"

if [ -z "$tag" ]; then
  echo "usage: $0 <tag> [changelog]" >&2
  exit 2
fi

if [ ! -f "$changelog" ]; then
  exit 1
fi

section() {
  awk -v want="$1" '
    /^## / {
      heading = $0
      sub(/^## /, "", heading)
      split(heading, parts, " ")
      printing = (parts[1] == want)
    }
    printing { print }
  ' "$changelog"
}

version="${tag#v}"
base="${version%%-*}"
notes="$(section "$version")"
if [ -z "$notes" ] && [ "$base" != "$version" ]; then
  notes="$(section "$base")"
fi

if [ -z "$notes" ]; then
  exit 1
fi

printf '%s\n' "$notes"
