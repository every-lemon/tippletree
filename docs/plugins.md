# Plugins and skill installs

TippleTree can install skills and plugins from any git repository. Both are
copied into the user config directory with the fetched commit recorded, so
installed content keeps working offline and `tipple skills update` /
`tipple plugins update` can re-pin it later.

## Installing skills

```sh
tipple skills add https://github.com/acme/tipple-skills
tipple skills add https://github.com/acme/tipple-skills --ref v1.2.0
tipple skills list
tipple skills update            # refresh every installed skill
tipple skills update deploy     # refresh one skill
tipple skills remove deploy
```

`tipple skills add` shallow-clones the repository and looks for skills in
this order:

1. a `SKILL.md` at the repository root (a single-skill repository), or
2. `skills/<name>/SKILL.md` folders under a top-level `skills/` directory.

Every `SKILL.md` is validated with the same frontmatter rules as local
skills: a valid `name` (letters, digits, `-`, `_`), a `description`, and a
non-empty body. An invalid file aborts the whole install before anything is
written. Installed skills land in
`$XDG_CONFIG_HOME/tippletree/skills/<name>/` with `.git` and symlinks
skipped. Re-adding a skill that TippleTree installed replaces it; replacing
a hand-written skill in that folder requires `--force`.

Each install is recorded in `$XDG_CONFIG_HOME/tippletree/installed.json`:

```json
{
  "skills": {
    "deploy": {
      "source": "https://github.com/acme/tipple-skills",
      "commit": "9f1c2b0e5b7a4c6d8e0f1a2b3c4d5e6f7a8b9c0d",
      "git_ref": null
    }
  },
  "plugins": {}
}
```

`tipple skills remove <name>` deletes the folder from the config skills
directory and drops its record. Project skills in `.tippletree/skills/` are
not touched and still win over installed skills with the same name.

Errors are explicit and offline friendly: a missing `git` binary, an
unreachable host, or an unknown ref prints the reason and exits 1 without
changing installed files.

## Plugin manifest

A plugin is a git repository with a `.tipple-plugin.toml` at its root:

```toml
name = "deploy-kit"
version = "0.3.0"
description = "Deploy helpers for the team"
skills = "skills"

[[hooks]]
event = "agent_stop"
command = "hooks/stop.sh"
args = ["--notify"]
matcher = ""
timeout = 10000
```

| Field | Meaning |
| --- | --- |
| `name` | plugin name (letters, digits, `-`, `_`), also the folder under `plugins/` |
| `version` | free-form version string shown by `tipple plugins list` |
| `description` | optional summary |
| `skills` | optional relative directory holding `<skill>/SKILL.md` folders |
| `hooks` | optional list of hook entry points |
| `tools` | optional list of WASM `[[tools]]` entries (`name`, `description`, relative `wasm` file, optional `input_schema` table, `timeout_ms`) |

Manifest paths must be relative and stay inside the plugin directory; `..`,
absolute paths, and unknown hook events fail validation at install time.

### WASM tools

Plugins can ship sandboxed tools compiled to WebAssembly with a `[[tools]]`
entry:

```toml
[[tools]]
name = "hash_text"
description = "Hash a string with SHA-256"
wasm = "tools/hash_text.wasm"
timeout_ms = 5000

[tools.input_schema]
type = "object"
properties = { text = { type = "string" } }
required = ["text"]
```

The module runs without network or filesystem imports, with fuel limiting
derived from `timeout_ms`. It must export its linear memory as `memory`, an
allocator `tipple_alloc(size: i32) -> i32`, and the entry point
`tipple_tool(ptr: i32, len: i32) -> i32`. The host writes a UTF-8 JSON request
`{"tool": "<name>", "input": <arguments>}` into the allocated buffer and
reads the response from the returned pointer: a 4-byte little-endian length
followed by UTF-8 JSON (or plain text). A JSON object with `output` (and
optional `is_error`) or `error` sets the tool result; a plain string is used
directly. Enabled plugins' tools are registered alongside built-in tools at
startup; a tool name that already exists is left untouched.

