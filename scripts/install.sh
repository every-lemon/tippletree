#!/usr/bin/env sh
set -eu

REPO="every-lemon/tippletree"
PREFIX="${HOME}/.local/bin"
VERSION=""
COMPLETIONS_DIR=""

detect_archive() {
  os="$(uname -s)"
  arch="$(uname -m)"
  case "$os" in
    Linux) platform="linux" ;;
    Darwin) platform="macos" ;;
    *)
      echo "install.sh: unsupported operating system: $os (Windows users: download tipple-windows-x86_64.zip, see docs/install.md)" >&2
      exit 1
      ;;
  esac
  case "$arch" in
    x86_64|amd64) arch="x86_64" ;;
    aarch64|arm64) arch="aarch64" ;;
    *)
      echo "install.sh: unsupported architecture: $arch" >&2
      exit 1
      ;;
  esac
  printf 'tipple-%s-%s.tar.gz' "$platform" "$arch"
}

ARCHIVE="${TIPPLETREE_ARCHIVE:-$(detect_archive)}"

usage() {
  cat <<'EOF'
Install TippleTree from GitHub releases.

Usage: install.sh [--prefix DIR] [--version TAG] [--completions DIR]

Options:
  --prefix DIR        Install directory (default: ~/.local/bin)
  --version TAG       Release tag to install, e.g. v0.0.1 (default: latest)
  --completions DIR   Copy the shell completions from the archive into DIR
  -h, --help          Show this help

The archive is picked from uname: tipple-linux-x86_64, tipple-linux-aarch64,
tipple-macos-x86_64, or tipple-macos-aarch64. Set TIPPLETREE_ARCHIVE to override.
EOF
}

while [ $# -gt 0 ]; do
  case "$1" in
    --prefix)
      [ $# -ge 2 ] || { echo "install.sh: --prefix needs a directory" >&2; exit 2; }
      PREFIX="$2"
      shift 2
      ;;
    --prefix=*)
      PREFIX="${1#*=}"
      shift
      ;;
    --version)
      [ $# -ge 2 ] || { echo "install.sh: --version needs a tag" >&2; exit 2; }
      VERSION="$2"
      shift 2
      ;;
    --version=*)
      VERSION="${1#*=}"
      shift
      ;;
    --completions)
      [ $# -ge 2 ] || { echo "install.sh: --completions needs a directory" >&2; exit 2; }
      COMPLETIONS_DIR="$2"
      shift 2
      ;;
    --completions=*)
      COMPLETIONS_DIR="${1#*=}"
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "install.sh: unknown argument: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

if [ "$PREFIX" != "/" ]; then
  PREFIX="${PREFIX%/}"
fi

need() {
  command -v "$1" >/dev/null 2>&1 || { echo "install.sh: missing required tool: $1" >&2; exit 1; }
}

need curl
need tar
need install
need mktemp
need uname
if ! command -v sha256sum >/dev/null 2>&1 && ! command -v shasum >/dev/null 2>&1; then
  echo "install.sh: missing required tool: sha256sum (or shasum)" >&2
  exit 1
fi

if ! install -d "$PREFIX" 2>/dev/null; then
  echo "install.sh: cannot create install directory: ${PREFIX}" >&2
  exit 1
fi
if [ ! -w "$PREFIX" ]; then
  echo "install.sh: install directory is not writable: ${PREFIX}" >&2
  exit 1
fi

if [ -z "$VERSION" ]; then
  VERSION="$(curl -fsSL "https://api.github.com/repos/${REPO}/releases/latest" \
    | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' \
    | head -n 1)"
  if [ -z "$VERSION" ]; then
    echo "install.sh: could not determine the latest release" >&2
    exit 1
  fi
fi

case "$VERSION" in
  v*) TAG="$VERSION" ;;
  *) TAG="v$VERSION" ;;
esac

BASE="https://github.com/${REPO}/releases/download/${TAG}"
WORK="$(mktemp -d)"
cleanup() { rm -rf "$WORK"; }
trap cleanup EXIT HUP INT TERM

echo "Downloading ${ARCHIVE} (${TAG})..."
curl -fsSL "${BASE}/${ARCHIVE}" -o "${WORK}/${ARCHIVE}"
curl -fsSL "${BASE}/${ARCHIVE}.sha256" -o "${WORK}/${ARCHIVE}.sha256"

echo "Verifying SHA256..."
if ! (
  cd "$WORK"
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum -c "${ARCHIVE}.sha256" >/dev/null 2>&1
  else
    shasum -a 256 -c "${ARCHIVE}.sha256" >/dev/null 2>&1
  fi
); then
  echo "install.sh: checksum verification failed for ${ARCHIVE}; refusing to install" >&2
  exit 1
fi

tar -xzf "${WORK}/${ARCHIVE}" -C "$WORK"

if [ -L "${WORK}/tipple" ] || [ ! -f "${WORK}/tipple" ]; then
  echo "install.sh: archive did not contain a regular tipple binary" >&2
  exit 1
fi

install -d "$PREFIX"
install -m 0755 "${WORK}/tipple" "${PREFIX}/tipple"
ln -sf tipple "${PREFIX}/tt"

echo "Installed tipple and tt into ${PREFIX}"

MANDIR="${MANDIR:-${HOME}/.local/share/man/man1}"
if [ -d "${WORK}/man" ] && ls "${WORK}"/man/*.1 >/dev/null 2>&1; then
  install -d "$MANDIR"
  install -m 0644 "${WORK}"/man/*.1 "$MANDIR"
  echo "Installed man pages into ${MANDIR}"
elif "${PREFIX}/tipple" man --dir "$MANDIR" >/dev/null 2>&1; then
  echo "Installed man pages into ${MANDIR}"
fi

if [ -n "$COMPLETIONS_DIR" ]; then
  if [ -d "${WORK}/completions" ]; then
    install -d "$COMPLETIONS_DIR"
    install -m 0644 "${WORK}"/completions/* "$COMPLETIONS_DIR"
    echo "Installed shell completions into ${COMPLETIONS_DIR}"
  else
    echo "install.sh: ${ARCHIVE} has no completions to install" >&2
  fi
fi

case ":${PATH}:" in
  *":${PREFIX}:"*) ;;
  *) echo "Note: ${PREFIX} is not on your PATH; add it to use \`tipple\` directly." ;;
esac

"${PREFIX}/tipple" --version
