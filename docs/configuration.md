# Configuration reference

Tipple reads one TOML file at startup. Everything in it is optional and
every section has defaults, so an empty file behaves like no file at all.

## Where files live

| Path | What it holds |
| --- | --- |
| `$XDG_CONFIG_HOME/tippletree/config.toml` (default `~/.config/tippletree/config.toml`) | main configuration |
| `$XDG_CONFIG_HOME/tippletree/tui.toml` | TUI preferences (written by the settings overlay) |
| `$XDG_CONFIG_HOME/tippletree/agents/*.md` | global custom agents |
| `$XDG_CONFIG_HOME/tippletree/commands/*.md` | global command templates (`/name`) |
| `$XDG_CONFIG_HOME/tippletree/skills/<name>/SKILL.md` | global skills (hand-written or installed with `tipple skills add`) |
| `$XDG_CONFIG_HOME/tippletree/plugins/<name>/` | installed plugins with a `.tipple-plugin.toml` manifest |
| `$XDG_CONFIG_HOME/tippletree/installed.json` | install registry recording skill/plugin sources, pinned commits, and enabled flags |
| `$XDG_CONFIG_HOME/tippletree/profiles/<name>.toml` | named config profiles (TOML overlays merged onto `config.toml`) |
| `$XDG_CONFIG_HOME/tippletree/secrets.toml` | fallback secret store for API keys (mode `0600`, used when no OS keychain is available) |
| `.tippletree/profile` in the workspace | the profile selected for that project (one profile name per file) |
| `$XDG_STATE_HOME/tippletree/sessions/<id>.jsonl` (default `~/.local/state/tippletree/`) | session transcripts: a JSONL header line carrying the schema `version` (current 2; a header without the field reads as version 1; opening an older file rewrites its header to the current version in place, and a read-only file still loads) followed by message, usage, and custom event lines |
| `$XDG_STATE_HOME/tippletree/checkpoints/<session>.json` | file checkpoints for `/undo` |
| `$XDG_STATE_HOME/tippletree/update/` | staged self-update downloads |
| `$XDG_STATE_HOME/tippletree/update-check.json` | last TUI update-check result (`checked_at`, `latest`) |
| `$XDG_STATE_HOME/tippletree/semantic/<repo-hash>/index.json` | semantic search chunk index for a workspace (built lazily on first query) |
| `$XDG_STATE_HOME/tippletree/usage/ledger.jsonl` | usage ledger with one record per model turn (provider, model, tokens, cost) |
| `$XDG_STATE_HOME/tippletree/jobs/` | background job records and output logs (override with `TIPPLE_JOBS_DIR`) |
| `$XDG_STATE_HOME/tippletree/safeguard/audit.jsonl` | Safeguard audit log of blocks, confirmations, and overrides (override with `TIPPLE_SAFEGUARD_LOG`) |
| `$XDG_STATE_HOME/tippletree/workspaces.json` | recent workspaces for the `/cwd` picker |
| `$XDG_CONFIG_HOME/tippletree/memory.md` | global persistent memory entries (one `- entry` per line) |
| `.tippletree/memory.md` in the workspace | project-scoped persistent memory entries |

Writes to a `memory.md` file are serialized with a `memory.md.lock` sidecar
(reclaimed when a lock is older than 30 seconds) and land through a temp-file
rename, so two processes adding facts at once keep both entries and a reader
never sees a half-written file. Lines the store does not parse as `- ` entries (headings, plain
notes) are kept above the entry list on every write.
| `$XDG_CONFIG_HOME/tippletree/knowledge.json` | global knowledge entries |
| `.tippletree/knowledge.json` in the workspace | project knowledge entries and ingested doc chunks |
| `.tippletree/safe-mode` in the workspace or an ancestor | enable safe mode for every run in that repository (empty marker file) |
| `.tippletree/env.md` in the workspace or an ancestor | environment recipes listed in the system prompt and runnable with `tipple env` |
| `.tippletree/environment.toml` in the workspace or an ancestor | container sandbox for this repository: `shell` runs inside a task container started from this file and `tipple container status\|run` inspects and drives it |
| `$XDG_STATE_HOME/tippletree/telemetry/events.jsonl` | local telemetry events (JSON lines; no prompts or secrets) |
| `$XDG_STATE_HOME/tippletree/bug-bundle.tar.gz` | default output of `tipple bug bundle` |
| `.tippletree/agents/`, `.tippletree/commands/`, `.tippletree/skills/` in the workspace | project-scoped definitions (project wins over global on name clashes) |
| `TIPPLE.md` in the workspace or any ancestor, plus `~/.config/tippletree/TIPPLE.md` | context appended to the system prompt (legacy `TIPPLETREE.md` and `AGENTS.md` fallbacks are still read when `TIPPLE.md` is absent) |

### Portable mode

If a directory named `tippletree-data/` sits next to the `tipple` binary,
Tipple runs in portable mode: `tippletree-data/config.toml` is the
config and `tippletree-data/state/` holds sessions, checkpoints, and
update staging. No XDG or home-directory paths are used.

## `config.toml`

A fully commented sample listing every section and key with its default lives
at `examples/config.toml`; see [examples.md](examples.md). `tipple init
--global` writes a minimal starter file instead.

### `config_version`

`config_version` is a top-level integer marking the schema version of the file
(currently `1`). Files written by Tipple include `config_version = 1`.
Older or unversioned files still load and are treated as the current version
in memory, so nothing breaks on upgrade. Run `tipple config migrate` to write
the upgraded file in place; the previous file is backed up to
`config.toml.bak` beside it. A file declaring a version newer than this build
is rejected with an error instead of being downgraded.

```toml
config_version = 1
```

`tipple config validate` checks that the file parses and that values are
usable: provider names are known, budgets are positive finite amounts, key
chords parse and do not conflict, permission globs are valid, the theme
exists, and the configured editor program is on `PATH`. Unknown top-level keys
in `config.toml` are reported as warnings, so a typo such as `[tool]` instead
of `[tools]` does not pass silently. Problems are printed with their config key
path (`error: general.theme: ...`), warnings do not fail the command, and any
error makes it exit non-zero.

`tipple config show` prints the effective configuration as TOML with secrets
replaced by `<redacted>`: provider API keys, the web search API key, issue
tracker tokens, the sync hub token, MCP bearer tokens, and MCP server
env/header values.

`tipple config diff` prints every effective key next to its default and names
the layer that set it: `default`, `user` (`config.toml`), `profile:<name>`
(the active profile overlay), `safe-mode` (the marker file or
`TIPPLE_SAFE_MODE`), or `policy:<preset>` (the user policy preset applied on
top). Values that match the default omit the default and print only the
source; secrets are redacted the same way `config show` redacts them.
`tipple config diff --json` emits the same rows with `key`, `value`,
`default`, `source`, and `changed` fields. Policy rules from the org and
project layers are shown by `tipple policy diff`.

`tipple config set <key> <value>` edits common scalar values in place and
validates the value before saving:

| Key | Value |
| --- | --- |
| `general.model` | default model id (`none`/`unset` clears) |
| `general.default_provider` | known provider name (`none`/`unset` clears) |
| `general.theme` (alias `tui.theme`) | built-in or custom theme name |
| `general.editor` | editor command, e.g. `"code --wait"` |
| `remote.target` | `local`, `docker`, `devcontainer`, or `ssh` |
| `remote.workspace` | host workspace path (`none`/`unset` clears) |
| `remote.docker.image`, `remote.docker.container`, `remote.docker.network` | Docker target settings (`none` clears) |
| `remote.docker.workdir` | container working directory |
| `remote.ssh.host`, `remote.ssh.user`, `remote.ssh.identity`, `remote.ssh.remote_root` | SSH target settings |
| `remote.ssh.port` | SSH port (`none` clears) |
| `remote.ssh.sync` | `true` or `false` |
| `general.check_for_updates` | `true` or `false` |
| `general.offline` | `true` or `false` |
| `general.update_channel` | `stable`, `beta`, or `nightly` |
| `general.max_concurrent` | integer at least 1 |
| `general.log_level` | `error`, `warn`, `info`, `debug`, or `off` |
| `general.log_file` | log file path |
| `budget.session_usd`, `budget.daily_usd` | positive amount (`none`/`unset` clears) |
| `budget.warn_at` | comma-separated fractions between 0 and 1 (`none` restores `0.8`) |
| `compaction.enabled`, `compaction.threshold`, `compaction.keep_recent_turns` | bool, 0–1 number, integer |
| `subagents.enabled`, `subagents.max_turns`, `subagents.max_parallel`, `subagents.timeout_secs` | bool and positive integers |
| `sessions.auto_prune_days` | positive integer (`none`/`unset` clears) |
| `pr_review.enabled`, `pr_review.auto_apply`, `pr_review.ignore_resolved`, `pr_review.request_review` | `true` or `false` |
| `pr_review.max_comments` | integer at least 0 (`0` means no limit) |
| `pr_review.ignore_users` | comma-separated author wildcard patterns (`none` clears) |
| `ci_watch.enabled`, `ci_watch.auto_push_fixes` | `true` or `false` |
| `safe_mode.enabled` | `true` or `false` |
| `ci_watch.poll_interval_secs`, `ci_watch.max_attempts` | integer at least 0 |
| `ci_watch.react_to` | comma-separated check conclusions (`none` clears) |
| `ci_watch.fix_command` | shell command (`none`/`unset` clears) |
| `issues.provider` | `github` or `linear` |
| `issues.repo`, `issues.linear_team_id` | repository `owner/name` or Linear team id (`none` clears) |
| `issues.github_token`, `issues.linear_api_key` | token/key (`none` clears; stored value is redacted in output) |
| `issues.labels` | comma-separated default labels (`none` clears) |
| `issues.triage.assignees`, `issues.triage.duplicate_threshold`, `issues.triage.comment`, `issues.triage.limit` | triage scalars: comma-separated assignees (`none` clears), 0–1 number, `true`/`false`, integer (`rules` is a table in `config.toml`; see [docs/triage.md](triage.md)) |
| `tools.default` | `allow`, `ask`, or `deny` |
| `keys.<action>` | key chord for a TUI action, e.g. `keys.quit ctrl+q` |