Each `[[hooks]]` entry names an `event` from the hook event list
(`session_start`, `user_prompt_submit`, `pre_tool_use`, `post_tool_use`,
`permission_decision`, `agent_stop`), a `command` path relative to the
plugin root (run directly, with `args` appended), an optional `matcher`, and
a `timeout` in milliseconds. Plugin hooks run through the same hook engine
as `[[hooks.entries]]` in `config.toml`, so exit-code semantics, JSON stdin
payloads, output caps, and sandboxing all apply. Hook entries whose script
does not exist are skipped.

## Managing plugins

```sh
tipple plugins add https://github.com/acme/deploy-kit
tipple plugins add ./local/plugin --ref main
tipple plugins list
tipple plugins disable deploy-kit
tipple plugins enable deploy-kit
tipple plugins remove deploy-kit
```

Plugins are copied to `$XDG_CONFIG_HOME/tippletree/plugins/<name>/` and
recorded in `installed.json` with an `enabled` flag (new installs are
enabled). Disabling a plugin keeps its files and record but stops
contributing skills and hooks; enabling restores both. Plugin skills load
between global skills and project skills, so project definitions still take
precedence.

`tipple plugins list` prints one line per plugin with state, version,
source commit, the resolved skills directory, and the number of active hook
entry points.

## Marketplace

`tipple plugins search [query]` browses a marketplace index without leaving
the terminal. Point TippleTree at an index with `[marketplace] index` in
`config.toml`, or pass `--index` on the command line; both accept a local
path, a `file://` URL, or an `https://` URL.

```toml
[marketplace]
index = "https://example.test/tippletree/index.json"
```

```sh
tipple plugins search
tipple plugins search rust
tipple plugins search --index ./index.json --json
```

### Signed indexes

A marketplace index can be signed with an Ed25519 key. Configure the 64-hex
character raw public key in `config.toml` (or pass `--public-key` to
`tipple plugins verify`):

```toml
[marketplace]
index = "https://example.test/tippletree/index.json"
public_key = "8f1b...64-hex-chars..."
```

Sign either the whole index with a top-level `"signature"` field, or sign
each entry with its own `"signature"` field. Signatures are 128 hex
characters over compact JSON (UTF-8, no extra whitespace):

- an index signature covers the serialized index with its top-level
  `signature` removed (entry signatures, if present, are included);
- an entry signature covers that entry serialized without its `signature`.

```sh
tipple plugins verify --index ./index.json --public-key <64-hex-key>
tipple plugins verify --json
```

`verify` exits 0 with `verified marketplace index signatures (<n> entries)`
when the index signature is valid. When no index signature is present, every
entry must carry a valid signature. A malformed key, bad signature, or
missing signature (when a key is configured) exits 1 with the reason. The
`--json` output is `{"verified": true, "entries": <n>}`. Installing or
updating plugins against a signed index requires the same key configuration.

When `[marketplace] public_key` is configured, `tipple plugins install` and
`tipple plugins update` verify the index before installing or updating
anything. A bad or missing signature fails the command and leaves the
existing installed plugin untouched.

The index is a JSON document listing entries with a name, version, kind
(`plugin`, `skill`, or `theme`), description, author, source URL, sha256, and
tags (plus optional `signature` fields as described above):

```json
{
  "version": 1,
  "updated": "2027-01-01",
  "plugins": [
    {
      "name": "rust-review",
      "version": "1.0.0",
      "kind": "plugin",
      "description": "Review Rust diffs against project conventions",
      "author": "every-lemon",
      "source": "https://example.test/rust-review-1.0.0.tar.gz",
      "sha256": "<64 hex characters>",
      "tags": ["rust", "review"]
    }
  ]
}
```

`search` matches the query against names, descriptions, authors, and tags,
sorts by name, prints the source and the first 12 hash characters, and
`--json` emits the matching entries as a JSON array. An unreachable or
malformed index fails with the URL or path in the message and nothing is
downloaded or written.

### Installing from the index

`tipple plugins install <name>` installs a marketplace entry into
`$XDG_CONFIG_HOME/tippletree/plugins/<name>/` and records it in
`installed.json`, the same way `tipple plugins add <url>` records a git
install.

```sh
tipple plugins install rust-review
tipple plugins install rust-review --force
tipple plugins install rust-review --index ./index.json --json
```

The artifact named by the index entry must be a `.tar.gz`/`.tgz` archive
(local path, `file://`, or `https://`) or a local directory. Every archive
install is verified before anything is written:

- the downloaded bytes are hashed and must match the entry's `sha256`; a
  mismatch or a missing `sha256` fails the install and leaves the existing
  plugin untouched;
