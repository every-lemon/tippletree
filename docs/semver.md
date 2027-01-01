# Public API diff and version bump

`tipple semver` compares the public API of the workspace crates between two git
refs and suggests a version bump. It reads `pub fn`, `pub struct`, `pub enum`,
`pub trait`, `pub const`, `pub static`, `pub type`, and `pub mod` items at both
refs with `git show`, with no network access.

```sh
tipple semver
tipple semver --base v0.1.0 --head HEAD --json
```

| Flag | Meaning |
| --- | --- |
| `--base <ref>` | base ref (default: the latest tag) |
| `--head <ref>` | head ref (default: `HEAD`) |
| `--json` | emit the report as JSON |

- An item present at the base but missing or changed at the head is breaking.
- An item that exists only at the head is additive.
- Files that alter no public item are counted as internal changes.

The suggested bump is major for breaking changes on 1.x and above, minor for
breaking changes on 0.x, minor for additive changes on 1.x and above, and patch
otherwise. Text output is a changelog-ready summary grouped into `### Breaking`
and `### Added`, headed by the suggested bump.