`tipple config unset <key>` removes one dotted key from `config.toml` and
leaves the rest of the file as it was. A key that is not set exits 1 with a
message naming the key and does not rewrite the file; `--json` prints the
result (`key`, `removed`, and `error` on failure) as JSON.

### API keys and the OS keychain

`tipple auth set <provider> <key>` stores the key in the OS keychain when one
is available: libsecret (`secret-tool`) on Linux and the `security` keychain
on macOS. When no keychain helper is installed, or `TIPPLETREE_KEYCHAIN=off`
is set, Tipple writes the key to `$XDG_CONFIG_HOME/tippletree/secrets.toml`
with `0600` permissions inside a `0700` config directory instead, and never
writes the plaintext key to `config.toml`. A key previously stored in
`config.toml` is removed when a provider key is saved, and
`tipple auth migrate` moves every remaining plaintext key in `config.toml`
into the active secret store.

Keys resolve in this order:

1. `<PROVIDER>_API_KEY` environment variable
2. the active secret store (OS keychain, else `secrets.toml`)
3. a `[secrets] refs` entry read from 1Password or Bitwarden
4. `providers.<name>.api_key` in `config.toml` (legacy plaintext)

`tipple auth status` shows the resolved source for every provider plus the
backend in use. `tipple auth remove <provider>` deletes the stored key and any
plaintext copy in `config.toml`. `TIPPLETREE_KEYCHAIN=off` (also `file` or
`false`) forces the secure file fallback; `TIPPLETREE_KEYCHAIN_PROGRAM` points
the keychain backend at a specific helper binary; `TIPPLETREE_SECRETS_FILE`
relocates the fallback file.

### `[secrets]`

Keep provider keys in 1Password or Bitwarden instead of `config.toml`. Each
provider points at a reference; the value is read through the vendor CLI when
the provider resolves a key, and nothing is cached to disk.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `provider` | `"auto"` \| `"onepassword"` \| `"bitwarden"` \| `"off"` | `"auto"` | which manager may be used; `auto` follows the reference prefix, `off` disables lookups |
| `refs` | table of provider → reference | `{}` | `op://vault/item/field` for 1Password, `bw:<item>` (password) or `bw:<item>:<field>` for Bitwarden |

```toml
[secrets]
provider = "auto"

[secrets.refs]
anthropic = "op://Private/Anthropic/credential"
openai = "bw:openai-api-key"
```

1Password references run `op read <reference>`, which uses the signed-in `op`
session or `OP_SERVICE_ACCOUNT_TOKEN`. Bitwarden references run
`bw get password <item>` (or `bw get <field> <item>`), which needs an unlocked
session in `BW_SESSION`. `tipple config validate` reports an unknown
`secrets.provider` and any reference that is not an `op://` or `bw:` form.
See [secrets.md](secrets.md) for the lookup order and CLI setup.

### Config profiles

Profiles are named config overlays stored as `profiles/<name>.toml` under the
config directory. Each file uses the same schema as `config.toml` and is
deep-merged onto the base config, so a profile only needs the keys it
overrides. Tables merge key by key, while arrays are replaced as a whole:

```toml
# ~/.config/tippletree/profiles/work.toml
[general]
default_provider = "openai"
default_model = "gpt-5"

[budget]
session_usd = 2.0
```

The active profile is chosen in this order:

1. `--profile <name>` on any command, or `TIPPLETREE_PROFILE=<name>` (`none`
   or `off` disables profiles for that run)
2. `.tippletree/profile` in the workspace or the nearest ancestor directory
3. `general.profile` in `config.toml`

Switch the current project to a profile with
`tipple config profile use <name>`, which writes `.tippletree/profile`; pass
`--global` to set `general.profile` instead. `tipple config profile off`
clears the project selection (`--global` clears the default).
`tipple config profile create <name>` snapshots the current effective config
into a new profile, `list`/`show`/`delete` manage profiles, and
`tipple config profile set <name> <key> <value>` validates and sets a scalar
key inside a profile. Deleting a profile also clears project and global
selections that still reference it. A missing, invalid, or misnamed profile
fails with the profile path and the list of available profiles.

### Hot reload

Running sessions pick up config changes without a restart. The TUI polls
`config.toml`, all profile files, and the project selection file about once a
second; `tipple chat` checks before each prompt; `tipple serve` checks before
each request. On a change the effective config is reloaded and re-merged with
the active profile:

- the TUI applies the new theme and keybindings and sends the new config to
  each open session tab (providers, permissions, model roles, budget);
- `tipple serve` emits `config/reloaded` (or `config/error` with the parse
  message) notifications and rebuilds providers from the new config;
- invalid TOML or a broken profile leaves the previous config in place and
  reports the error once, so a half-written edit never breaks a live session.

### `[semantic_search]`

`semantic_search` backs the `semantic_search` tool, `tipple search`,
and the TUI search panel's semantic mode. Code files are split into
symbol-sized chunks (functions, structs, impls, classes, plus fixed line
windows when no symbol is found), stored in a local index under the state
directory (`$XDG_STATE_HOME/tippletree/semantic/<repo-hash>/index.json`), and
refreshed incrementally on the first query: unchanged files are reused,
edited files are re-chunked, deleted files are dropped, and gitignored,
binary, symlink, and oversized files are skipped. The index is never built at
startup.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | turn semantic search on or off |
| `backend` | string | `"auto"` | `auto`, `fallback`, `ollama`, or `openai` (OpenAI-compatible embeddings, including llama.cpp server) |
| `base_url` | string | unset | embedding endpoint: `http://127.0.0.1:11434` for Ollama, `http://127.0.0.1:8080/v1` for OpenAI-compatible |
| `model` | string | unset | embedding model (`nomic-embed-text` for Ollama, `local` for OpenAI-compatible) |
| `max_file_bytes` | integer | `262144` | skip files larger than this |
| `chunk_lines` | integer | `40` | maximum lines per chunk (minimum 5) |
| `max_results` | integer | `10` | default number of hits returned |
| `timeout_ms` | integer | `15000` | embedding request timeout |

With `backend = "auto"` (the default), embeddings are used only when
`base_url` or `model` is configured; otherwise Tipple uses the
deterministic offline ranking (token overlap, symbol and path matches), so
search works with no network and no model. When an embedding backend is
configured but unreachable, refresh records a warning, keeps the chunks, and
queries fall back to the offline ranking.

```toml
[semantic_search]
backend = "ollama"
base_url = "http://127.0.0.1:11434"
model = "nomic-embed-text"
chunk_lines = 40
max_results = 10
```

Indexes are tied to the canonical workspace path; separate checkouts get
separate indexes, and each refresh records the current git `HEAD`.

### `[general]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `theme` | string | `"mono"` | TUI theme: `mono`, `tippletree`, `dark`, `light`, `high-contrast`, `forest`, `sunset`, or the name of a custom theme file |
| `default_provider` | string | unset | provider used when `--provider` is not passed |
| `default_model` | string | unset | model used when `--model` is not passed |
| `fallback_models` | array of strings | `[]` | models tried in order when the primary model errors |
| `check_for_updates` | bool | `true` | check GitHub releases for a newer version on TUI start (cached daily, shown in the status bar) |
| `log_level` | string | unset (off) | optional file logging level: `error`, `warn`, `info`, `debug`, or `off` |
| `log_file` | string | `<state dir>/logs/tippletree.log` | log file path (relative paths resolve from the working directory) |
| `editor` | string | `$EDITOR`, else `nvim`/`vim`/`nano`/`vi` | editor command used by `/open`, `o`/`Enter` on transcript file references, and the Files panel touched list; e.g. `"code --wait"` |
| `max_concurrent` | integer | `2` | global default concurrent request limit per provider |
| `offline` | bool | `false` | offline mode: refuse network tools and update checks, and allow only local model providers (`ollama` or a localhost base URL); `TIPPLETREE_OFFLINE=1` or `--offline` also enables it |
| `update_channel` | string | `"stable"` | release channel for `tipple update` and the TUI notice: `stable`, `beta` (pre-releases, excluding nightly/alpha), or `nightly` (every published release) |

```toml
[general]
theme = "mono"
default_provider = "anthropic"
default_model = "claude-sonnet-4-5"
fallback_models = ["claude-haiku-4-5"]
check_for_updates = true
max_concurrent = 2
offline = false
update_channel = "stable"
```

The TUI asks the GitHub releases API for the latest tag at most once a day,
caches the answer in the state directory (never blocking startup), and shows
`update available: vX.Y.Z — run tipple update` in the status bar when a newer
release exists. Offline checks fail silently and are retried the next day.
Set `check_for_updates = false` to turn the check off.

`update_channel` chooses which GitHub releases the updater considers: `stable`
uses published releases only, `beta` additionally accepts `-beta`/`-rc`
pre-releases, and `nightly` accepts nightly pre-releases too. Override it per
run with `tipple update --channel beta`. The first-run onboarding wizard asks
for the channel (default `stable`) and writes it here, and the choice applies
to `tipple update`, `tipple update --check`, and the TUI update notice alike.

