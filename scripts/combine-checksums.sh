#!/usr/bin/env bash
# Combine per-asset .sha256 files into <dir>/SHA256SUMS with LF line endings.
#
# Usage: scripts/combine-checksums.sh <dir>
set -euo pipefail

dir="${1:-}"
if [ -z "$dir" ] || [ ! -d "$dir" ]; then
  echo "usage: $0 <dir>" >&2
  exit 2
fi

out="$dir/SHA256SUMS"
tmp="$out.tmp"
: > "$tmp"
found=0
for file in "$dir"/*.sha256; do
  [ -e "$file" ] || continue
  found=$((found + 1))
  awk '{ sub(/\r$/, ""); print }' "$file" >> "$tmp"
done

if [ "$found" -eq 0 ]; then
  rm -f "$tmp"
  echo "combine-checksums: no .sha256 files in $dir" >&2
  exit 1
fi

mv "$tmp" "$out"
echo "combined $found checksum files into $out"
