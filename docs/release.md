# Releasing Tipple

How a release is cut, what the archives contain, and how to check the result
after it is published. The manifest version lives in `Cargo.toml` and matches
the tag being cut; the tag is what makes a release. The first line of releases
is the `0.0.1-beta.N` series described under [Beta cuts](#beta-cuts).

## Checklist

### 1. Before tagging

- `origin/main` is green: the required `fmt, clippy, test, hardening` job
  passed (`gh pr checks`), the post-merge cross-compile legs on main are
  green, and the nightly cross-platform run (all four targets) is clean.
- The version under `[workspace.package]` in `Cargo.toml` is the one being
  released.
- `CHANGELOG.md` has a curated section for that version and covers every
  user-visible change since the previous tag.
- `docs/install.md` and `README.md` still name every asset the workflow
  packs; `scripts/test-install-docs.py` fails the required CI job when an
  asset is missing from either page or a page names an archive the workflow
  no longer builds.
- `scripts/install.sh` and `.github/workflows/release.yml` agree: the script's
  `detect_archive` names must match the workflow's `archive` matrix entries
  (`tipple-<platform>-<arch>.tar.gz`, plus `tipple-windows-x86_64.zip`).
- The publish job has an `id-token: write` permission so Sigstore keyless
  signing can issue a workflow identity.

### 2. Draft the notes with the release assistant

`tipple release` reads the manifest version, collects the commits since the
last tag (or `--from <ref>`), drafts the changelog section and GitHub release
notes with a compare link, and prints the plan without touching files:

```sh
tipple release --version 0.0.1
```

`--bump patch|minor|major` computes the next version instead of naming it,
and `--date`, `--repo-url`, and `--json` adjust the plan. Before the first
tag there is no previous tag, so the plan lists every commit; curate the
notes down to the user-visible changes.

Write the notes to a file without committing or tagging. `--no-changelog`
keeps the hand-written `CHANGELOG.md` section as it is:

```sh
tipple release --version 0.0.1 --no-changelog --no-commit --no-tag \
  --notes-file dist/release-notes.md --apply
```

`--apply` refuses to run on a dirty working tree unless `--allow-dirty` is
passed, and rewrites the manifest version whenever it differs from the one
requested. Without `--no-changelog` it writes the generated section into
`CHANGELOG.md` (inserted under `# Changelog`, replacing an existing section
for the same version).

Every applied release also writes the generated notes to
`docs/releases/<version>.md` (for example `docs/releases/0.0.1.md`), created
with its directory, and commits the file with the manifest and changelog.
`--notes-file <path>` writes the notes somewhere else instead; a path outside
the repository is written but left out of the commit.

### 3. Tag and push

`tipple release --version 0.0.1 --apply` bumps `[workspace.package]` in
`Cargo.toml`, writes the changelog section, commits `Release v0.0.1`, and
creates the `v0.0.1` tag. Push both:

```sh
git push origin main v0.0.1
```

Tagging by hand works too (`git tag -a v0.0.1 -m "Tipple 0.0.1"`, then
`git push origin v0.0.1`); a release is the tag plus the workflow run it
starts, and the manifest version must already be the one being released.

### 4. Watch the release workflow

Pushing a `v*` tag starts `.github/workflows/release.yml`:

1. **assets** (`man pages and completions`) builds `tipple-cli` on
   ubuntu-latest, writes the roff man pages with `tipple man --dir dist/man`,
   and writes completions for bash, zsh, fish, PowerShell, and elvish into
   `dist/completions/`.
2. **build** (one job per target: Linux x86_64, x86_64 static-musl and
   aarch64, Windows x86_64) downloads that artifact, builds the release
   binary, and packs the archive; **universal** builds both macOS arches and
   `lipo -create`s them into a single `tipple-macos-universal.tar.gz`:

   | Path | Contents |
   | --- | --- |
   | `tipple` (`tipple.exe`) | release binary |
   | `LICENSE`, `README.md`, `CHANGELOG.md` | licence, overview, history |
   | `docs/` | the documentation set from the source tree |
   | `man/` | `tipple.1` and one page per subcommand |
   | `completions/` | `tipple.bash`, `_tipple`, `tipple.fish`, `_tipple.ps1`, `tipple.elv` |

   Each job also writes `<archive>.sha256` beside the archive, then extracts
   the archive and runs its `tipple --version` so a binary that does not start
   fails the release before anything is uploaded.
   A **packages** job then turns the Linux archives into `.deb` and `.rpm`
   packages with `nfpm` (`packaging/nfpm.yaml`), installs the deb and runs
   `/usr/bin/tipple --version`, and inspects the rpm's metadata and file list;
   a prerelease suffix becomes `~` in the package metadata (`0.0.1-beta.1` is
   packaged as `0.0.1~beta.1` by `scripts/package-version.sh`) so the packages
   sort below the final release while the file names keep the manifest version;
   a **windows-installer** job builds `tipple-windows-x86_64-setup.exe` from
   `packaging/windows/tipple.iss` with Inno Setup, installs it silently, and
   runs the installed `tipple.exe --version`.
3. **publish** first checks that the tag matches the manifest version
   (`scripts/check-release-version.sh`, so a `v0.2.0` tag on a `0.0.1`
   manifest fails the run before anything is published), then merges the
   artifacts, combines every `.sha256` into
   `SHA256SUMS` with LF line endings, checks it with `sha256sum -c`, signs
   `SHA256SUMS` keylessly with Sigstore via the release workflow's OIDC
   identity to produce `SHA256SUMS.sigstore`, creates the GitHub release if
   it does not exist yet with the `## <version>` section of `CHANGELOG.md`
   as its body (falling back to GitHub's generated notes when there is no
   such section), generates the Homebrew formula (`scripts/homebrew-formula.sh`)
   and Scoop manifest (`scripts/scoop-manifest.sh`) from the checksums it just
   validated, and uploads all archives, checksum files, `SHA256SUMS`,
   `SHA256SUMS.sigstore`, `tipple.rb`, and `tipple.json` to the tag. The formula
   points at the Linux and macOS archives, the manifest at the Windows archives;
   both carry the published checksums, so a tap or bucket entry is a copy of the
   uploaded file.

Watch it with `gh run watch` (or the Actions tab) and confirm the publish
job finished. A manual run from the Actions tab (`workflow_dispatch`) builds
and uploads artifacts but skips publishing.

### 5. Verify the published release

The release body should be the curated changelog section; check it, and
overwrite it from the assistant's notes file only when you want something
different:

```sh
gh release view v0.0.1 --json body --jq .body | head -20
gh release edit v0.0.1 --notes-file dist/release-notes.md
```

Check the assets and a download:

```sh
gh release view v0.0.1 --json assets --jq '.assets[].name'
# tipple-linux-x86_64.tar.gz, .sha256, tipple-linux-aarch64.tar.gz,
# tipple-linux-x86_64-musl.tar.gz, tipple-macos-universal.tar.gz,
# tipple-windows-x86_64.zip, tipple-windows-aarch64.zip,
# tipple_0.0.1-beta.1_amd64.deb, tipple-0.0.1-beta.1.x86_64.rpm,
# tipple-windows-x86_64-setup.exe, tipple.rb, tipple.json, SHA256SUMS,
# SHA256SUMS.sigstore

curl -fLO https://github.com/tipplelabs/tippleagent/releases/download/v0.0.1/SHA256SUMS
curl -fLO https://github.com/tipplelabs/tippleagent/releases/download/v0.0.1/SHA256SUMS.sigstore
cosign verify-blob SHA256SUMS \
  --bundle SHA256SUMS.sigstore \
  --certificate-identity-regexp '^https://github\.com/tipplelabs/tippleagent/\.github/workflows/release\.yml@refs/tags/v' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com

curl -fLO https://github.com/tipplelabs/tippleagent/releases/download/v0.0.1/tipple-linux-x86_64.tar.gz
curl -fLO https://github.com/tipplelabs/tippleagent/releases/download/v0.0.1/tipple-linux-x86_64.tar.gz.sha256
sha256sum -c tipple-linux-x86_64.tar.gz.sha256
tar -tzf tipple-linux-x86_64.tar.gz | sed -n '1,12p'
```

Install from the published release into a scratch prefix and use the result:

```sh
TMP=$(mktemp -d)
sh scripts/install.sh --version v0.0.1 --prefix "$TMP/bin"
"$TMP/bin/tipple" --version
"$TMP/bin/tipple" man --list | head
ls "$TMP/bin"            # tipple and the tt symlink
```

Finally check the updater sees the new release:

```sh
tipple update --check
```

## Beta cuts

0.0.1 ships as a beta line first: the manifest carries `0.0.1-beta.1`, and each
cut replaces only the suffix.

1. Set `version` under `[workspace.package]` in `Cargo.toml` to the next
   `0.0.1-beta.N` (`0.0.1-beta.2` for the second cut).
2. Add a matching `## 0.0.1-beta.N` section to `CHANGELOG.md`, or let
   `tipple release --version 0.0.1-beta.N --apply` write one.
3. Tag `v0.0.1-beta.N` and push it, as in the checklist above.

`scripts/check-release-version.sh` compares the tag with the manifest string
verbatim, so a `v0.0.1-beta.2` tag on a `0.0.1-beta.1` manifest fails the
publish job before anything is uploaded. The publish job passes `--prerelease`
to `gh release create` whenever the tag carries a suffix, so a beta is listed
as a GitHub prerelease and never becomes the latest release the stable updater
channel reads.

For the real `0.0.1`, drop the suffix: set `version = "0.0.1"`, tag `v0.0.1`,
and the release publishes as a full release. Testers on a beta need
`[general] update_channel = "beta"` (or `nightly`); the default `stable`
channel skips prerelease tags.

## Notes

- `scripts/install.sh` picks the archive from `uname`, verifies the `.sha256`
  before extracting, installs `tipple` and the `tt` symlink, and installs the
  man pages from the archive's `man/` folder (falling back to
  `tipple man --dir` for archives without one). It fails loudly on a checksum
  mismatch and leaves the prefix untouched.
- `tipple update` downloads the binary asset for the current platform from
  the latest release, checks its SHA256, stages it, swaps it in atomically,
  and restores the backup if the new binary fails `--version`.
- A `v*` tag with a suffix (`v0.0.1-beta.1`) is published as a GitHub
  prerelease; a plain `v0.0.1` publishes as a full release. Which releases
  the updater considers is the `[general] update_channel` setting (`stable`,
  `beta`, or `nightly`).
