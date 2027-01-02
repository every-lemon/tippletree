#!/usr/bin/env bash
# Write the Scoop manifest for a published release.
#
# Usage: scripts/scoop-manifest.sh <tag> <dist-dir> <output>
#
# <tag> is the release tag (v0.0.1-beta.2); <dist-dir> holds the .sha256 files
# the build jobs uploaded next to each archive, which is where the hashes come
# from. The manifest points at the Windows archives for x86_64 and aarch64.
set -euo pipefail

tag="${1:-}"
dir="${2:-}"
out="${3:-}"
if [ -z "$tag" ] || [ -z "$dir" ] || [ -z "$out" ]; then
  echo "usage: $0 <tag> <dist-dir> <output>" >&2
  exit 2
fi

version="${tag#v}"
base="https://github.com/tipplelabs/tippleagent/releases/download/${tag}"

sha256_of() {
  local archive="$1"
  local file="${dir}/${archive}.sha256"
  if [ ! -f "$file" ]; then
    echo "scoop-manifest: missing ${file}" >&2
    exit 1
  fi
  awk 'NR == 1 { print $1 }' "$file"
}

x86_64="$(sha256_of tipple-windows-x86_64.zip)"
aarch64="$(sha256_of tipple-windows-aarch64.zip)"

mkdir -p "$(dirname "$out")"
cat > "$out" <<EOF
{
  "version": "${version}",
  "description": "Terminal coding agent",
  "homepage": "https://github.com/tipplelabs/tippleagent",
  "license": "MIT",
  "architecture": {
    "64bit": {
      "url": "${base}/tipple-windows-x86_64.zip",
      "hash": "${x86_64}"
    },
    "arm64": {
      "url": "${base}/tipple-windows-aarch64.zip",
      "hash": "${aarch64}"
    }
  },
  "bin": "tipple.exe",
  "checkver": {
    "github": "https://github.com/tipplelabs/tippleagent"
  },
  "autoupdate": {
    "architecture": {
      "64bit": {
        "url": "https://github.com/tipplelabs/tippleagent/releases/download/v\$version/tipple-windows-x86_64.zip"
      },
      "arm64": {
        "url": "https://github.com/tipplelabs/tippleagent/releases/download/v\$version/tipple-windows-aarch64.zip"
      }
    }
  }
}
EOF
echo "wrote ${out}"
