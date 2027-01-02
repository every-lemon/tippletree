# Patch tool: review-first atomic edits

The `patch` built-in tool applies a unified diff with three guarantees the
older `apply_patch` loop did not give: the change is reviewed before anything
is written, every hunk is checked for conflicts first, and a multi-file patch
changes either all of its files or none of them.

## Review before applying

`apply` defaults to `false`, so a plain call only plans and renders the change:

```json
{"patch": "--- a/src/parse.rs\n+++ b/src/parse.rs\n@@ -1,2 +1,2 @@\n fn parse() {}\n-old();\n+new();\n"}
```

The response lists each file with its action and line counts, then the
resulting diff:

```
update src/parse.rs (+1 -1)
--- a/src/parse.rs
+++ b/src/parse.rs
 fn parse() {}
-old();
+new();
run again with "apply": true to write these changes
```

Nothing on disk changes until the same patch is sent with `"apply": true`.

## Dry run

`"dry_run": true` computes the plan and shows the same diff with no writes,
even when `"apply": true` is also set:

```
dry run: 1 file(s) would change; nothing written
update src/parse.rs (+1 -1)
--- a/src/parse.rs
+++ b/src/parse.rs
 fn parse() {}
-old();
+new();
run again without "dry_run" and with "apply": true to write these changes
```

Conflicts are still reported exactly as in review mode.

## Conflict detection

Every file is planned in memory first. The patch is refused, with no writes at
all, when any file has a conflict:

- hunk context does not match the current file (`hunk context not found`)
- an update or delete target is missing (`file not found`)
- an `add` or `rename` target already exists (`file already exists`)
- the file changed since the agent last read it (stale-read protection)
- a path escapes the sandbox

```
patch conflicts; no files were changed:
src/other.rs: hunk context not found
```

`"force": true` bypasses the stale-read check and lets an add or rename
overwrite an existing target.

## Atomic apply and rollback

With `"apply": true` the plan is executed step by step: writes and deletes for
adds, updates, renames (write the new path, then remove the old one), and
deletes. If any step fails (for example the target is a directory or a read-only
path), every step already performed is undone — written files are restored to
their previous content or removed, deleted and renamed files are put back — and
the tool reports:

```
patch failed: blocked.txt: Is a directory (os error 21); rolled back 1 step(s), no files changed
```

Successful patches return `applied N file(s) (M step(s))` followed by the same
review that a preview shows.

## Arguments

| Argument | Meaning |
| --- | --- |
| `patch` | unified diff text (required) |
| `apply` | `true` writes the change; `false` (default) returns the review only |
| `dry_run` | `true` computes and shows the diff with no writes; wins over `apply` |
| `force` | bypass stale-read protection and overwrite existing add/rename targets |

The tool defaults to `allow`, like `apply_patch`. The loop treats `patch` like
`write`, `edit`, and `apply_patch`: file checkpoints are captured before it
runs, and auto diagnostics, Rust checks, and lint results are appended to its
output when enabled.

## Relationship to `apply_patch`

`apply_patch` remains available as the quick single-pass apply the model has
used all along, and it accepts `"dry_run": true` too: it plans every file and
reports `would add/update/rename/delete <path>` lines without writing. Use
`patch` when a diff spans several files, when the change should be reviewed
first, or when a partial apply would leave the tree inconsistent.
