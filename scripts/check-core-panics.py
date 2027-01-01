#!/usr/bin/env python3
import re
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PANIC_PATTERN = re.compile(
    r"(\.unwrap\(\)|\.expect\(|panic!|unreachable!|todo!|unimplemented!)"
)
ALLOWED = [
    re.compile(r"\.(lock|read|write)\(\)\s*\.unwrap\(\)"),
    re.compile(r'\.expect\("(?:anchor|snippet|tag) regex"\)'),
    re.compile(r'\.expect\("hmac accepts any key length"\)'),
]
TEST_MODULE = re.compile(r"^(?:pub(?:\(crate\))? )?mod tests\b")


def workspace_crates() -> list[str]:
    manifest = tomllib.loads((ROOT / "Cargo.toml").read_text())
    return list(manifest["workspace"]["members"])


def production_lines(lines: list[str]) -> list[tuple[int, str]]:
    for index, line in enumerate(lines):
        if line.strip() != "#[cfg(test)]":
            continue
        following = index + 1
        while following < len(lines) and not lines[following].strip():
            following += 1
        if following < len(lines) and TEST_MODULE.match(lines[following].strip()):
            return list(enumerate(lines[:index], start=1))
    return list(enumerate(lines, start=1))


def is_allowed(line: str) -> bool:
    return any(pattern.search(line) for pattern in ALLOWED)


def main() -> int:
    failures = []
    for crate in workspace_crates():
        for path in sorted((ROOT / crate).rglob("*.rs")):
            relative = path.relative_to(ROOT)
            if "tests" in relative.parts:
                continue
            previous = ""
            for number, line in production_lines(path.read_text().splitlines()):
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
