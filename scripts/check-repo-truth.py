#!/usr/bin/env python3
"""Check that the CLI reference and the workflows still match the tree.

Fails when a `Command` variant in part/cli/src/lib.rs has no entry in
docs/reference/cli.md, or when a workflow calls a scripts/ path that does not
exist.
"""
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CLI_SOURCE = ROOT / "part/cli/src/lib.rs"
CLI_DOCS = ROOT / "docs/reference/cli.md"
WORKFLOWS = ROOT / ".github/workflows"

COMMAND_ENUM = re.compile(r"pub enum Command \{(.*?)\n\}", re.S)
VARIANT = re.compile(r"^    ([A-Z][A-Za-z0-9]*)\(", re.M)
SCRIPT_PATH = re.compile(r"scripts/[A-Za-z0-9_./-]+")


def normalize(text: str) -> str:
    return re.sub(r"[^a-z0-9]", "", text.lower())


def undocumented_commands() -> list[str]:
    source = CLI_SOURCE.read_text()
    block = COMMAND_ENUM.search(source)
    if block is None:
        raise SystemExit("check-repo-truth: no `pub enum Command` in part/cli/src/lib.rs")
    docs = normalize(CLI_DOCS.read_text())
    missing = []
    for variant in VARIANT.findall(block.group(1)):
        cli_name = normalize(variant)
        if cli_name and cli_name not in docs:
            kebab = re.sub(r"(?<!^)(?=[A-Z])", "-", variant).lower()
            missing.append(f"{kebab} ({variant})")
    return missing


def missing_workflow_scripts() -> list[str]:
    missing = []
    for workflow in sorted(WORKFLOWS.glob("*.yml")):
        for path in sorted(set(SCRIPT_PATH.findall(workflow.read_text()))):
            if path.rstrip(".,") and not (ROOT / path.rstrip(".,")).exists():
                missing.append(f"{workflow.relative_to(ROOT)}: {path}")
    return missing


def main() -> int:
    commands = undocumented_commands()
    scripts = missing_workflow_scripts()
    if commands:
        print("commands missing from docs/reference/cli.md:", file=sys.stderr)
        for command in commands:
            print(f"  {command}", file=sys.stderr)
    if scripts:
        print("workflow steps that call a missing script:", file=sys.stderr)
        for script in scripts:
            print(f"  {script}", file=sys.stderr)
    if commands or scripts:
        return 1
    print("repo truth check passed: every command is documented and every workflow script exists")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
