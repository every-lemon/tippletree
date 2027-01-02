#!/usr/bin/env bash
# Fixture test for the release and CI workflows, run in CI.
#
# Covers two release invariants that are easy to break while editing YAML:
#   1. a tag with a suffix (v0.0.1-beta.1) publishes as a GitHub prerelease, so
#      it never becomes the latest release the stable updater channel reads;
#   2. the cross-compile legs stay off pull requests.
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(dirname "$script_dir")"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

fail() {
  echo "FAIL: $1" >&2
  exit 1
}

python3 - "$root" "$tmp" <<'PY'
import pathlib
import re
import sys

root = pathlib.Path(sys.argv[1])
tmp = pathlib.Path(sys.argv[2])


def job_if(workflow, job):
    lines = workflow.splitlines()
    start = None
    for index, line in enumerate(lines):
        if line.rstrip() == f"  {job}:":
            start = index
            break
    if start is None:
        raise SystemExit(f"FAIL: no `{job}` job in the workflow")
    for line in lines[start + 1 :]:
        if line.strip() and not line.startswith("    "):
            break
        stripped = line.strip()
        if stripped.startswith("if:"):
            return stripped[len("if:") :].strip()
    return None


ci = (root / ".github/workflows/ci.yml").read_text()
for job in ("cross", "cross-nightly"):
    condition = job_if(ci, job)
    if condition is None:
        raise SystemExit(f"FAIL: the `{job}` job has no condition")
    excludes_prs = (
        "!= 'pull_request'" in condition
        or "== 'push'" in condition
        or ("== 'schedule'" in condition and "== 'workflow_dispatch'" in condition)
    )
    if not excludes_prs:
        raise SystemExit(f"FAIL: the `{job}` job runs on pull requests: {condition}")

# Two jobs that write the same rust-cache key fight over one entry, so every
# job must key its cache differently.
job = None
keys = {}
for line in ci.splitlines():
    if line.startswith("  ") and not line.startswith("   ") and line.rstrip().endswith(":"):
        job = line.strip().rstrip(":")
    stripped = line.strip()
    if stripped.startswith("key:") and "hashFiles" in stripped:
        expression = stripped[len("key:") :].strip()
        previous = keys.get(expression)
        if previous and previous != job:
            raise SystemExit(
                f"FAIL: `{previous}` and `{job}` share the cache key {expression}"
            )
        keys[expression] = job

release = (root / ".github/workflows/release.yml").read_text()

# The combined checksum file is signed keylessly with Sigstore and the bundle
# is uploaded beside it, so a downloader can verify provenance.
if "id-token: write" not in release:
    raise SystemExit("FAIL: the release workflow lacks id-token: write for Sigstore OIDC")
if "sigstore/cosign-installer" not in release:
    raise SystemExit("FAIL: the release workflow does not install cosign")
if "cosign sign-blob --yes --bundle dist/SHA256SUMS.sigstore dist/SHA256SUMS" not in release:
    raise SystemExit("FAIL: the release workflow does not sign SHA256SUMS")
if 'dist/SHA256SUMS.sigstore' not in release.split("gh release upload", 1)[-1]:
    raise SystemExit("FAIL: the release workflow does not upload SHA256SUMS.sigstore")

# The package file names keep the manifest version: GitHub rewrites "~" in
# release asset names, which leaves the checksum files pointing at a name that
# is not in the release. Only the nfpm metadata carries the "~" version.
if 'NFPM_VERSION="$pkg_version"' not in release:
    raise SystemExit("FAIL: the packages job does not pass the nfpm version")
names = re.findall(r'--target "([^"]+)"', release) + re.findall(
    r'sha256sum "([^"]+)"', release
)
for name in names:
    if "~" in name or "pkg_version" in name:
        raise SystemExit(f"FAIL: a package file name uses the nfpm version: {name}")

# The release carries the Homebrew formula and Scoop manifest the publish job
# generates from the uploaded checksums; both must be rebuilt and uploaded.
for generator in ("scripts/homebrew-formula.sh", "scripts/scoop-manifest.sh"):
    if generator not in release:
        raise SystemExit(f"FAIL: the release workflow does not run {generator}")
upload = re.search(r"gh release upload[^\n]*", release)
if upload is None:
    raise SystemExit("FAIL: the release workflow has no upload step")
for entry in ("package-managers/tipple.rb", "package-managers/tipple.json"):
    if entry not in upload.group(0):
        raise SystemExit(f"FAIL: the release upload omits {entry}")
marker = "      - name: Publish GitHub release"
index = release.find(marker)
if index < 0:
    raise SystemExit("FAIL: the release workflow has no publish step")
block = release[index:]
run_at = block.index("run: |")
body = []
for line in block[run_at:].splitlines()[1:]:
    if line.strip() and not line.startswith("          "):
        break
    body.append(line[10:] if line.startswith("          ") else "")
(tmp / "publish.sh").write_text("\n".join(body) + "\n")
PY

mkdir -p "$tmp/bin" "$tmp/dist"
cat > "$tmp/bin/gh" <<'STUB'
#!/usr/bin/env bash
echo "gh $*" >> "$GH_LOG"
if [ "$1" = "release" ] && [ "$2" = "view" ]; then
  exit 1
fi
exit 0
STUB
chmod +x "$tmp/bin/gh"
: > "$tmp/dist/tipple-linux-x86_64.tar.gz"

run_publish() {
  tag="$1"
  notes="$2"
  log="$tmp/gh-${tag}.log"
  : > "$log"
  if [ "$notes" = "with" ]; then
    printf '## %s\n' "$tag" > "$tmp/notes.md"
  else
    rm -f "$tmp/notes.md"
  fi
  ( cd "$tmp" && PATH="$tmp/bin:$PATH" GH_LOG="$log" GITHUB_REF_NAME="$tag" bash publish.sh >/dev/null )
  cat "$log"
}

beta_log="$(run_publish v0.0.1-beta.1 with)"
case "$beta_log" in
  *"gh release create v0.0.1-beta.1"*--prerelease*) ;;
  *) fail "a suffixed tag did not publish as a prerelease: $beta_log" ;;
esac

beta_generated_log="$(run_publish v0.0.1-beta.2 without)"
case "$beta_generated_log" in
  *"gh release create v0.0.1-beta.2"*--generate-notes*--prerelease*) ;;
  *) fail "the generated-notes path dropped --prerelease: $beta_generated_log" ;;
esac

stable_log="$(run_publish v0.0.1 with)"
case "$stable_log" in
  *--prerelease*) fail "a plain tag was published as a prerelease: $stable_log" ;;
  *) ;;
esac

echo "release workflow: suffixed tags publish as prereleases, plain tags do not; cross legs skip pull requests; package names keep the manifest version; signed checksums uploaded"
