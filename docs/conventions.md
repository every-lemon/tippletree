# Repository conventions discovery

`tipple conventions` scans a repository and proposes a conventions block for
`TIPPLE.md`, which TippleTree loads into every session. It runs as a dry run
by default and prints what it found.

```sh
tipple conventions            # print discovered conventions
tipple conventions --apply    # write them into TIPPLE.md for review
tipple conventions --json
```

## What is discovered

- **Languages and commands** from `Cargo.toml` (`cargo build`, `cargo test`,
  `cargo clippy`, `cargo fmt`, with `--workspace` for a workspace),
  `package.json` (`pnpm`/`yarn`/`bun`/`npm` scripts for `build`, `test`,
  `lint`, `typecheck`, `format`), Python projects (`pytest`, `ruff` when
  configured), `go.mod` (`go build`, `go test`, `go vet`, `gofmt`), and
  `Makefile` targets.
- **Config files** such as `rustfmt.toml`, `clippy.toml`, `.editorconfig`,
  `.prettierrc`, `.eslintrc`, `ruff.toml`, `tsconfig.json`, and lockfiles.
- **CI workflows** under `.github/workflows/`.
- **Commit style** from the last 30 commit subjects: Conventional Commits,
  `Added for ...`/`Changed for ...` subjects, or short imperative subjects.
  The detected style is written as a `commit subject:` line, which
  `tipple pr create` reads when generating commit messages.

## TIPPLE.md block

`--apply` writes a `## Repository conventions` section wrapped in markers:

```markdown
<!-- tippletree:conventions:start -->
Discovered by `tipple conventions`. Review and edit as needed.

- Languages: Rust
- Build: `cargo build --workspace`
- Test: `cargo test --workspace`
- Lint: `cargo clippy --workspace --all-targets`
- Format: `cargo fmt --workspace -- --check`
- commit subject: Added for <3-5 word thing>
<!-- tippletree:conventions:end -->
```

Re-running `--apply` replaces only the marked block and leaves the rest of
`TIPPLE.md` untouched, so edits made outside the markers are preserved.