With `offline = true` (or `--offline` / `TIPPLETREE_OFFLINE=1`), Tipple
does not call the network: `web_search`, `web_fetch`, and issue-tracker tools
return an offline error, `tipple update` refuses to run, and only local model
providers are registered (`ollama` and providers whose `base_url` host is
`localhost` or `127.0.0.1`). Remote providers fail with an offline-mode
message naming the blocked provider.

### `[web_search]`

`web_search` queries a search provider and returns structured results
(`title`, `url`, `snippet`). Successful results are cached in memory per
provider, endpoint, query, and result limit so a repeated search is answered
from the cache without another network call; cached entries keep their original
titles, URLs, and snippets and are marked `"cached": true` in the tool output.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `web_search.provider` | string | `duckduckgo` | `brave`, `tavily`, `searxng`, or `duckduckgo` |
| `web_search.api_key` | string | unset | API key for `brave` or `tavily` |
| `web_search.base_url` | string | unset | provider endpoint override |
| `web_search.max_results` | integer | `5` | default number of results |
| `web_search.timeout_ms` | integer | `10000` | per-request timeout |
| `web_search.cache_ttl_secs` | integer | `300` | how long a cached result set stays fresh; `0` turns the cache off |

`TIPPLE_WEB_SEARCH_CACHE_TTL_SECS` overrides `cache_ttl_secs` for one run, and
the tool's `fresh: true` input skips the cache for a single search and stores
the new results. Failed and empty searches are never cached.

### `[roles]`

Model routing lets different jobs use different models, providers, and
reasoning effort while falling back to the session model when a role is
unset. Every role accepts `model`, `provider`, `reasoning_effort`
(`none`, `minimal`, `low`, `medium`, `high`, `xhigh`), and an ordered
`fallback` list of routes tried on rate limits, 5xx responses, timeouts, and
context overflow. Auth failures are reported and never silently routed.
Per-tool overrides live under `[roles.tools.<tool>]`.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `roles.enabled` | bool | `true` | master switch for role routing |
| `roles.cost_aware_summariser` | bool | `true` | when `summariser` is unset and the session model is expensive, use the cheapest capable configured model |
| `roles.expensive_usd_per_million` | float | `3.0` | input-price threshold for the cost-aware summariser default |
| `roles.planner` | role table | unset | model used while in plan mode |
| `roles.coder` | role table | unset | model used for ordinary turns; unset means the session model |
| `roles.summariser` | role table | unset | model used for compaction summaries |
| `roles.subagent` | role table | unset | default model for `task` and `parallel_tasks` children |
| `roles.tools` | table of role tables | `{}` | optional per-tool overrides such as `[roles.tools.task]` |

```toml
[roles]
enabled = true
cost_aware_summariser = true

[roles.coder]
model = "claude-sonnet-4-5"
provider = "anthropic"
reasoning_effort = "medium"

[roles.planner]
model = "claude-opus-4-1"
provider = "anthropic"
reasoning_effort = "high"

[roles.summariser]
model = "claude-haiku-4-5"
provider = "anthropic"

[[roles.summariser.fallback]]
model = "gpt-5-mini"
provider = "openai"

[roles.subagent]
model = "claude-haiku-4-5"
provider = "anthropic"

[roles.tools.task]
model = "claude-sonnet-4-5"
```

The active role routes are shown by `tipple models roles` and `tipple config show` prints the configured role tables.

### Keybindings

TUI shortcuts can be remapped with a `[keys]` table in config.toml. Each key
is an action name and the value is a chord (`ctrl`, `alt`, `shift` modifiers
joined with `+`, then a key such as `p`, `tab`, `enter`, `escape`, `,`, or
`?`). Unknown action names and unparsable chords are reported as warnings and
ignored; a chord that conflicts with an action already bound warns and keeps
the first binding.

```toml
[keys]
quit = "ctrl+q"
command_palette = "ctrl+shift+p"
new_tab = "ctrl+n"
workspace_search = "ctrl+shift+f"
```

Actions: `quit`, `command_palette`, `new_tab`, `close_tab`, `next_tab`,
`prev_tab`, `toggle_sidebar`, `cycle_agent`, `copy_last_reply`, `find`,
`workspace_search`, `settings`, `clear_transcript`, `focus_toggle`,
`expand_reasoning`, `expand_tools`, `expand_subagents`, `visual_mode`,
`copy_code`, `help`, `files_tab`, `diff_tab`, `todo_tab`, `usage_tab`, `git_tab`,
`sessions_tab`, `jobs_tab`, and `open_file`. `tipple keys` lists the effective chords and `tipple keys set
<action> <chord>` writes one to config.

Three presets change the default chords while keeping the rest of the
defaults: `vim` (leader `ctrl+w`, close tab `ctrl+q`, copy reply `ctrl+y`),
`emacs` (palette `alt+x`, find `ctrl+s`, copy reply `alt+w`, help `ctrl+h`,
sidebar `alt+b`), and `chrome` (help `f1`, sidebar `ctrl+shift+b`, copy reply
`ctrl+shift+c`, palette `ctrl+shift+p`, clear `ctrl+shift+l`). Set one with
`keys.preset = "vim"`, and individual `[keys]` entries still override the
preset. `tipple keys preset list` prints the presets and
`tipple keys preset <name|default>` switches or resets them. Function keys
`f1` through `f12` are valid chords.

```toml
[keys]
preset = "emacs"
find = "ctrl+r"
```

### Opening files in an editor

Transcript file references — paths in `read`/`write`/`edit` tool cards,
inline code matching an existing workspace file, and `@` mentions — are
selectable: press `Enter` or `o` to open the selected reference, and `[`/`]`
to cycle between references. `/open <path>` (with optional `:line`) opens a
file directly. The Files panel also lists files touched this session, which
open the same way (`o` while the Files tab is active cycles/opens them).

The editor comes from `[general] editor`, then `$EDITOR`, then the first of
`nvim`, `vim`, `nano` found on `PATH`, falling back to `vi`. The TUI restores
the terminal before launching the editor suspended and re-enters the TUI and
redraws when it exits. A `:line` suffix is passed as `+line` before the path
(e.g. `nvim +42 src/lib.rs`).

### Workspace search

`Ctrl+Shift+F` or `/search <query>` opens the workspace content search
overlay. It walks workspace files in a background task using the built-in
grep logic (no `rg` dependency), debounces query/filter edits, groups matches
by file with line numbers and snippets, and caps results at 200 with a
`… more matches not shown` indicator. Filters are an include glob (for
example `src/**/*.rs` or `*.md`) and a case-sensitive toggle; `Enter` on a
match opens that file at the matching line in the configured editor.

### Logging and crash reports

File logging is off unless `--log-level <error|warn|info|debug>` is passed or
`[general] log_level` is set. Lines are appended to
`<state dir>/logs/tippletree.log` (or `[general] log_file`) as
`timestamp LEVEL target: message` records. The log rotates at 5 MB, keeping
three backups (`tippletree.log.1` … `.3`). Known provider API keys, values
of environment variables with a KEY/TOKEN/SECRET/PASSWORD/AUTH-style name, and
`Bearer` tokens are scrubbed from log text before writing, and headers are
never logged.

On a panic, a report containing the panic message, source location, version,
platform, a backtrace, and the tail of the log is written to
`<state dir>/logs/crash-<timestamp>.log`, and a short note with that path is
printed. The report is redacted before it is written: known secrets and
`Bearer` tokens, credential-shaped tokens (`ghp_`, `sk-`, `AKIA`, `xoxb-`),
`NAME=value` environment assignments, and absolute paths outside the
workspace never reach the file. The newest 20 reports are kept and older
files under `logs/` are pruned when a new report is written. The TUI restores the terminal through its existing cleanup path.
`tipple doctor` lists the log directory and the most recent crash file when
one exists.

### Custom themes

The TUI ships seven built-in themes (`mono`, `tippletree`, `dark`, `light`,
`high-contrast`, `forest`, `sunset`), with `mono` as the neutral default, and
also loads custom themes from two folders:

- `$XDG_CONFIG_HOME/tippletree/themes/<name>.toml` (user themes; on first use
  a `template.toml.example` starter template is written there)
- `.tippletree/themes/<name>.toml` in the workspace (project themes; these
  override user themes with the same name, and user themes override built-ins)

The file name (without `.toml`) becomes the theme name. Each file is a table
of hex colour tokens; the ones the TUI uses are `accent`, `shimmer_base`,
`shimmer_peak`, `background`, `foreground`, `muted`, `error`, `warning`,
`success`, `code_bg`, `code_fg`, `user`, `tool`, `reasoning`, `selected_bg`,
and `selected_fg`. Values accept `#rrggbb` (or `#rgb`) hex, and any token left
out keeps the `dark` default:

```toml
# ~/.config/tippletree/themes/aurora.toml
accent = "#7fd1ff"
background = "#0b1020"
foreground = "#e3ecff"
selected_bg = "#7fd1ff"
selected_fg = "#0b1020"
```

Custom themes are validated on load: unparsable TOML, non-string values,
unknown tokens, and values that are not hex colours are reported (for example
by `tipple themes list`, which prints warnings to stderr) and the malformed
file is skipped without affecting the TUI. Custom themes sit alongside
built-ins in the `/theme` picker (command palette and `/theme <name>`), the
settings overlay cycle, `--theme <name>`, and `[general] theme`; selecting a
theme persists the name in `[general] theme`.

