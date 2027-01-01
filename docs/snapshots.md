# Workspace snapshots

Snapshots fork the workspace filesystem so a risky command can be rolled back.
Unlike file checkpoints, which record the prior content of individual files
touched by `write`, `edit`, and `apply_patch`, a snapshot captures the whole
workspace tree (minus build and VCS directories) and can restore it as a unit.

## Automatic snapshots before risky commands

With `[tools.snapshot] auto_before_risky` enabled (the default), the agent
loop takes a snapshot before running a `shell` command that matches a
destructive pattern, such as `rm`, `mv`, `git reset`, `git clean`,
`git checkout`, `git rebase`, `git stash`, package-install commands
(`npm install`, `pip install`, `cargo update`), or `chmod`/`chown`.

The tool result for that command gets a note:

```
[snapshot 19a1b2c3-1234-00] workspace snapshot created before this command; restore with snapshot action restore id=19a1b2c3-1234-00
```

The agent can then roll the workspace back through the `snapshot` tool, or the
person can restore it from the CLI.

## `snapshot` tool

The built-in `snapshot` tool (default permission `allow`) takes:

| Argument | Meaning |
| --- | --- |
| `action` | `create`, `list`, `restore`, or `delete` |
| `label` | optional label for `create` |
| `id` | snapshot id for `restore` or `delete` |

```json
{"action": "create", "label": "before refactor"}
{"action": "list"}
{"action": "restore", "id": "19a1b2c3-1234-00"}
{"action": "delete", "id": "19a1b2c3-1234-00"}
```

## CLI

```sh
tipple snapshot list
tipple snapshot create "before migration" --cwd .
tipple snapshot restore 19a1b2c3-1234-00 --cwd .
tipple snapshot delete 19a1b2c3-1234-00
```

Restoring writes back every file captured in the snapshot that changed, and
removes files that were created after the snapshot. Directories skipped when
the snapshot was taken (`.git`, `node_modules`, `target`, `.tipple`, `.venv`,
`__pycache__`, `.next`, `dist`, `build`, `.cache`) are left untouched.

Snapshots live under `$XDG_STATE_HOME/tippletree/snapshots/<id>/` with a
`meta.json` and a `files/` copy of the workspace.

## Configuration

`[tools.snapshot]` in `config.toml`:

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `auto_before_risky` | bool | `true` | snapshot before destructive shell commands |
| `max_files` | integer | `2000` | maximum files copied into one snapshot |
| `max_bytes` | integer | `52428800` | maximum total bytes copied into one snapshot |

Snapshots exceeding a limit are marked truncated and capture only the files
that fit; restore still works for the captured files.
