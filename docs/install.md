# Installing TippleTree

TippleTree ships as a single Linux x86_64 binary named `tipple`, also
installed as `tt`.

## Install script

```sh
curl -fsSL https://raw.githubusercontent.com/every-lemon/tippletree/main/scripts/install.sh | sh
```

The script downloads the latest release archive
(`tipple-linux-x86_64.tar.gz`), checks it against the published SHA256 file,
installs `tipple` into `~/.local/bin`, and links `tt` beside it.

Options:

```sh
sh scripts/install.sh --prefix /usr/local/bin
sh scripts/install.sh --version v0.0.1
```

The script is idempotent: running it again replaces the installed binary
and refreshes the `tt` symlink. It also generates man pages with
`tipple man --dir` into `~/.local/share/man/man1` (override with
`MANDIR=/some/path`), so `man tipple` and `man tipple-run` work after install.

## Manual install

1. Download `tipple-linux-x86_64.tar.gz` and its `.sha256` file from the
   GitHub Releases page.
2. Verify the archive:

   ```sh
   sha256sum -c tipple-linux-x86_64.tar.gz.sha256
   ```

3. Extract `tipple`, `LICENSE`, and `README.md`, then move `tipple` onto your
   `PATH` and optionally link `ln -s tipple tt`.

## Updating

```sh
tipple update --check          # report the latest version without installing
tipple update                  # download, verify, stage, replace, and verify
```

The updater fetches the latest GitHub release, compares semver against the
running binary, checks the archive checksum before touching anything, stages
the extracted binary under the state directory (`update/`), and swaps it in
atomically with a backup that is restored if the new binary fails its
verification pass.

## Portable mode

If a directory named `tippletree-data` exists next to the `tipple` binary,
TippleTree runs in portable mode: config and state live inside that folder
(`tippletree-data/config.toml`, `tippletree-data/state/`) instead of
`~/.config` and `~/.local/state`. This is useful for USB sticks or
self-contained project installs.

```sh
mkdir -p /opt/tipple/tippletree-data
cp tipple /opt/tipple/tipple
/opt/tipple/tipple --version
```

## Paths

| Location | Default |
| --- | --- |
| Config file | `~/.config/tippletree/config.toml` (or `$XDG_CONFIG_HOME/tippletree/config.toml`) |
| Session store | `~/.local/state/tippletree/sessions/` (or `$XDG_STATE_HOME/...`) |
| Update staging | `~/.local/state/tippletree/update/` |
| TUI preferences | `~/.config/tippletree/tui.toml` |
| Portable root | `tippletree-data/` beside the binary |

Run `tipple config` to print the resolved path and defaults for your machine.

## First steps

```sh
tipple auth set anthropic <key>   # store a provider key in config
tipple models                     # list the model catalog
tipple run "explain this repo"    # one-shot agent run
tipple run --demo "hello"         # offline demo mode, no API key (or TIPPLETREE_DEMO=1)
tipple                            # interactive TUI
```
