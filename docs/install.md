# Installing Tipple

Tipple ships as a single binary named `tipple`, also installed as `tt`.
Every release publishes one archive per target:

| Target | Archive | Binary |
| --- | --- | --- |
| Linux x86_64 | `tipple-linux-x86_64.tar.gz` | `tipple` |
| Linux aarch64 | `tipple-linux-aarch64.tar.gz` | `tipple` |
| Linux x86_64, musl libc (Alpine, static) | `tipple-linux-x86_64-musl.tar.gz` | `tipple` |
| macOS Intel and Apple silicon | `tipple-macos-universal.tar.gz` | `tipple` |
| Windows x86_64 | `tipple-windows-x86_64.zip` | `tipple.exe` |
| Windows aarch64 | `tipple-windows-aarch64.zip` | `tipple.exe` |

Each archive has a `.sha256` file beside it, and the release also carries a
combined `SHA256SUMS` signed keylessly with Sigstore (`SHA256SUMS.sigstore`).

Inside every archive:

| Path | Contents |
| --- | --- |
| `tipple` (`tipple.exe`) | the release binary |
| `LICENSE`, `README.md`, `CHANGELOG.md` | licence, overview, and release history |
| `docs/` | the full documentation set shipped with the source tree |
| `man/` | roff man pages for `tipple` and every subcommand |
| `completions/` | `tipple.bash`, `_tipple` (zsh), `tipple.fish`, `_tipple.ps1` (PowerShell), `tipple.elv` (elvish) |

## Install script

```sh
curl -fsSL https://raw.githubusercontent.com/tipplelabs/tippleagent/main/scripts/install.sh | sh
```

The script picks the archive for the machine it runs on from `uname`
(Linux x86_64/aarch64, or `tipple-macos-universal.tar.gz` on macOS, which runs
on both Intel and Apple silicon), checks it against the published SHA256 file, installs `tipple` into `~/.local/bin`, and links `tt` beside it. On a
musl libc Linux system (`ldd --version` reports musl, as on Alpine) it picks
`tipple-linux-x86_64-musl.tar.gz`, which is a static binary with no libc
dependency.

Options:

```sh
sh scripts/install.sh --prefix /usr/local/bin
sh scripts/install.sh --version v0.0.1
TIPPLETREE_ARCHIVE=tipple-linux-aarch64.tar.gz sh scripts/install.sh
```

The script is idempotent: running it again replaces the installed binary
and refreshes the `tt` symlink. It installs the man pages shipped in the
archive into `~/.local/share/man/man1` (override with `MANDIR=/some/path`),
falling back to `tipple man --dir` for archives that do not carry them, so
`man tipple` and `man tipple-run` work after install. Shell completions sit
in the archive's `completions/` folder; copy the file for your shell into
its completion directory. The script needs `curl`, `tar`, `mktemp`,
`sha256sum` (or `shasum`), and `install`.

## Manual install

1. Download the archive for your target and its `.sha256` file from the
   GitHub Releases page.
2. Verify the archive:

   ```sh
   sha256sum -c tipple-linux-x86_64.tar.gz.sha256
   ```

   macOS: the shipped archives are not notarised; clear the quarantine flag
   with `xattr -d com.apple.quarantine tipple` if Gatekeeper blocks the
   binary.

3. Optionally verify the combined checksums and their Sigstore signature:

   ```sh
   curl -fLO https://github.com/tipplelabs/tippleagent/releases/download/v0.0.1/SHA256SUMS
   curl -fLO https://github.com/tipplelabs/tippleagent/releases/download/v0.0.1/SHA256SUMS.sigstore
   cosign verify-blob SHA256SUMS \
     --bundle SHA256SUMS.sigstore \
     --certificate-identity-regexp '^https://github\.com/tipplelabs/tippleagent/\.github/workflows/release\.yml@refs/tags/v' \
     --certificate-oidc-issuer https://token.actions.githubusercontent.com
   sha256sum -c SHA256SUMS
   ```

   This proves `SHA256SUMS` came from the release workflow for this repository
   and was not rewritten after signing; `cosign` is only needed for this
   optional provenance check.

4. Extract the archive, then move `tipple` onto your `PATH` and optionally
   link `ln -s tipple tt`.

   ```sh
   tar -xzf tipple-linux-x86_64.tar.gz
   install -m 0755 tipple ~/.local/bin/tipple
   ln -sf tipple ~/.local/bin/tt
   ```

5. Install documentation alongside the binary:

   ```sh
   cp man/*.1 ~/.local/share/man/man1/                    # man tipple, man tipple-run
   cp completions/tipple.bash ~/.local/share/bash-completion/completions/tipple
   cp completions/_tipple ~/.zfunc/_tipple                # zsh, with ~/.zfunc on $fpath
   cp completions/tipple.fish ~/.config/fish/completions/tipple.fish
   ```

   `tipple man --dir ~/.local/share/man/man1` regenerates the same pages from
   the installed binary.

## Packages

Each release also carries native packages for the two common Windows and Linux
install paths, all built from the same release binaries:

| Package | Platform | Install |
| --- | --- | --- |
| `tipple_<version>_amd64.deb`, `tipple_<version>_arm64.deb` | Debian, Ubuntu | `sudo apt install ./tipple_<version>_amd64.deb` |
| `tipple-<version>.x86_64.rpm`, `tipple-<version>.aarch64.rpm` | Fedora, RHEL, openSUSE | `sudo dnf install ./tipple-<version>.x86_64.rpm` |
| `tipple-windows-x86_64-setup.exe` | Windows x86_64 | run it, or `tipple-windows-x86_64-setup.exe /VERYSILENT` |

The release also carries `tipple.rb` and `tipple.json`: the Homebrew formula
(copy it into a tap's `Formula/` directory) and the Scoop manifest (copy it
into a bucket's `bucket/` directory), both generated by the release workflow
from the published checksums.

The Linux packages install `/usr/bin/tipple`, the `tt` symlink, the man pages
in `/usr/share/man/man1`, and shell completions into the system completion
directories. The Windows installer puts `tipple.exe` under
`%LOCALAPPDATA%\Programs\Tipple`, adds that folder to the user `Path`,
and registers an uninstaller.

## Windows

Download `tipple-windows-x86_64.zip` and its `.sha256` file from the GitHub
Releases page, verify it, and extract `tipple.exe`, `LICENSE`, and
`README.md` to a folder on your `PATH`:

```powershell
Get-FileHash tipple-windows-x86_64.zip -Algorithm SHA256
Expand-Archive tipple-windows-x86_64.zip -DestinationPath "$env:USERPROFILE\.local\bin"
```

The release workflow builds six archives on tag pushes (`v*`): Linux x86_64,
x86_64 static-musl and aarch64, one universal macOS build, and Windows x86_64
and aarch64, plus the .deb, .rpm, and Windows installer packages above.
Every job extracts its own archive and runs `tipple --version` before
uploading it, so a build that cannot start fails the release.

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
Tipple runs in portable mode: config and state live inside that folder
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