### Theme editor

`/theme picker` (or the "Browse themes" command-palette entry) opens a list of every
built-in and custom theme that previews each one live as you move with
up/down: Enter applies and saves the choice, Esc restores the previous theme.
`/theme editor` (or the "Edit theme" command-palette entry) opens an
interactive overlay over the 16 colour tokens with live preview. `↑`/`↓`
select a token, `←`/`→` darken or lighten it, `Enter` applies an exact
`#rrggbb` hex colour, `n` renames the theme, `r` resets the draft, and `s`
saves `<name>.toml` into `$XDG_CONFIG_HOME/tippletree/themes/`, reloads the
catalog, and switches to the new theme. `Esc` cancels and restores the
previous theme. The saved file is a plain token table, so it can be shared by
copying it into another machine's user themes folder or into
`.tippletree/themes/` for a project.

### Inline images

The TUI previews attached PNG images inline through the terminal's graphics
protocol: kitty graphics (kitty, Ghostty, WezTerm, or any `*kitty*` `TERM`)
or sixel (foot, mlterm, yaft, or a `*sixel*` `TERM`). Attach an image with
`@shot.png` or `Ctrl+V`, then run `/images` to open the preview overlay; the
overlay shows the file name, dimensions, size, and detected protocol, and
`Esc` closes it. Only PNG images can be previewed inline: the kitty path
transmits the PNG bytes directly and the sixel path decodes 8-bit
non-interlaced PNG in-tree and quantises it to a 216-colour cube. Override
detection with `TIPPLE_TREE_IMAGE_PROTOCOL=kitty|sixel|off` (or the
`TIPPLETREE_` alias).

### Language and accessibility

The TUI interface language comes from `TIPPLE_TREE_LANG` (or the
`TIPPLETREE_` alias), falling back to `LC_ALL`/`LC_MESSAGES`/`LANG`. English
(`en`), Spanish (`es`), German (`de`), and French (`fr`) are built in for the
status bar, composer placeholder, and overlay titles; `/language [code]`
shows or switches the language for the session.

Screen reader mode (`TIPPLE_TREE_SCREEN_READER=1` or `/screen-reader`)
turns on the high-contrast theme, reduced motion, a state-carrying terminal
title (`idle` / `streaming` / `awaiting approval` / `awaiting review`), and a
bell plus desktop notification with "Reply ready" whenever a turn finishes.
The `NO_COLOR` environment variable (any non-empty value) switches the TUI to
a monochrome theme that keeps bold and underline styling but emits no colour
codes.

### `[routing]`

Policy tiers layer cost and quality choices on top of roles and per-tool
overrides. A role or tool selects a tier through `[routing.role_tiers]`,
`[routing.tool_tiers]`, `tier` on a role table, or `default_tier`. The first
route in the tier is used unless a capability requirement rules it out, in
which case the tier's `fallback` routes are tried before the role and general
fallback chains.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `routing.enabled` | bool | `true` | enable policy tier resolution |
| `routing.default_tier` | string | unset | tier used when no tool or role names one |
| `routing.tiers.<name>` | table | `{}` | named tier with `model`, `provider`, `reasoning_effort`, and `fallback` like a role |
| `routing.tiers.<name>.max_input_cost_per_million` | float | unset | reject routes priced above this input rate |
| `routing.tiers.<name>.max_output_cost_per_million` | float | unset | reject routes priced above this output rate |
| `routing.tiers.<name>.min_context_window` | integer | unset | reject routes with a smaller context window |
| `routing.tiers.<name>.require_tools` | bool | `false` | require a provider that supports tool calling |
| `routing.tiers.<name>.require_images` | bool | `false` | require a model that accepts image input |
| `routing.role_tiers` | table | `{}` | map role name (`planner`, `coder`, `summariser`, `subagent`, `reviewer`) to a tier |
| `routing.tool_tiers` | table | `{}` | map tool name to a tier |
| `routing.task_types` | table | `{}` | per-task route overrides keyed by `coding`, `planning`, `summarising`, `reviewing`, or `subagent`; each accepts `model`, `provider`, `reasoning_effort`, `tier`, and `fallback` like a role |

```toml
[routing]
default_tier = "quality"

[routing.tiers.quality]
provider = "anthropic"
model = "claude-sonnet-4-5"
require_tools = true
require_images = true
min_context_window = 100000

[[routing.tiers.quality.fallback]]
provider = "openai"
model = "gpt-5"

[routing.tiers.budget]
provider = "anthropic"
model = "claude-haiku-4-5"

[routing.role_tiers]
summariser = "budget"

[routing.task_types.coding]
provider = "anthropic"
model = "claude-sonnet-4-5"
reasoning_effort = "high"

[routing.task_types.summarising]
provider = "anthropic"
model = "claude-haiku-4-5"
reasoning_effort = "low"

[routing.tool_tiers]
task = "quality"
```

Task types are the workloads Tipple runs: `coding` for ordinary agent turns,
`planning` for plan mode, `summarising` for compaction and history summaries,
`reviewing` for second-opinion review, and `subagent` for delegated work. A
configured task type overrides its role route (and works even when role routing
is disabled); unconfigured task types keep using their role.

`tipple models routes` prints the resolved route chain per role and tool with
the reason each route was chosen, including skipped capability mismatches.

### `[providers.<name>]`

One table per provider. Known providers: `anthropic`, `openai`,
`openrouter`, `groq`, `deepseek`, `xai`, `mistral`, `together`, `gemini`,
`azure`, `ollama`, `llamacpp`, `bedrock`, `copilot`, `vertex`. `ollama` and `llamacpp`
are local server runtimes and need no API key; see
[local-models.md](local-models.md).

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `api_key` | string | unset | credential; an environment variable `<PROVIDER>_API_KEY` takes precedence |
| `base_url` | string | provider preset | override the API endpoint (proxies, gateways, local servers) |
| `max_concurrent` | integer | `[general] max_concurrent` (`2`) | maximum concurrent in-flight requests for this provider across the process |
| `project` | string | `GOOGLE_CLOUD_PROJECT` | Vertex AI project id |
| `location` | string | `us-central1` | Vertex AI location (`global` uses the global endpoint) |
| `credentials` | string | Google ADC path | path to a Google service-account or authorized_user JSON credentials file |
| `region` | string | `AWS_REGION` / `us-east-1` | AWS region for `bedrock` (the runtime and control endpoints are built from it) |

Cloud back-ends read their credentials from the environment first, then from
the provider table:

- **AWS Bedrock** (`bedrock`): `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`,
  optional `AWS_SESSION_TOKEN`, and `AWS_REGION` (or `AWS_DEFAULT_REGION`).
  Instead of the environment, set `[providers.bedrock] api_key =
  "ACCESS_KEY:SECRET_KEY"` (a third `:SESSION_TOKEN` part is optional) and
  `region`. `base_url` overrides the `bedrock-runtime` endpoint (for example a
  VPC endpoint or local gateway).
- **Google Vertex AI** (`vertex`): `GOOGLE_ACCESS_TOKEN`, or a credentials file
  set as `credentials` / `GOOGLE_APPLICATION_CREDENTIALS` (service-account or
  authorized-user JSON; gcloud ADC is picked up when present), plus `project`
  (`GOOGLE_CLOUD_PROJECT`) and `location` (`GOOGLE_CLOUD_LOCATION`,
  `us-central1` by default).

```toml
[providers.bedrock]
api_key = "AKIA...:SECRET..."
region = "eu-central-1"

[providers.vertex]
project = "my-gcp-project"
location = "europe-west4"

[providers.anthropic]
api_key = "sk-ant-..."
max_concurrent = 2

[providers.openai]
base_url = "http://127.0.0.1:8080/v1"
```

### Prompt caching

Anthropic requests carry `cache_control: {"type": "ephemeral"}` markers on the
system prompt, the last tool definition, and the final content block of the
last message, so the stable prefix is a cache write on the first request and a
cache read afterwards. The markers follow the provider catalog's `prompt_cache`
flag, which is on by default; when it is off the request sends a plain
`system` string and no tool mark.

OpenAI (Chat Completions and Responses) and Gemini cache the prompt on their
side, so nothing is added to their requests. Every provider records the cache
numbers its response carries — `cache_creation_input_tokens` and
`cache_read_input_tokens` from Anthropic and Bedrock, `cached_tokens` from
OpenAI's `prompt_tokens_details` / `input_tokens_details` — in the usage
ledger, so `tipple usage --json` reports `total.cache_creation_input_tokens`
and `total.cache_read_input_tokens` next to the input and output counts.

### `[databases.<name>]`

Named database connections for `tipple db list|introspect|query|migrate`.
Each entry has a `url` (a SQLite file path, `sqlite://`, or a
`postgres://` / `postgresql://` URL) and a `read_only` flag.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `databases.<name>.url` | string | `""` | connection target; relative SQLite paths resolve from the working directory |
| `databases.<name>.read_only` | bool | `true` | refuse modifying statements and migration `--apply` on this connection |

```toml
[databases.app]
url = "data/app.db"
read_only = false

[databases.analytics]
url = "postgres://reader:secret@db.internal:5432/analytics"
read_only = true
```

Credentials in connection URLs are never printed: `tipple db list`,
`tipple db introspect`, query output, and errors show `user:***@host` and mask
`password=`/`token=` query parameters. Passwords in PostgreSQL URLs are moved
to `PGPASSWORD` for the `psql` child process instead of appearing in argv.

### `[remote]`

