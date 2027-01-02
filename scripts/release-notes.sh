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

notes="$(awk -v tag="$tag" '
  BEGIN {
    version = tag; sub(/^v/, "", version)
    base = version; sub(/-.*/, "", base)
  }
  /^## / {
    heading = $0; sub(/^## /, "", heading)
    split(heading, parts, " ")
    if (!exact && parts[1] == version) { exact = 1; found = 1; print; next }
    if (!exact && parts[1] == base) { found = 1; print; next }
    if (found) exit
  }
  found { print }
' "$changelog")"

if [ -z "$notes" ]; then
  exit 1
fi

printf '%s\n' "$notes"
