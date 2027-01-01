# File-level undo tree

`tipple undo-tree` records the whole workspace at the end of every agent turn
and lets you list those turns, inspect what each turn changed, and push a single
file or the entire tree back to any earlier turn.

Unlike `tipple undo`, which reverts one file checkpoint per `write`/`edit` tool
call, the undo tree keeps one snapshot per turn: every turn is a node you can
diff against its predecessor and restore from.

## How turns are captured

The agent loop captures the workspace at the end of each turn (and once more
when the run finishes), so a session's undo tree shows what the tree looked
like after each turn. Files are stored content-addressed under
`<state>/undo-tree/blobs/`, so unchanged files are not copied twice and turns
stay cheap.

Captured files exclude VCS and build directories (`.git`, `node_modules`,
`target`, `.tipple`) and files larger than 1 MiB.

An undo tree is kept per session under `<state>/undo-tree/<session>.json`.

## Commands

| Command | Meaning |
| --- | --- |
| `tipple undo-tree [--session <id>] list [--json]` | List captured turns (turn number, timestamp, file count, label) |
| `tipple undo-tree [--session <id>] diff --turn <n> [--path <file>] [--json]` | Show the files a turn changed, or a line diff for one file |
| `tipple undo-tree [--session <id>] restore --turn <n> [--path <file>] [--force] [--cwd <dir>] [--json]` | Restore one file or the whole tree to that turn |
| `tipple undo-tree [--session <id>] capture [<label>] [--cwd <dir>]` | Capture the workspace as a new turn by hand |

`--session` defaults to the most recent session. `--cwd` on `restore` and
`capture` defaults to the current directory.

```sh
tipple undo-tree list
tipple undo-tree diff --turn 3
tipple undo-tree diff --turn 3 --path src/lib.rs
tipple undo-tree restore --turn 2
tipple undo-tree restore --turn 2 --path src/lib.rs
tipple undo-tree capture "before refactor"
```

## Conflicts

A restore never silently overwrites work:

- If a file's content on disk still matches the last recorded turn, it is
  restored to the target turn's content.
- If the file changed on disk after the last recorded turn, the restore stops
  and reports a conflict for that path with a non-zero exit code, and nothing is
  written.
- `--force` overwrites regardless of those later edits.
- Restoring a single file with `--path` leaves every other file untouched.

A successful restore records a fresh turn labelled `restore to turn <n>`, so
the tree stays consistent and restoring the same turn again is a no-op that
reports the files as already matching.