Run shell commands on a remote target instead of the local host. When
`remote.target` is not `local`, the `shell` tool routes every command through
that target (and `tipple remote run` does the same from the CLI). File tools
(`read`, `write`, `edit`, `glob`, `grep`) still work on the local workspace;
the workspace directory is bind-mounted into containers and commands execute
with the working directory mapped below the mount or remote root.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `remote.target` | string | `"local"` | `local`, `docker`, `devcontainer`, or `ssh` |
| `remote.workspace` | string | unset | host workspace mounted/synced (defaults to the current directory) |
| `remote.docker.image` | string | unset | image for one-off `docker run --rm -i` commands |
| `remote.docker.container` | string | unset | existing container for `docker exec -i` (takes precedence over `image`) |
| `remote.docker.workdir` | string | `"/workspace"` | mount point and working directory inside the container |
| `remote.docker.network` | string | unset | `--network` value such as `none` or `bridge` |
| `remote.docker.env` | table | `{}` | extra `-e KEY=VALUE` environment variables |
| `remote.docker.extra_args` | array | `[]` | extra arguments passed to `docker run` before the image |
| `remote.docker.timeout_ms` | integer | `120000` | command timeout inside Docker |
| `remote.ssh.host` | string | unset | SSH host (required for the `ssh` target) |
| `remote.ssh.user` | string | unset | SSH user |
| `remote.ssh.port` | integer | unset | SSH port (`-p`) |
| `remote.ssh.identity` | string | unset | SSH identity file (`-i`) |
| `remote.ssh.remote_root` | string | `"."` | directory on the remote host that mirrors the workspace |
| `remote.ssh.options` | array | `[]` | extra `ssh` options such as `["-o", "StrictHostKeyChecking=accept-new"]` |
| `remote.ssh.sync` | bool | `false` | run `rsync -az --delete` before each SSH command |
| `remote.ssh.timeout_ms` | integer | `120000` | SSH/sync timeout |
| `remote.ssh_profile` | string | unset | name of a profile under `remote.ssh_profiles` that replaces `remote.ssh` |
| `remote.ssh_profiles` | table | `{}` | named SSH host profiles (`[remote.ssh_profiles.<name>]` uses the same keys as `remote.ssh`) |

```toml
[remote]
target = "devcontainer"

[remote.docker]
network = "none"

[remote.ssh]
host = "dev.example"
user = "ci"
remote_root = "/srv/app"
sync = true
```

SSH connections default to `-o BatchMode=yes` and
`-o StrictHostKeyChecking=accept-new` so a new host answers host-key
verification automatically and never blocks on a password prompt; supply your
own `BatchMode` or `StrictHostKeyChecking` entry in `remote.ssh.options` to
override either. `remote.ssh_profile` selects one of the named
`[remote.ssh_profiles.<name>]` entries as the active SSH host configuration
(`remote.ssh` remains the configuration when no profile is selected), and a
missing profile is reported with the available names. `tipple remote copy`
moves files in either direction with `scp -r` using the same profile, options,
and timeout.

The `devcontainer` target discovers `.devcontainer/devcontainer.json` (or
`.devcontainer.json`), honouring `image`, `build.dockerfile`/`build.context`
(image built once as `tippletree-devcontainer-<hash>`), `workspaceFolder`,
`containerEnv`/`remoteEnv`, and `mounts`. Commands are one-shot per call, so
the persistent shell session is bypassed for remote targets. SSH commands run
`cd <remote_root>/<relative cwd> && bash -s` with the command on stdin; with
`sync = true` the workspace is rsynced to `remote_root` first.

### `.tippletree/environment.toml`

A checked-in per-repository container environment. When the file is present
anywhere in the workspace ancestry and `remote.target` is `local`, the `shell`
tool starts one container for the task (`docker run -d --rm ... sleep infinity`
or `docker compose run -d ... sleep infinity`) with the repository root mounted
at `workdir`, executes every command through `docker exec`, and removes the
container when the task ends. Commands time out after `timeout_ms` (124 on
timeout). `tipple container status` and `tipple container run` use the same
lifecycle for one-off commands.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `image` | string | unset | image for the task container |
| `dockerfile` | string | unset | Dockerfile built once as `tippletree-env-<hash>` and used as the image |
| `compose` | string | unset | docker compose file for the task container (requires `service`) |
| `service` | string | unset | compose service to run |
| `container` | string | unset | existing container to `docker exec` into (no start or cleanup) |
| `workdir` | string | `"/workspace"` | absolute mount point and working directory inside the container |
| `env` | table | `{}` | extra `-e KEY=VALUE` environment variables |
| `mounts` | array | `[]` | extra `-v` mount arguments |
| `network` | string | unset | `--network` value such as `none` or `bridge` |
| `extra_args` | array | `[]` | extra arguments passed to the runtime before the image or service |
| `timeout_ms` | integer | `120000` | start, build, and command timeout in milliseconds |

```toml
image = "rust:1.93"
workdir = "/workspace"

[env]
RUST_BACKTRACE = "1"
```

Exactly one of `image`, `dockerfile`, `compose`, or `container` must be set;
unknown keys and invalid combinations are reported with the file path and
field name, and a missing Docker runtime or unreachable daemon produces a clean
error instead of falling back to the host shell.
### `[marketplace]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `index` | string | unset | marketplace index location: a local path, `file://` URL, or `https://` URL; `tipple plugins search` reads it, and `--index` overrides it per call |

```toml
[marketplace]
index = "https://example.test/tippletree/index.json"
```

See [plugins.md](plugins.md) for the index format and search behaviour.

### `[local]`

Settings for a local model server (Ollama or llama.cpp), including the GPU
offload flags `tipple local launch` passes to `llama-server`.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `runtime` | `"auto"` \| `"ollama"` \| `"llamacpp"` | `"auto"` | local runtime to target; `auto` resolves to `llamacpp` when `model_path` is set or the endpoint uses port 8080 |
| `base_url` | string | runtime default | server root (`http://localhost:11434` or `http://localhost:8080`); also seeds the matching provider endpoint |
| `model` | string | unset | model id for `tipple local status`, `tipple local use`, and the llama.cpp `--alias` |
| `model_path` | string | unset | GGUF file for llama.cpp; required before `tipple local launch` |
| `binary` | string | `llama-server` / `ollama` | executable `tipple local launch` runs |
| `gpu_layers` | integer | server default | llama.cpp `-ngl`; `-1` offloads every layer to the GPU |
| `ctx_size` | integer | server default | llama.cpp `--ctx-size` context length |
| `threads` | integer | server default | llama.cpp `-t` CPU threads |
| `flash_attn` | bool | `false` | add `--flash-attn` to the llama.cpp command |
| `extra_args` | array of strings | `[]` | extra server arguments appended verbatim |

```toml
[local]
runtime = "llamacpp"
model = "qwen2.5-coder"
model_path = "/models/qwen2.5-coder-7b-q4_k_m.gguf"
gpu_layers = -1
ctx_size = 32768
threads = 8
flash_attn = true
```

`tipple config validate` reports an unknown runtime, a `gpu_layers` below `-1`,
and zero `ctx_size` or `threads` as errors, and warns when `gpu_layers` is set
on the Ollama runtime, which picks GPU layers itself.

### `[tools]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `default` | `"allow"` \| `"ask"` \| `"deny"` | `"ask"` | fallback permission for any tool without a specific entry |
| `permissions` | table of tool → permission | `{}` | per-tool permission override |
| `rules` | table of tool → pattern → permission | `{}` | path/argument-scoped rules; the most specific matching pattern wins |
| `custom` | table of tool name → custom tool | `{}` | user-defined tools executed as a subprocess |

```toml
[tools]
default = "ask"

[tools.permissions]
read = "allow"
shell = "ask"

[tools.rules.write]
"src/**" = "allow"
"**" = "ask"

[tools.rules.shell]
"cargo *" = "allow"
```

The approval overlay's `a` ("always allow this pattern") appends a matching
allow rule here and saves the config; `/permissions` in the TUI can cycle rule
decisions or remove session-only grants.

#### Custom tools: `[tools.custom.<name>]` and `.tippletree/tools/*.toml`

Custom tools can also live in tool files: `$XDG_CONFIG_HOME/tippletree/tools/<name>.toml`
(global) and `.tippletree/tools/<name>.toml` (project, wins on name clashes),
with the file stem as the tool name unless `name` is set. They take the same
keys as `[tools.custom.<name>]`; list or check them with `tipple tools`, and
`tipple tools new <name>` writes a template.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `description` | string | `""` | what the model sees about the tool |
| `command` | string or array of strings | `""` | shell command line, or argv array |
| `parameters` | JSON schema | `{"type":"object"}` | argument schema for the tool input |
| `timeout` | milliseconds | `30000` | subprocess timeout |
| `permission` | permission | `"ask"` | how calls are approved |
| `env_allowlist` | array of strings | `[]` | environment variables passed through to the command |

```toml
[tools.custom.hello]
description = "Print a greeting"
command = ["echo", "hello"]
parameters = { type = "object", properties = { name = { type = "string" } } }
timeout = 5000
permission = "allow"
```

#### Snapshots: `[tools.snapshot]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `auto_before_risky` | bool | `true` | snapshot the workspace before destructive `shell` commands (`rm`, `git reset`, `git clean`, installs, ...) |
| `max_files` | integer | `2000` | maximum files captured per snapshot |
| `max_bytes` | integer | `52428800` | maximum bytes captured per snapshot |

See [snapshots.md](snapshots.md).

