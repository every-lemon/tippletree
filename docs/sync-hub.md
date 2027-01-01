# Sync hub

Instead of a git remote, one machine can act as the sync hub for the others and
serve a token-authenticated workspace record store over HTTP.

```sh
tipple sync serve --port 8787 --token "$TIPPLETREE_SYNC_TOKEN" --storage ~/.tippletree/hub
tipple sync connect http://hub.local:8787 "$TIPPLETREE_SYNC_TOKEN"
tipple sync upload
tipple sync download
tipple sync records
```

| Command | Meaning |
| --- | --- |
| `tipple sync serve --port <p> --token <t> [--storage <dir>]` | serve the hub on `127.0.0.1:<port>`; the token can come from `--token` or `TIPPLETREE_SYNC_TOKEN` |
| `tipple sync connect <url> <token> [--workspace <name>]` | point this machine at a hub and store it in `[sync_server]` |
| `tipple sync upload` | send local settings and session records to the hub |
| `tipple sync download` | apply hub records locally, reporting conflicts |
| `tipple sync --json records` | list every record stored in the workspace with version, update time, and hash (`--json` is a `tipple sync` flag and goes before the subcommand) |
| `tipple sync --json conflicts` | list the hub's conflict history (last 200 lost updates) |

Downloaded records, conflict copies, and the sync state file are written to a
temp file beside the target and renamed into place, so an interrupted download
leaves the previous file intact instead of a truncated one.

The hub exposes `GET /v1/health`, `GET /v1/records?workspace=<name>`,
`GET /v1/conflicts?workspace=<name>`, and `PUT /v1/records?workspace=<name>`
with a JSON body carrying `path`, `content`, and `base_version`, and checks
the bearer token with a constant-time comparison so a wrong token cannot be
guessed byte by byte. When no git
`[sync] remote` is configured, `tipple sync`, `pull`, `push`, and `status` use
the hub; a configured git remote always wins. See
[commands.md](commands.md#tipple-sync) for the full sync surface and
[configuration.md](configuration.md) for `[sync_server]`.

## Org policy as code

The hub also carries the org policy document, as the record `policy/org.toml`
in the workspace. An admin writes `<config_dir>/policy/org.toml` and runs
`tipple sync upload`; every other machine gets it with `tipple sync download`
(or the two-way `tipple sync`), which writes it back to the same path. The
format and the precedence it joins with (org < project < user) are described in
[policy.md](policy.md#org-project-and-user-layers).
