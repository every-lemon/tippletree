#!/usr/bin/env bash
# Write the Homebrew formula for a published release.
#
# Usage: scripts/homebrew-formula.sh <tag> <dist-dir> <output>
#
# <tag> is the release tag (v0.0.1-beta.2); <dist-dir> holds the .sha256 files
# the build jobs uploaded next to each archive, which is where the checksums
# come from. The formula points at the release archives: one universal build
# for macOS and one per Linux architecture.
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
    echo "homebrew-formula: missing ${file}" >&2
    exit 1
  fi
  awk 'NR == 1 { print $1 }' "$file"
}

macos="$(sha256_of tipple-macos-universal.tar.gz)"
linux_x86_64="$(sha256_of tipple-linux-x86_64.tar.gz)"
linux_aarch64="$(sha256_of tipple-linux-aarch64.tar.gz)"

mkdir -p "$(dirname "$out")"
cat > "$out" <<EOF
class Tipple < Formula
  desc "Terminal coding agent"
  homepage "https://github.com/tipplelabs/tippleagent"
  version "${version}"
  license "MIT"

  on_macos do
    url "${base}/tipple-macos-universal.tar.gz"
    sha256 "${macos}"
  end

  on_linux do
    if Hardware::CPU.intel?
      url "${base}/tipple-linux-x86_64.tar.gz"
      sha256 "${linux_x86_64}"
    else
      url "${base}/tipple-linux-aarch64.tar.gz"
      sha256 "${linux_aarch64}"
    end
  end

  def install
    bin.install "tipple"
    man1.install "man/tipple.1"
    bash_completion.install "completions/tipple.bash" => "tipple"
    zsh_completion.install "completions/_tipple" => "_tipple"
    fish_completion.install "completions/tipple.fish"
  end

  test do
    assert_match "tippletree", shell_output("#{bin}/tipple --version")
  end
end
EOF
echo "wrote ${out}"
