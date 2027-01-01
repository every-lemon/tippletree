# Repository artifacts

`tipple artifacts` writes a bundle of repository artifacts into one directory:
an architecture diagram, a report, a changelog section, PDF exports, and an
index page.

```sh
tipple artifacts
tipple artifacts --out dist/artifacts --version 0.1.0 --json
```

| Flag | Meaning |
| --- | --- |
| `--out <dir>` | target directory (default `dist/artifacts`) |
| `--from <ref>` | start the changelog range at a ref |
| `--version <version>` | version heading for the changelog |
| `--json` | emit the artifact list as JSON |

Artifacts written:

| File | Contents |
| --- | --- |
| `architecture.svg` | workspace crates as brand-styled cards |
| `architecture.md` | the same crates as a mermaid diagram |
| `report.md` | crates with file, line, and test counts plus the provider list |
| `changelog.md` | section generated from commits since the latest tag |
| `report.pdf`, `changelog.pdf` | the two markdown documents rendered as PDF |
| `index.html` | index page carrying the theme tokens as CSS custom properties |

See [commands.md](commands.md#tipple-artifacts) for the full flag list and
[changelog.md](commands.md#tipple-changelog) for the changelog generator.
