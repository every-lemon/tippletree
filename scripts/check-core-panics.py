#!/usr/bin/env python3
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CRATES = [
    "part/core",
    "part/config",
    "part/provider",
    "part/loop",
    "part/tools",
    "part/session",
    "part/sandbox",
    "part/server",
    "part/updater",
    "part/term",
    "part/tui",
    "part/cli",
    "part/jobs",
    "part/safeguard",
]
PANIC_PATTERN = re.compile(
    r"(\.unwrap\(\)|\.expect\(|panic!|unreachable!|todo!|unimplemented!)"
)
ALLOWED = [
    re.compile(r"\.(lock|read|write)\(\)\s*\.unwrap\(\)"),
    re.compile(r'\.expect\("(?:anchor|snippet|tag) regex"\)'),
    re.compile(r'\.expect\("hmac accepts any key length"\)'),
]


def is_allowed(line: str) -> bool:
    return any(pattern.search(line) for pattern in ALLOWED)


def main() -> int:
    failures = []
    for crate in CRATES:
        for path in sorted((ROOT / crate).rglob("*.rs")):
            relative = path.relative_to(ROOT)
            if "tests" in relative.parts:
                continue
            previous = ""
            for number, line in enumerate(path.read_text().splitlines(), start=1):
                if "#[cfg(test)]" in line:
                    break
                context = f"{previous.strip()} {line.strip()}"
                if (
                    PANIC_PATTERN.search(line)
                    and not is_allowed(line)
                    and not is_allowed(context)
                ):
                    failures.append(f"{relative}:{number}:{line.strip()}")
                previous = line
    if failures:
        print("Unjustified panic-capable calls in production code:")
        for failure in failures:
            print(f"  {failure}")
        return 1
    print("Core hardening check passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
