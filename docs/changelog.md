# Changelog entries

Every user-visible change adds a bullet near the top of `CHANGELOG.md`, so two
branches opened at the same time conflict there on almost every merge into
main. `.gitattributes` marks the file with git's built-in `union` merge driver:

```
CHANGELOG.md merge=union
```

The driver ships with git, so no per-clone configuration is needed. A plain
`git merge origin/main` (or a rebase) keeps both sides' bullets instead of
stopping on a conflict, and git records the result as a normal merge — nothing
extra to run.

Review the merged result after the merge: a union keeps every line from both
sides, so delete the duplicate bullet if both branches added the same one.
Keep each entry on the lines you wrote, do not reorder or rewrap another
contributor's entry, and do not hand-resolve a `CHANGELOG.md` conflict the
driver already handled.

Release steps that rewrite the file — `tipple release --apply` and the
checklist in [release.md](release.md) — are unaffected: the driver only runs
when two branches touch the same region.
