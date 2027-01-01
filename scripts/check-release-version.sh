#!/usr/bin/env bash
# Verify that a release tag matches the manifest version.
#
# Usage: scripts/check-release-version.sh <tag> [manifest]
#
# Compares the tag version (with or without a leading "v") against the
# version under [workspace.package], falling back to [package]. Exits 0 on a
# match, 1 on a mismatch, and 2 when the tag is missing or the manifest has no
# version.
set -euo pipefail

tag="${1:-}"
manifest="${2:-Cargo.toml}"

if [ -z "$tag" ]; then
  echo "usage: $0 <tag> [manifest]" >&2
  exit 2
fi

if [ ! -f "$manifest" ]; then
  echo "check-release-version: $manifest not found" >&2
  exit 2
fi

version="${tag#v}"
manifest_version="$(awk '
  /^\[/ { section = $0; gsub(/^\[|\]$/, "", section); next }
  {
    if (match($0, /^[[:space:]]*version[[:space:]]*=/)) {
      value = $0
      sub(/^[^"]*"/, "", value)
      sub(/".*$/, "", value)
      if (section == "workspace.package" && workspace == "") workspace = value
      if (section == "package" && package == "") package = value
    }
  }
  END { print (workspace != "" ? workspace : package) }
' "$manifest")"

if [ -z "$manifest_version" ]; then
  echo "check-release-version: no version in $manifest" >&2
  exit 2
fi

if [ "$manifest_version" != "$version" ]; then
  echo "check-release-version: tag $tag does not match manifest version $manifest_version in $manifest" >&2
  exit 1
fi

echo "release version $version matches $manifest"
