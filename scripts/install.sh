#!/usr/bin/env sh
set -eu

REPO="every-lemon/tippletree"
PREFIX="${HOME}/.local/bin"
VERSION=""
ARCHIVE="tipple-linux-x86_64.tar.gz"

usage() {
  cat <<'EOF'
Install TippleTree from GitHub releases.

Usage: install.sh [--prefix DIR] [--version TAG]

Options:
  --prefix DIR     Install directory (default: ~/.local/bin)
  --version TAG    Release tag to install, e.g. v0.0.1 (default: latest)
  -h, --help       Show this help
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

need() {
  command -v "$1" >/dev/null 2>&1 || { echo "install.sh: missing required tool: $1" >&2; exit 1; }
}

need curl
need tar
need sha256sum
need install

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
(
  cd "$WORK"
  sha256sum -c "${ARCHIVE}.sha256" >/dev/null
)

if ! tar -xzf "${WORK}/${ARCHIVE}" -C "$WORK" tipple 2>/dev/null; then
  tar -xzf "${WORK}/${ARCHIVE}" -C "$WORK"
fi

if [ ! -f "${WORK}/tipple" ]; then
  echo "install.sh: archive did not contain a tipple binary" >&2
  exit 1
fi

install -d "$PREFIX"
install -m 0755 "${WORK}/tipple" "${PREFIX}/tipple"
ln -sf tipple "${PREFIX}/tt"

echo "Installed tipple and tt into ${PREFIX}"

MANDIR="${MANDIR:-${HOME}/.local/share/man/man1}"
if "${PREFIX}/tipple" man --dir "$MANDIR" >/dev/null 2>&1; then
  echo "Installed man pages into ${MANDIR}"
fi

case ":${PATH}:" in
  *":${PREFIX}:"*) ;;
  *) echo "Note: ${PREFIX} is not on your PATH; add it to use \`tipple\` directly." ;;
esac

"${PREFIX}/tipple" --version
