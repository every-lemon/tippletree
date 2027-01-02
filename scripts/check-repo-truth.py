#!/usr/bin/env python3
"""Check that the CLI reference, the docs and the workflows match the tree.

Fails when a `Command` variant in part/cli/src/lib.rs has no entry in
docs/reference/cli.md, when docs/ shows a `tipple <subcommand>` example for a
command the CLI does not have, when a doc page has an unclosed code fence,
when a Markdown link to a repo path does not resolve, when a workflow repeats a
key in the same mapping (the last one silently wins), or when a workflow calls
a scripts/ path that does not exist.
"""
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CLI_SOURCE = ROOT / "part/cli/src/lib.rs"
CLI_DOCS = ROOT / "docs/reference/cli.md"
DOCS = ROOT / "docs"
WORKFLOWS = ROOT / ".github/workflows"

COMMAND_ENUM = re.compile(r"pub enum Command \{(.*?)\n\}", re.S)
VARIANT = re.compile(r"^    ([A-Z][A-Za-z0-9]*)\b", re.M)
SCRIPT_PATH = re.compile(r"scripts/[A-Za-z0-9_./-]+")
INVOCATION = re.compile(r"tipple\s+([a-z][a-z0-9-]*)")
MARKDOWN_LINK = re.compile(r"\[[^\]]*\]\(([^)\s]+)")
GITHUB_URL = re.compile(r"github(?:usercontent)?\.com/([A-Za-z0-9_.-]+)/([A-Za-z0-9_.-]+)")
FORMER_OWNERS = ("every-lemon", "TippleTree")
HEADING = re.compile(r"^#{1,6}\s+(.*)$")
ANCHOR_CACHE: dict[Path, set[str]] = {}


def normalize(text: str) -> str:
    return re.sub(r"[^a-z0-9]", "", text.lower())


def kebab(name: str) -> str:
    return re.sub(r"(?<!^)(?=[A-Z])", "-", name).lower()


def command_variants() -> list[str]:
    block = COMMAND_ENUM.search(CLI_SOURCE.read_text())
    if block is None:
        raise SystemExit("check-repo-truth: no `pub enum Command` in part/cli/src/lib.rs")
    return VARIANT.findall(block.group(1))


def undocumented_commands() -> list[str]:
    docs = normalize(CLI_DOCS.read_text())
    missing = []
    for variant in command_variants():
        cli_name = normalize(variant)
        if cli_name and cli_name not in docs:
            missing.append(f"{kebab(variant)} ({variant})")
    return missing


def doc_invocations() -> list[str]:
    """Command names used after `tipple` in code blocks and inline code."""
    known = {kebab(variant) for variant in command_variants()}
    unknown = []
    for page in sorted(DOCS.glob("**/*.md")):
        in_fence = False
        for number, line in enumerate(page.read_text().splitlines(), start=1):
            stripped = line.strip()
            if stripped.startswith("```"):
                in_fence = not in_fence
                continue
            snippets = [stripped[2:] if stripped.startswith("$ ") else stripped] if in_fence else []
            if not in_fence:
                snippets = [span.strip() for span in re.findall(r"`([^`]+)`", line)]
            for snippet in snippets:
                match = INVOCATION.match(snippet)
                if match and match.group(1) not in known:
                    where = f"{page.relative_to(ROOT)}:{number}"
                    unknown.append(f"{where}: tipple {match.group(1)}")
    return unknown


def page_files() -> list[Path]:
    return sorted(DOCS.glob("**/*.md")) + [ROOT / "README.md"]


def anchor_slug(text: str) -> str:
    slug = re.sub(r"[^\w\s-]", "", text.strip().lower())
    return slug.replace(" ", "-")


def page_anchors(page: Path) -> set[str]:
    if page not in ANCHOR_CACHE:
        anchors = set()
        in_fence = False
        for line in page.read_text().splitlines():
            if line.strip().startswith("```"):
                in_fence = not in_fence
                continue
            match = None if in_fence else HEADING.match(line)
            if match:
                anchors.add(anchor_slug(match.group(1)))
        ANCHOR_CACHE[page] = anchors
    return ANCHOR_CACHE[page]


