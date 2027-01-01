# Smoke test

`scripts/smoke.sh` is a self-contained end-to-end check for a clean checkout.
It builds the CLI, then exercises the commands that work without network
access in a throwaway home directory, and fails loudly on any non-zero exit.

```sh
scripts/smoke.sh
```

## What it runs

1. `cargo build -p tipple-cli` (the target directory honours
   `CARGO_TARGET_DIR`; set `CARGO_CMD` to wrap the build, for example
   `CARGO_CMD="~/.capy/work/tt-build.sh cargo"`).
2. `tipple --version` and a check that the output names `tippletree`.
3. `tipple init <tmpdir>/project` in a temporary home, verifying that
   `.tippletree/` is created.
4. From inside the new project: `tipple config validate` and
   `tipple sessions list`.
5. From the repository docs: `tipple docs check --dir <repo>/docs`.
6. `tipple man --list`, `tipple man --dir <tmpdir>/man` (the directory must
   receive at least one page), and `tipple man run`.
7. `tipple completions <shell>` for bash, zsh, fish, powershell, and elvish,
   checking each run writes output.
8. `tipple doctor`.

## Isolation

The script redirects `HOME`, `XDG_CONFIG_HOME`, and `XDG_STATE_HOME` into a
temporary directory, sets `TIPPLETREE_OFFLINE=1`, and removes the directory on
exit, so it never reads or writes real user configuration, sessions, or state.

## Output

Every step prints its heading and command output. On failure it prints the
captured log with a `  | ` prefix and exits non-zero with
`smoke: FAIL: <step> ...`, so the script can be used as a pre-release gate on
a clean checkout.
