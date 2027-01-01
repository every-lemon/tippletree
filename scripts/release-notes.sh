#!/usr/bin/env bash
# Print the CHANGELOG.md section for a release tag.
#
# Usage: scripts/release-notes.sh <tag> [changelog]
#
# Prints the "## <version>" section, heading included, and exits 0 when the
# changelog has one. Exits 1 with no output when it does not, so a caller can
# fall back to generated notes. Exits 2 when the tag argument is missing.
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
  BEGIN { version = tag; sub(/^v/, "", version) }
  /^## / {
    heading = $0; sub(/^## /, "", heading)
    split(heading, parts, " ")
    if (parts[1] == version) { found = 1; print; next }
    if (found) exit
  }
  found { print }
' "$changelog")"

if [ -z "$notes" ]; then
  exit 1
fi

printf '%s\n' "$notes"