#### Live preview: `[tools.preview]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `ready_timeout_secs` | integer | `20` | how long the `preview` tool waits for the dev server to listen |
| `host` | string | `"127.0.0.1"` | host printed in preview URLs (`0.0.0.0` is reported as `127.0.0.1`) |

```toml
[tools.preview]
ready_timeout_secs = 30
host = "127.0.0.1"
```

#### Lint, coverage, and audit: `[tools.lint]`, `[tools.coverage]`, `[tools.audit]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `lint.auto_after_edit` | bool | `false` | append lint issues to `write`/`edit`/`apply_patch` results |
| `lint.command` | string | `""` | override the auto-detected linter command |
| `lint.timeout` | milliseconds | `120000` | linter timeout |
| `coverage.command` | string | `""` | override the auto-detected coverage command |
| `coverage.timeout` | milliseconds | `120000` | coverage run timeout |
| `audit.auto_after_edit` | bool | `false` | append `[audit]` findings when an edit touches a dependency manifest |
| `audit.command` | string | `""` | override the auto-detected dependency audit command |
| `audit.timeout` | milliseconds | `180000` | dependency audit run timeout |

See [quality.md](quality.md).

#### Tool output: `[tools.tool_output]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `compress` | bool | `true` | compress oversized tool results before they reach the model |
| `max_chars` | integer | `20000` | character budget for one tool result; larger results are stored and compressed |
| `head_lines` | integer | `80` | leading lines kept in the compressed result |
| `tail_lines` | integer | `40` | trailing lines kept in the compressed result |

See [tool-output.md](tool-output.md).

#### Shell: `[tools.shell]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `persistent` | bool | `true` | keep one bash session per run so cwd, env, and shell state persist between `shell` calls |

See [shell.md](shell.md).

#### Debugging: `[tools.debug]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `adapter` | string | `""` | override the auto-detected debug adapter command |
| `timeout` | milliseconds | `10000` | timeout for each debug adapter request |

See [debugging.md](debugging.md).

### `[lsp]` and `[[lsp.server]]`

Map file extensions to language server commands for the `lsp` tool and
automatic diagnostics.

| Field | Type | Default | Meaning |
| --- | --- | --- | --- |
| `servers` | array | `[]` | list of `[[lsp.server]]` entries checked in order |
| `timeout_secs` | integer | `30` | request timeout for a language server call |
| `diagnostics_timeout_secs` | integer | `15` | reserved for diagnostics waits |

Each `[[lsp.server]]` entry has `command` (required), `args`, `extensions`
(lowercased, with or without a leading dot), and optional `env` key/value
pairs. The first matching entry wins; when nothing matches, the built-in
detection for TypeScript, Python, Go, and Rust runs. See
[lsp.md](lsp.md) for the client handshake, cancellation, and shutdown
behavior.

### `[mcp.<name>]`

MCP servers are keyed by name directly under `[mcp]` (the older
`[mcp.servers.<name>]` layout is still accepted). See [mcp.md](mcp.md) for the
full MCP guide and CLI commands.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `command` | string | `""` | executable used to start a stdio MCP server |
| `args` | array of strings | `[]` | arguments for the command |
| `env` | table of strings | `{}` | extra environment for the server process |
| `url` | string | `""` | endpoint for a streamable HTTP MCP server |
| `headers` | table of strings | `{}` | extra HTTP request headers |
| `bearer_token` | string | unset | optional Authorization Bearer token for HTTP |
| `transport` | string | inferred | `stdio`, `http`, or `streamable-http` |
| `timeout_ms` | integer | unset | per-server request timeout |
| `enabled` | bool | `true` | set to `false` to keep the entry but skip it |

```toml
[mcp.docs]
command = "npx"
args = ["-y", "@modelcontextprotocol/server-filesystem", "/tmp"]
enabled = true

[mcp.remote]
url = "https://mcp.example.test/mcp"
headers = { Authorization = "Bearer ..." }
```

### Hooks: `[[hooks.entries]]`

Lifecycle hooks run shell commands at loop events. Each entry is a table:
`event` (`session_start`, `user_prompt_submit`, `pre_tool_use`,
`post_tool_use`, `permission_decision`, `agent_stop`), `matcher` (glob
against the tool name for tool hooks, empty matches everything), `command`,
and `timeout` in milliseconds (default `10000`). Hooks receive a JSON payload
on stdin and environment variables, exit `0` to pass (stdout can inject
context), `2` to block with the stderr reason, and any other code to warn and
continue. `tipple hooks list` shows what is loaded and `tipple hooks test`
runs matching hooks against a sample payload. See [hooks.md](hooks.md).

```toml
[[hooks.entries]]
event = "pre_tool_use"
matcher = "write*"
command = "/home/me/.config/tippletree/hooks/deny-secrets.sh"
timeout = 2000
```

### Images

Image attachments use PNG, JPEG, GIF, or WebP up to 5 MiB (`MAX_IMAGE_BYTES`).
The TUI, chat, and `tipple run --image` accept file paths; the TUI also captures
clipboard images through `wl-paste` or `xclip` on Linux. Attachments are stored
in sessions as a path plus content hash and re-encoded when sent. Vision
providers (Anthropic, OpenAI, Gemini, Vertex, OpenRouter and compatible
endpoints) receive base64 image parts; text-only models receive a warning and a
prompt note instead of a hard failure.

### `[long_session]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `enabled` | bool | `false` | run bounded long sessions from `tipple run`/TUI |
| `start_at` | string | `now` | when the session may begin (`now`, `HH:MM`, `in 30m`) |
| `min_duration_secs` | integer | `0` | minimum autonomous runtime |
| `max_duration_secs` | integer | `3600` | hard stop time |
| `tick_secs` | integer | `5` | delay between autonomous ticks |
| `check_in_every_secs` | integer | `300` | cadence for check-in log entries |
| `max_idle_ticks` | integer | `3` | repeated-output stop threshold |
| `max_error_ticks` | integer | `3` | repeated-error stop threshold |
| `max_turns_per_tick` | integer | `12` | per-tick turn budget |
| `turn_budget_usd` | number | unset | per-tick spend cap |
| `total_budget_usd` | number | unset | total session spend cap |

See [long-session.md](long-session.md) for logs, reports, and resuming.

### `[telemetry]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | record local-only telemetry events under the state dir; no data leaves the machine |

See [telemetry.md](telemetry.md) for event format, `tipple telemetry`, and
`tipple bug bundle`.

### `[safe_mode]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `enabled` | bool | `false` | safe mode for untrusted repositories: no network, no package installs, writes confined to the workspace |

Safe mode can also be enabled per run with `--safe`, with `TIPPLE_SAFE_MODE=1`,
or with a `.tippletree/safe-mode` marker file in the repository. The CLI flag,
environment variable, and marker only turn it on; they cannot turn it off when
the config already enables it. See [safe-mode.md](safe-mode.md).

### `[review]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `enabled` | bool | `false` | review file changes hunk by hunk in the TUI and chat |
| `auto_approve` | bool | `false` | skip the review prompt even when `enabled` is true |
| `context_lines` | integer | `2` | context lines shown around diff hunks |

See [review.md](review.md) for controls.

### `[second_opinion]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `enabled` | bool | `false` | review completed diffs with a different model route |
| `provider` | string | unset | reviewer provider (defaults to the role/session route) |
| `model` | string | unset | reviewer model (must differ from the writer model to run) |
| `trigger` | string | `"always"` | `always`, `diff_threshold`, or `commit_or_pr` |
| `min_diff_lines` | integer | `40` | threshold for `diff_threshold` |
| `blocking_severities` | array | `["critical", "high"]` | severities that require resolution or a logged override |
| `timeout_secs` | integer | `45` | per-route reviewer timeout before falling back |
| `fallback` | array | `[]` | optional `[[second_opinion.fallback]]` routes with `model`/`provider` |
| `consensus` | bool | `false` | require a second model to approve high-risk tool calls before they run |
| `consensus_tools` | array | `["write", "edit", "apply_patch"]` | tools gated by consensus approval |
| `block_on_unavailable` | bool | `false` | reject gated calls when no reviewer route is reachable instead of warning and allowing |

