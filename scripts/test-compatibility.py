#!/usr/bin/env python3
"""Check docs/compatibility.md against the tree it describes.

Fails when the documented OS archives, cross-compile targets, provider names,
or image protocol labels drift from the workflows and sources.
"""

import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent


def read(path: str) -> str:
    return (ROOT / path).read_text(encoding="utf-8")


def section(text: str, heading: str) -> str:
    marker = f"\n## {heading}\n"
    start = text.find(marker)
    if start < 0:
        raise SystemExit(f"docs/compatibility.md: missing section: {heading}")
    rest = text[start + len(marker) :]
    end = rest.find("\n## ")
    return rest if end < 0 else rest[:end]


def first_column(block: str) -> list[str]:
    rows = []
    for line in block.splitlines():
        line = line.strip()
        if not line.startswith("|"):
            continue
        cells = [cell.strip() for cell in line.strip("|").split("|")]
        if cells and cells[0] and not set(cells[0]) <= set("- :"):
            rows.append(cells[0])
    return rows


def table_ids(block: str) -> list[str]:
    return [cell.strip("`") for cell in first_column(block) if cell != "Target" and cell != "Provider"]


failures: list[str] = []


def check(name: str, expected: set[str], actual: set[str]) -> None:
    if expected == actual:
        return
    missing = sorted(expected - actual)
    extra = sorted(actual - expected)
    detail = []
    if missing:
        detail.append("missing: " + ", ".join(missing))
    if extra:
        detail.append("extra: " + ", ".join(extra))
    failures.append(f"{name}: " + "; ".join(detail))


docs = read("docs/compatibility.md")

release = read(".github/workflows/release.yml")
release_archives = set(re.findall(r"archive:\s*(\S+\.(?:tar\.gz|zip))", release))
doc_archives = set(re.findall(r"tipple-[a-z0-9_]+-[a-z0-9_]+(?:-[a-z0-9_]+)?\.(?:tar\.gz|zip)", section(docs, "Operating systems and architectures")))
check("OS archives vs release.yml", release_archives, doc_archives)

release_targets = set(re.findall(r"^\s*target:\s*(\S+)$", release, flags=re.M))
ci = read(".github/workflows/ci.yml")
cross_jobs = re.findall(r"target:\s*(\S+)", ci)
if not cross_jobs:
    failures.append("ci.yml: no cross targets found")
else:
    extra_targets = set(cross_jobs) - release_targets
    check("ci cross targets vs release.yml", set(cross_jobs), set(cross_jobs) - extra_targets)
    documented = section(docs, "Operating systems and architectures")
    for target in sorted(release_targets):
        if target == "x86_64-unknown-linux-gnu":
            continue
        if target not in cross_jobs:
            failures.append(f"ci.yml: release target {target} has no cross-compile check")
    for word in ("nightly", "push to main"):
        if word not in documented:
            failures.append(f"docs/compatibility.md: OS table does not say `{word}`")

registry = read("part/provider/src/registry.rs")
known = re.search(r"pub const KNOWN_PROVIDERS: &\[&str\] = &\[(.*?)\];", registry, flags=re.S)
if not known:
    raise SystemExit("part/provider/src/registry.rs: KNOWN_PROVIDERS not found")
known_providers = set(re.findall(r'"([a-z0-9]+)"', known.group(1)))
doc_providers = set(table_ids(section(docs, "Providers")))
check("provider table vs KNOWN_PROVIDERS", known_providers, doc_providers)

graphics = read("part/term/src/graphics.rs")
labels = set(re.findall(r'self\.\w+ => "([a-z]+)"', graphics)) | set(re.findall(r'Self::\w+ => "([a-z]+)"', graphics))
labels = {label for label in labels if label in {"kitty", "sixel", "off"}}
terminals = section(docs, "Terminals")
if len(labels) != 3:
    failures.append(f"part/term/src/graphics.rs: expected kitty/sixel/off labels, found {sorted(labels)}")
for label in sorted(labels):
    if f"`{label}`" not in terminals:
        failures.append(f"docs/compatibility.md: image protocol `{label}` not documented")
for var in ("TIPPLETREE_IMAGE_PROTOCOL", "TIPPLE_TREE_IMAGE_PROTOCOL"):
    if var not in graphics:
        failures.append(f"part/term/src/graphics.rs: {var} not read by the detector")
    if var not in terminals:
        failures.append(f"docs/compatibility.md: {var} not documented")

if failures:
    for failure in failures:
        print(f"compatibility: {failure}", file=sys.stderr)
    raise SystemExit(1)

print("compatibility matrix matches the tree")
