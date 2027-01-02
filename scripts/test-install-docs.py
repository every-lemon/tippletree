#!/usr/bin/env python3
"""Check the published install instructions against the release workflow.

Every asset the release workflow builds must be named in docs/install.md and
README.md, no document may point at an archive the workflow does not build,
and scripts/install.sh may only download archives the workflow produces.
"""

import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent


def read(path: str) -> str:
    return (ROOT / path).read_text(encoding="utf-8")


failures: list[str] = []

release = read(".github/workflows/release.yml")
installer_script = read("scripts/install.sh")
iss = read("packaging/windows/tipple.iss")
docs = {
    "README.md": read("README.md"),
    "docs/install.md": read("docs/install.md"),
    "docs/release.md": read("docs/release.md"),
    "docs/compatibility.md": read("docs/compatibility.md"),
}

archives = set(re.findall(r"archive:\s*(\S+\.(?:tar\.gz|zip))", release))
installer_base = re.search(r"^\s*OutputBaseFilename=(.+)$", iss, flags=re.M)
installer = f"{installer_base.group(1).strip()}.exe" if installer_base else None

built = set(archives)
if installer:
    built.add(installer)
else:
    failures.append("packaging/windows/tipple.iss: OutputBaseFilename not found")

for label, pattern in (
    ("deb package target", r"tipple_\$\{[a-z_]+\}_\$\{[a-z_]+\}\.deb"),
    ("rpm package target", r"tipple-\$\{[a-z_]+\}\.\$\{[a-z_]+\}\.rpm"),
    ("release upload", r"gh release upload"),
):
    if not re.search(pattern, release):
        failures.append(f"release.yml: missing the {label} (`{pattern}`)")

for name in sorted(built):
    for doc_name in ("README.md", "docs/install.md"):
        if name not in docs[doc_name]:
            failures.append(f"{doc_name}: missing release asset `{name}`")

for marker in ("SHA256SUMS", ".deb", ".rpm"):
    for doc_name in ("README.md", "docs/install.md"):
        if marker not in docs[doc_name]:
            failures.append(f"{doc_name}: missing `{marker}`")

for name in sorted(set(re.findall(r"tipple-[a-z0-9-]+\.tar\.gz", installer_script))):
    if name not in archives:
        failures.append(
            f"scripts/install.sh: downloads `{name}`, which release.yml does not build"
        )

pattern = re.compile(r"tipple-(?:linux|macos|windows)-[A-Za-z0-9_.-]+\.(?:tar\.gz|zip|exe)")
for doc_name, text in docs.items():
    for name in sorted(set(pattern.findall(text))):
        if name not in built:
            failures.append(
                f"{doc_name}: names `{name}`, which release.yml does not build"
            )

brand = {
    "packaging/nfpm.yaml": read("packaging/nfpm.yaml"),
    "packaging/windows/tipple.iss": iss,
    "scripts/install.sh": installer_script,
}
for path, text in brand.items():
    for stale in ("every-lemon", "TippleTree", "Every Lemon"):
        if stale in text:
            failures.append(f"{path}: still mentions `{stale}`")

for path, needles in (
    ("packaging/nfpm.yaml", ("name: tipple", "homepage: https://github.com/tipplelabs/tippleagent", "dst: /usr/bin/tipple")),
    ("packaging/windows/tipple.iss", ('AppName "Tipple"', 'AppExe "tipple.exe"', "AppPublisher \"Tipple Labs\"")),
    ("scripts/install.sh", ('REPO="tipplelabs/tippleagent"', 'install -m 0755 "${WORK}/tipple" "${PREFIX}/tipple"', 'ln -sf tipple "${PREFIX}/tt"')),
):
    for needle in needles:
        if needle not in brand[path]:
            failures.append(f"{path}: missing `{needle}`")

if failures:
    for failure in failures:
        print(f"install docs: {failure}", file=sys.stderr)
    raise SystemExit(1)

print(f"install docs match the release assets ({len(built)} assets)")