Reviewer routes reuse `[roles.reviewer]` and `[general].fallback_models`.
With `consensus = true`, each gated tool call is sent to a reviewer model with a
different route before it executes; a rejection returns an error tool result to
the agent instead of applying the change, and an unreachable reviewer warns and
allows unless `block_on_unavailable = true`.
See [review.md](review.md#second-opinion-review-gate) for controls.

### `[subagents]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | allow the `task` tool to delegate work |
| `max_turns` | integer | `8` | turn budget for a subagent |
| `max_parallel` | integer | `4` | concurrent child limit for `parallel_tasks` |
| `timeout_secs` | integer | `300` | per-child timeout; timed-out children are cancelled |
| `types` | table | `{}` | per-type overrides: `[subagents.types.<name>] model = "..."`, `max_turns = 4` |

See [subagents.md](subagents.md) for child sessions, permissions, events, and
CLI usage.

### `[policy]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `preset` | string | `balanced` | `strict`, `balanced`, or `yolo` posture applied when config loads |

See [policy.md](policy.md) for what each preset changes.

### `[audit]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | append every tool call and its decision to the audit log |
| `path` | string | state dir `audit/tool-calls.jsonl` | where the JSONL audit log is written |

See [policy.md](policy.md#tool-call-audit-log) and `tipple audit log`.
### `[teams.<name>]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `description` | string | `""` | what the team is for; shown to the orchestrator |
| `members` | array of tables | `[]` | `[[teams.<name>.members]]` entries |
| `members[].name` | string | required | teammate name the orchestrator addresses |
| `members[].agent` | string | `general` | agent type: built-in or a custom `agents/*.md` agent |
| `members[].description` | string | `""` | the teammate's role |
| `members[].model` | string | unset | model override for this teammate |
| `members[].max_turns` | integer | unset | turn budget override for this teammate |

See [teams.md](teams.md) for the `team_task` and `team_parallel` tools and
`tipple run --team`.

### `[safeguard]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `mode` | string | `standard` | `strict`, `standard`, or `off` for the offensive-security policy |
| `authorized_security_testing` | bool | `false` | lower blocks to confirmations for authorized work on your own systems |
| `exempt_hosts` | array | `["localhost", "127.0.0.1", "::1", "scanme.nmap.org"]` | hosts treated as authorized targets |
| `egress` | table | defaults below | `[safeguard.egress]` outbound data-transfer policy |

### `[safeguard.egress]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `mode` | string | `standard` | `strict`, `standard`, or `off` for outbound transfer checks |
| `allow_hosts` | array | localhost, GitHub, crates.io, npm, PyPI, RubyGems, Go proxy, Docker Hub, … | hosts allowed without confirmation (wildcards like `*.internal.example` work) |
| `deny_hosts` | array | `[]` | hosts always blocked |
| `secret_patterns` | array | `[]` | extra regexes over paths and payload text |
| `max_auto_approve_bytes` | integer | `65536` | payloads above this always require confirmation |

See [safeguard.md](safeguard.md#network-egress) for the decision order and
`tipple safeguard egress check`.

### `[compaction]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | compact old turns automatically near the context window |
| `threshold` | float `0..1` | `0.8` | fraction of the context window that triggers compaction |
| `keep_recent_turns` | integer | `2` | recent turns kept verbatim alongside the summary |

The context window comes from the active model's catalog entry (versioned and
provider-qualified model ids resolve to the same entry) and follows model
fallbacks. The loop reports live context usage after each provider response
and after compaction; `/compact` in the TUI and chat mode runs the same
compaction routine on demand, and `/compact preview` prints what will be kept,
what will be summarized or dropped, the token budget, and the pinned facts
without changing the conversation.

Compaction v2 is budget-aware: the compacted transcript must fit within
`threshold × context window` tokens, and when recent turns alone exceed that
budget the oldest kept turns move into the summary until it fits. Each
compaction keeps the first task statement, open file paths, and lines starting
with `Decision:`/`Decided:` verbatim in the summary header, plus per-file
memory snippets naming the tool actions seen for each path.

### `[sessions]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `auto_prune_days` | integer | unset | delete sessions not updated in this many days |

```toml
[sessions]
auto_prune_days = 30
```

### `[auto_pr]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `enabled` | bool | `false` | master switch for the auto-PR flow |
| `branch_prefix` | string | `tipple/` | prefix for branches created off the default branch |
| `draft` | bool | `false` | open pull requests as drafts by default |
| `base` | string | unset | base branch; unset resolves `origin/HEAD`, then `main`/`master` |
| `labels` | array of strings | `[]` | labels added to every auto-created pull request |
| `run_on_finish` | bool | `false` | with `enabled = true`, open a PR after a successful `tipple run`; otherwise PRs are created only on request (`tipple pr create`, `/pr`, `--pr`) |

```toml
[auto_pr]
enabled = true
branch_prefix = "tipple/"
draft = false
labels = ["automated"]
run_on_finish = false
```

Auto-PR never commits to or pushes the default branch, never force-pushes, and
uses `gh` when available and authenticated; otherwise it pushes the branch and
prints the exact `git push` and `gh pr create` commands. Commit subject and PR
footer conventions can be set in `TIPPLE.md` with `commit subject:` and
`pr footer:` lines.

### `[pr_review]`

The PR review assistant (`tipple pr review <number>`, chat and TUI
`/pr review <n>`, app-server `pr/review`) reads a pull request's review and
issue comments, ignores configured authors and resolved threads, groups the
remaining comments by file and line, and lists them first as a dry run. With
`--apply` (or `auto_apply = true`) it applies GitHub suggestion blocks for
the selected comments on the current branch, commits, pushes, replies in each
thread with what changed, resolves the thread, and re-requests review from
reviewers who requested changes. It never switches branches or pushes to a
branch other than the one checked out (or to a fork's branch).

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | allow the PR review assistant |
| `max_comments` | integer | `10` | maximum comments to address in one pass (`0` means no limit) |
| `auto_apply` | bool | `false` | apply fixes without requiring `--apply`; `false` keeps the default dry-run |
| `ignore_users` | array of strings | `["*[bot]"]` | wildcard patterns for authors to skip (e.g. `dependabot*`, `*[bot]`) |
| `ignore_resolved` | bool | `true` | skip threads that are already resolved |
| `request_review` | bool | `true` | re-request review from authors who requested changes after fixes are pushed |

```toml
[pr_review]
enabled = true
max_comments = 10
auto_apply = false
ignore_users = ["*[bot]", "dependabot*"]
ignore_resolved = true
request_review = true
```

### `[ci_watch]`

The CI watch loop (`tipple ci watch <pr>`, chat and TUI `/ci watch <n>`,
app-server `ci/watch`) polls a pull request's check runs, reports state
changes, fetches failing job logs, maps the failure to files and tests, and
attempts a fix on the branch up to `max_attempts` times. It stops as soon as
a fix makes no changes or no automatic fix is available. Repositories without
workflows report that there are no CI checks instead of polling.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | allow the CI watch loop |
| `poll_interval_secs` | integer | `30` | delay between status polls while checks are pending |
| `max_attempts` | integer | `3` | hard cap on fix attempts per watch |
| `react_to` | array of strings | `["failure", "timed_out", "action_required"]` | check conclusions that trigger a fix attempt |
| `auto_push_fixes` | bool | `true` | push a committed fix to the PR branch (still refuses mismatched branches and forks) |
| `fix_command` | string | unset | shell command to run for a fix; otherwise a built-in heuristic (`cargo fmt` for formatting, `cargo clippy --fix` for clippy) |

```toml
[ci_watch]
enabled = true
poll_interval_secs = 30
max_attempts = 3
react_to = ["failure", "timed_out"]
auto_push_fixes = true
fix_command = "cargo fmt"
```

### `[issues]`

Issue tracker integration for GitHub Issues (via an authenticated `gh`, or the
GitHub REST API with a token) and Linear (GraphQL with an API key). The same
operations are agent tools (`issue_list`, `issue_show`, `issue_create`,
`issue_comment`, `issue_close`, `issue_label`, `issue_assign`), CLI commands
(`tipple issue ...`), chat/TUI `/issue <n>`, and app-server `issue/*` methods.
Keys are read from this config or the environment (`GITHUB_TOKEN` / `GH_TOKEN`,
`LINEAR_API_KEY`) and are never hardcoded; `tipple config show` redacts them.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `provider` | string | `"github"` | default tracker: `github` or `linear` |
| `repo` | string | unset | GitHub `owner/name` (defaults to the `origin` remote) |
| `github_token` | string | unset | REST API token when `gh` is not authenticated |
| `github_api` | string | unset | GitHub API base URL (defaults to `https://api.github.com`) |
| `linear_api_key` | string | unset | Linear API key (or `LINEAR_API_KEY`) |
| `linear_team_id` | string | unset | Linear team used for creating issues |
| `linear_endpoint` | string | unset | Linear GraphQL endpoint (defaults to `https://api.linear.app/graphql`) |
| `labels` | array of strings | `[]` | default labels added to created issues |

```toml
[issues]
provider = "github"
linear_team_id = "team-uuid"
labels = ["triage"]

[issues.triage]
assignees = ["alice", "bob"]
duplicate_threshold = 0.5
comment = true
limit = 10

[[issues.triage.rules]]
label = "bug"
keywords = ["crash", "panic", "regression"]
```

`[issues.triage]` drives `tipple issue triage` and the `issue_triage` tool:
rule-based labels, duplicate matches, least-loaded assignment, and a proposed
plan (dry run unless `--apply`). See [docs/triage.md](triage.md).
### `[issue_pr]`

Issue-to-PR pipeline behaviour for `tipple ship`.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `plan` | bool | `true` | run a planning stage before implementing |
| `test_command` | string | unset | command run before opening the PR; a failure stops the pipeline |
| `draft` | bool | `false` | open the pull request as a draft |
| `labels` | list | `[]` | labels applied to the pull request |
| `branch_prefix` | string | `"tipple/"` | branch prefix for the PR branch |

```toml
[issue_pr]
plan = true
test_command = "cargo test --workspace"
draft = false
labels = []
branch_prefix = "tipple/"
```

### `[commit]`

Secret scanning and commit behaviour for `tipple commit`, `/commit`, the
`git_commit` agent tool, and app-server `commit/create`.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `scan_secrets` | bool | `true` | scan staged changes for secrets before committing |
| `allow_secrets` | bool | `false` | commit even when the scan finds matches |
| `stage_all` | bool | `false` | run `git add -A` before committing |
| `sign` | bool | `false` | sign commits with `git commit -S` |

```toml
[commit]
scan_secrets = true
stage_all = true
sign = false
```

### `[approval_push]`

Forward `permission/request` approvals from `tipple serve --web` to a phone and
let the phone approve or deny through the web client.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `enabled` | bool | `false` | send a push notification for each permission request |
| `provider` | string | `"ntfy"` | `ntfy` (topic URL, headers + body) or `json` (JSON POST payload) |
| `url` | string | `""` | ntfy topic URL such as `https://ntfy.sh/my-topic`, or a JSON webhook URL |
| `public_url` | string | bind address | base URL reachable from the phone, used to build the approval link |
| `timeout_secs` | integer | `0` | auto-deny after this many seconds; `0` waits forever |

```toml
[approval_push]
enabled = true
provider = "ntfy"
url = "https://ntfy.sh/my-tippletree-topic"
public_url = "http://192.168.1.20:8787"
timeout_secs = 300
```

When no approval arrives before `timeout_secs`, the request is denied and the
desktop client shows the resolution; the approval link and the phone page are
served by the same `--web` server, so the phone must be able to reach
`public_url`. Push delivery uses the `curl` binary.

### `[changelog]`

Changelog generation for `tipple changelog`.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `file` | string | `"CHANGELOG.md"` | changelog file `tipple changelog --write` prepends to |
| `repo_url` | string | unset | base repository URL used to link `(#123)` pull request numbers |

```toml
[changelog]
file = "CHANGELOG.md"
repo_url = "https://github.com/tipplelabs/tippleagent"
```

### `[release]`

Release assistant behaviour for `tipple release`.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `tag_prefix` | string | `"v"` | prefix for the release tag (`v0.1.0`) |
| `version_file` | string | `"Cargo.toml"` | manifest whose version is read and bumped |
| `changelog_file` | string | `"CHANGELOG.md"` | changelog updated by `--apply` |
| `commit` | bool | `true` | commit the version and changelog changes |
| `tag` | bool | `true` | create the release tag |
| `commit_message` | string | `"Release {tag}"` | commit subject; `{tag}` is replaced with the tag |

```toml
[release]
tag_prefix = "v"
version_file = "Cargo.toml"
changelog_file = "CHANGELOG.md"
commit = true
tag = true
commit_message = "Release {tag}"
```

### `[budget]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `session_usd` | float | unset | per-session spend cap in USD; turns stop once the cap is reached |
| `daily_usd` | float | unset | per-day spend cap in USD across all sessions |
| `warn_at` | array of floats | `[0.8]` | cap fractions that trigger threshold alerts, each at most once per session (e.g. `[0.5, 0.8, 0.95]`) |
| `ask_at` | float | unset | fraction of `session_usd` at which the turn stops and asks before continuing (between 0 and 1) |

```toml
[budget]
session_usd = 2.0
daily_usd = 10.0
warn_at = [0.5, 0.8, 0.95]
```

Each time spend crosses a `warn_at` fraction of a configured cap the TUI
prints a warning notice and tints the status-bar cost. When `ask_at` is set,
the turn stops once spend crosses that fraction of `session_usd` and asks the
user to confirm or raise the budget before continuing; at the cap the running
turn stops with a notice naming the cap. Raise `[budget] session_usd` or
`daily_usd` in `config.toml` to lift it. `tipple config set budget.warn_at
0.5,0.8,0.95` edits the thresholds (`none` restores the default `[0.8]`), and
`tipple config set budget.ask_at 0.85` sets the ask threshold (`none` clears
it).
The TUI `/usage` panel and `tipple usage` read the ledger to report totals
for today, the last days, and by model and provider.

### `[multi_repo]`

Repositories used by `tipple multi`.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `repos` | array of strings | `[]` | repository directories (absolute, or relative to the current directory) |
| `base` | string | unset | base branch for the pull requests opened in each repository |

```toml
[multi_repo]
repos = ["../api", "../web"]
base = "main"
```

### `[workspace]`

Points this machine at a shared team workspace folder (`tipple workspace`).

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `path` | string | unset | folder holding `workspace.toml`, `memory.md`, `permissions.toml`, `members.toml`, and `sessions/` |
| `user` | string | unset | member name used when checking workspace roles (falls back to `TIPPLE_WORKSPACE_USER`, then `$USER`) |

```toml
[workspace]
path = "/shared/team-workspace"
user = "alice"
```

`tipple workspace init <name>` writes this key for you; the default location
is `$XDG_STATE_HOME/tippletree/workspaces/<name>`.

### `[sync_server]`

Sync hub settings written by `tipple sync connect <url> <token>`.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `url` | string | unset | hub base URL, e.g. `http://hub.local:8787` |
| `token` | string | unset | bearer token the hub expects; a non-empty `TIPPLETREE_SYNC_TOKEN` overrides it for that run |
| `workspace` | string | `default` | workspace name the records are stored under |

```toml
[sync_server]
url = "http://hub.local:8787"
token = "…"
workspace = "team"
```

### `[sync]`

Settings and session sync through a git remote you own (`tipple sync`).

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `remote` | string | unset | git URL of the sync repository (set by `tipple sync remote <url>`) |
| `branch` | string | `main` | branch inside the sync repository |
| `settings` | bool | `true` | sync `config.toml`, `tui.toml`, `memory.md`, and the agents, commands, and skills folders |
| `sessions` | bool | `true` | sync session transcripts |

```toml
[sync]
remote = "git@github.com:me/tippletree-sync.git"
branch = "main"
settings = true
sessions = true
```

The synced copy of `config.toml` never carries credentials: `api_key`,
`bearer_token`, `github_token`, `linear_api_key`, `sync_server.token`, and MCP
`env`/`headers` values are written as `<redacted>`. Pulling merges the remote
settings into the local file and keeps the local secrets, and `secrets.toml` is
never synced.

### `[aliases]`

Command aliases: each entry maps a short name to the command line it expands
into before the CLI parses its arguments. Manage them with `tipple alias
list|set|rm`.

```toml
[aliases]
st = "stats --json"
cov = "config validate"
```

An alias name may not shadow a built-in command, and an alias that expands
into itself or into a loop (`a -> b -> a`) is rejected.

## `tui.toml`

Written by the settings overlay (`Ctrl+,`). Keys:

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `sidebar_width` | integer (20–60) | `38` | side panel width in columns |
| `mouse` | bool | `true` | mouse capture |
| `animations` | bool | `true` | shimmer and motion effects; `false` is reduced motion |
| `wrap` | bool | `true` | wrap long transcript lines |
| `notify` | bool | `true` | OSC 777 notification when a long turn ends or an approval is needed while unfocused |
| `notify_sound` | bool | `true` | ring the terminal bell with each notification |
| `notify_command` | string | empty | shell command run on each notification, with `TIPPLETREE_NOTIFY_TITLE` and `TIPPLETREE_NOTIFY_BODY` set |

## Markdown definition files

Agents, commands, and skills share the same shape: a folder (or markdown
file) with YAML frontmatter and a body.

```markdown
---
name: reviewer
description: Review the current diff
model: claude-sonnet-4-5   # optional, agents only
tools: [read, grep, glob]  # optional, agents only
---
Read the diff and report concrete issues.
```

- Agents live in `agents/<name>.md` and are selectable with `/agent <name>` or `tipple agent list`; see [agents.md](agents.md)
  or `tipple run --agent <name>`; a tool allowlist makes them read-only in
  practice.
- Command templates live in `commands/<name>.md`; `/name args` expands
  `$ARGUMENTS` and the body into a prompt.
- Skills live in `skills/<name>/SKILL.md`; run one with `/skill <name>` or
  `tipple skills show <name>`.

## Environment variables

| Variable | Effect |
| --- | --- |
| `ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, … (`<PROVIDER>_API_KEY`) | provider credentials, overriding config.toml |
| `TIPPLETREE_DEMO=1` | offline demo provider (same as `--demo`) |
| `TIPPLE_SAFE_MODE=1` | enable safe mode (same as `--safe`; `true`, `yes`, and `on` also work) |
| `TIPPLETREE_PROFILE=<name>` | use a config profile for this run (`none` disables profiles) |
| `TIPPLETREE_KEYCHAIN=off` | force the secure file secret store instead of the OS keychain |
| `TIPPLETREE_KEYCHAIN_PROGRAM` | keychain helper binary to invoke instead of `secret-tool`/`security` |
| `TIPPLETREE_SECRETS_FILE` | path of the fallback `secrets.toml` file |
| `TIPPLETREE_MOUSE=0` | disable mouse capture for this run |
| `TIPPLETREE_ANIMATIONS=0` | reduced motion for this run |
| `TIPPLE_TREE_IMAGE_PROTOCOL=kitty|sixel|off` (or `TIPPLETREE_IMAGE_PROTOCOL`) | force or disable inline image protocol detection |
| `TIPPLE_TREE_LANG=en|es|de|fr` (or `TIPPLETREE_LANG`) | TUI interface language, overriding `LC_ALL`/`LANG` |
| `TIPPLE_TREE_SCREEN_READER=1` (or `TIPPLETREE_SCREEN_READER`) | screen reader mode: high contrast, reduced motion, reply announcements |
| `NO_COLOR=1` | monochrome TUI theme (no colour codes; bold and underline kept) |
| `TIPPLE_TREE_THEME=<name>` (or `TIPPLETREE_THEME`) | TUI theme override (same as `--theme`) |
| `TIPPLETREE_NOTIFY_SOUND` | enable or disable the TUI notification sound for this run (`0`/`false` to mute) |
| `TIPPLETREE_GITHUB_API` (or `GITHUB_API_URL`) | GitHub API base URL for the issue tools, e.g. a GitHub Enterprise host |
| `TIPPLETREE_LINEAR_ENDPOINT` (or `LINEAR_ENDPOINT`) | Linear GraphQL endpoint for the issue tools |
| `XDG_CONFIG_HOME`, `XDG_STATE_HOME`, `HOME` | change where config and state are read and written |
