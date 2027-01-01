# Safe mode

Safe mode is a strict, reversible hardening profile for working in untrusted
repositories. It turns off network access, blocks package installs, and keeps
every write inside the workspace, on top of the normal permission rules and
Safeguard.

## Enabling it

Any one of these enables safe mode; there is no way to turn it off from inside
a session:

| Source | How |
| --- | --- |
| CLI flag | `tipple --safe run "..."`, `tipple --safe`, `tipple --safe serve` (global flag, works before or after the subcommand) |
| Config | `[safe_mode] enabled = true`, or `tipple config set safe_mode.enabled true` |
| Environment | `TIPPLE_SAFE_MODE=1` (also `true`, `yes`, `on`) |
| Repository marker | a `.tippletree/safe-mode` file in the workspace or any ancestor directory |

The marker file is meant for checked-out repositories you do not trust: adding
an empty `.tippletree/safe-mode` makes every run in the repository (including
subdirectories) start in safe mode without touching global config.

Safe mode is enforced in the sandbox that every tool call resolves through,
and subagents inherit it from their parent.

## What it blocks

- **Network off.** `web_fetch`, `web_search`, `issue_*`, `issue_triage`,
  `pr_review`, `git_sync`, `git_pr`, `browser`, `docs_lookup`, `http_request`,
  `sql` (it can dial a remote database URL), `preview`, the package tools
  (`package_add`, `package_remove`), `toolchain_bootstrap`, and all `mcp__*`
  tools are denied. Shell commands that reach the network are
  denied as well: `curl`, `wget`, `nc`/`ncat`/`netcat`, `ssh`, `scp`, `sftp`,
  `rsync`, `ftp`, `telnet`, `socat`, `aria2c`, `http`/`https`, `ping`, `dig`,
  `nslookup`, `traceroute`, `nmap`, and `git clone`/`fetch`/`pull`/`push`/
  `ls-remote`/`submodule`/`remote`.
- **Installs blocked.** Package-manager installs are denied in shell commands:
  `npm`/`pnpm`/`bun` install/i/ci/add/update/exec/dlx/create, `yarn`
  install/add/up/dlx, `pip`/`pip3` install/download/wheel, `python -m pip`,
  `pipx`, `uv` pip/add/sync/tool/venv/lock/run, `poetry`/`pdm`/`hatch`/`pixi`
  add/install/update, `gem install`, `bundle install`, `composer
  install/require`, `cargo install/add/update/fetch/publish/login/search`,
  `go install/get/mod`, `apt`/`apt-get`/`yum`/`dnf`/`apk`/`zypper`/`pacman`/
  `brew`/`port` install/update/upgrade, `conda`/`mamba`, `nix`, `rustup`,
  `docker`/`podman` pull/run/build/push/login, and `make install`.
- **Confined writes.** File tools can only write inside the workspace: safe
  mode ignores `allow_path` exceptions for writes (reads are still allowed).
  Shell commands that redirect output or use write verbs (`cp`, `mv`, `rm`,
  `rmdir`, `chmod`, `chown`, `chgrp`, `ln`, `mkdir`, `touch`, `tee`,
  `truncate`, `dd`, `install`) with an absolute or `~` path outside the
  workspace are denied. `dd of=` targets are checked the same way.

Ordinary development commands such as `cargo build`, `cargo test`, `npm test`,
`git status`, `git add`, `git commit`, `ls`, and `python3 script.py` still run
under the normal permission rules.

The end-to-end test `part/cli/tests/safe_mode_e2e.rs` runs the binary in safe mode against a temp repo and checks that network commands, package installs, and out-of-workspace writes are refused with specific reasons while in-workspace writes, edits, and reads succeed.

## Limitations

Safe mode is a policy layer, not a kernel sandbox. The shell blocklists are
heuristics, so obfuscated commands (encoded payloads, unusual interpreters,
scripts that make network calls themselves) can evade the command checks. For
stronger isolation run TippleTree under an OS sandbox (Landlock/seccomp,
container, or a network-less VM). See [security.md](security.md).

## Related docs

- [Security](security.md)
- [Safeguard](safeguard.md)
- [Configuration](configuration.md)
- [Command reference](commands.md)