def broken_links() -> list[str]:
    broken = []
    for page in page_files():
        if not page.exists():
            continue
        in_fence = False
        for number, line in enumerate(page.read_text().splitlines(), start=1):
            if line.strip().startswith("```"):
                in_fence = not in_fence
                continue
            if in_fence:
                continue
            for target in MARKDOWN_LINK.findall(line):
                if target.startswith(("http://", "https://", "mailto:")):
                    continue
                path, _, fragment = target.partition("#")
                if path.startswith("/"):
                    resolved = ROOT / path.lstrip("/")
                elif path:
                    resolved = page.parent / path
                else:
                    resolved = page
                if not resolved.exists():
                    broken.append(f"{page.relative_to(ROOT)}:{number}: {target}")
                    continue
                if fragment and resolved.suffix == ".md":
                    if anchor_slug(fragment) not in page_anchors(resolved):
                        broken.append(f"{page.relative_to(ROOT)}:{number}: {target}")
    return broken


def stale_repo_urls() -> list[str]:
    stale = []
    for page in page_files():
        if not page.exists():
            continue
        for number, line in enumerate(page.read_text().splitlines(), start=1):
            for owner, repo in GITHUB_URL.findall(line):
                if owner in FORMER_OWNERS:
                    stale.append(f"{page.relative_to(ROOT)}:{number}: {owner}/{repo}")
    return stale


def unbalanced_fences() -> list[str]:
    unbalanced = []
    for page in sorted(DOCS.glob("**/*.md")):
        fences = sum(1 for line in page.read_text().splitlines() if line.strip().startswith("```"))
        if fences % 2:
            unbalanced.append(f"{page.relative_to(ROOT)}: {fences} fence markers")
    return unbalanced


def duplicate_workflow_keys() -> list[str]:
    duplicates = []
    for workflow in sorted(WORKFLOWS.glob("*.yml")):
        seen: dict[int, set[str]] = {}
        block_indent: int | None = None
        for number, line in enumerate(workflow.read_text().splitlines(), start=1):
            stripped = line.strip()
            if not stripped or stripped.startswith("#"):
                continue
            indent = len(line) - len(line.lstrip())
            if block_indent is not None:
                if indent > block_indent:
                    continue
                block_indent = None
            if ":" not in stripped:
                continue
            if stripped.startswith("- "):
                for level in [level for level in seen if level >= indent]:
                    del seen[level]
                indent += 2
            else:
                for level in [level for level in seen if level > indent]:
                    del seen[level]
            key, _, value = stripped.lstrip("- ").partition(":")
            key = key.strip()
            keys = seen.setdefault(indent, set())
            if key in keys:
                duplicates.append(f"{workflow.relative_to(ROOT)}:{number}: duplicate key `{key}`")
            keys.add(key)
            if value.strip().startswith(("|", ">")):
                block_indent = indent
    return duplicates


def missing_workflow_scripts() -> list[str]:
    missing = []
    for workflow in sorted(WORKFLOWS.glob("*.yml")):
        for path in sorted(set(SCRIPT_PATH.findall(workflow.read_text()))):
            if path.rstrip(".,") and not (ROOT / path.rstrip(".,")).exists():
                missing.append(f"{workflow.relative_to(ROOT)}: {path}")
    return missing


def main() -> int:
    commands = undocumented_commands()
    invocations = doc_invocations()
    fences = unbalanced_fences()
    duplicates = duplicate_workflow_keys()
    stale = stale_repo_urls()
    links = broken_links()
    scripts = missing_workflow_scripts()
    if commands:
        print("commands missing from docs/reference/cli.md:", file=sys.stderr)
        for command in commands:
            print(f"  {command}", file=sys.stderr)
    if invocations:
        print("docs that run a command the CLI does not have:", file=sys.stderr)
        for invocation in invocations:
            print(f"  {invocation}", file=sys.stderr)
    if fences:
        print("doc pages with an unclosed code fence:", file=sys.stderr)
        for fence in fences:
            print(f"  {fence}", file=sys.stderr)
    if links:
        print("Markdown links that do not resolve:", file=sys.stderr)
        for link in links:
            print(f"  {link}", file=sys.stderr)
    if duplicates:
        print("workflow mappings with a repeated key:", file=sys.stderr)
        for duplicate in duplicates:
            print(f"  {duplicate}", file=sys.stderr)
    if stale:
        print("links that still point at a former repository owner:", file=sys.stderr)
        for link in stale:
            print(f"  {link}", file=sys.stderr)
    if scripts:
        print("workflow steps that call a missing script:", file=sys.stderr)
        for script in scripts:
            print(f"  {script}", file=sys.stderr)
    if commands or invocations or fences or links or duplicates or stale or scripts:
        return 1
    print(
        "repo truth check passed: every command is documented, every doc example runs a real "
        "command, every code fence is closed, every relative link and anchor resolves, and every "
        "workflow script exists"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