- archives are unpacked in a temporary directory, and entries with absolute
  paths or `..` components are rejected (`./` prefixes are normalised, so
  `tar -czf pkg.tar.gz -C plugin .` archives install fine);
- the archive must hold `.tipple-plugin.toml` at its root or inside a single
  top-level directory, and the manifest name and version must match the index
  entry;
- `kind` must be `plugin`; skill and theme entries are listed by `search` but
  cannot be installed with this command yet;
- a remote `source` (and a remote `--index` / `[marketplace] index`) must be
  `https://`: plain `http://` URLs are refused, with the exception of loopback
  hosts (`localhost`, `127.0.0.1`, `::1`) for local testing. An artifact may
  live on a different host than the index — its bytes are pinned by the
  entry's `sha256` from the index.

A local directory source is accepted for development and is recorded as
`local` instead of a hash; an entry that pins a `sha256` cannot point at a
directory. Plugins are installed enabled; use `tipple plugins disable <name>`
to turn one off.

### Updating installed plugins

`tipple plugins update [name]` compares the version recorded for each
installed plugin with the index entry of the same name and reinstalls the
plugins whose index version is newer. With no name it walks every installed
plugin; with a name it updates only that one and fails if it is not installed.

```sh
tipple plugins update
tipple plugins update rust-review
tipple plugins update --index ./index.json --json
```

Each plugin reports one of `updated` (`1.0.0 -> 1.2.0`), `up to date`,
`ahead of index` (the installed version is newer than the index entry),
`not in index`, or `failed: <reason>`. A failed update leaves the installed
files and registry record untouched and exits non-zero. Versions are compared
numerically segment by segment (`1.10.0` is newer than `1.9.9`; a pre-release
suffix sorts before the plain version).

## Authoring and publishing

Two commands help plugin authors prepare an archive for an index:

```sh
tipple plugins validate ./rust-review
tipple plugins pack ./rust-review --output dist/rust-review-1.0.0.tar.gz
```

`validate` checks the directory before anything is published: it loads and
validates `.tipple-plugin.toml`, confirms the skills directory exists, and
reports every hook script and WASM module that the manifest names but the
directory does not contain. It exits non-zero listing each problem, and on
success prints the name, version, hook and tool counts, and warnings such as
an empty description or a plugin that contributes no skills, hooks, or tools.
`--json` prints the same facts as an object.

`pack` validates first, then writes a `.tar.gz` archive named
`<name>-<version>.tar.gz` (override with `--output`) whose entries live under
a single `<name>-<version>/` directory, skipping `.git`, `target`, and
symlinks. File timestamps are zeroed, so packing the same directory twice
produces the same bytes and the same hash. It prints the archive path, the
sha256, and a ready-to-paste index entry:

```json
{
  "name": "rust-review",
  "kind": "plugin",
  "version": "1.0.0",
  "description": "Review Rust diffs against project conventions",
  "source": "https://example.test/rust-review-1.0.0.tar.gz",
  "sha256": "<64 hex characters>",
  "tags": []
}
```

Upload the archive to wherever `source` points, replace `source` and `tags`
in the entry, bump `version` in the manifest for the next release, and add the
entry to the index. `tipple plugins install <name>` then verifies the archive
against that hash; `tipple plugins update` picks it up for anyone who already
has the plugin installed.

## Layout

| Path | What it holds |
| --- | --- |
| `$XDG_CONFIG_HOME/tippletree/skills/<name>/SKILL.md` | installed and hand-written user skills |
| `$XDG_CONFIG_HOME/tippletree/plugins/<name>/` | installed plugin checkouts |
| `$XDG_CONFIG_HOME/tippletree/installed.json` | install registry (sources, commits, enabled flags) |

## Safety

- Extension names are restricted to letters, digits, `-`, and `_`; names
  containing path separators or `..` are rejected on install, update, and
  remove.
- The repository is cloned into a temporary directory under the system temp
  folder and deleted after copying. Only regular files and directories are
  copied; `.git` folders and symlinks are skipped.
- Manifest `skills` and hook `command` paths are resolved relative to the
  plugin root and rejected if they escape it.
- Hook entry points are quoted as absolute paths, so a plugin hook runs the
  file from its own installed folder regardless of the workspace directory.
