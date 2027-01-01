---
name: release-notes
description: Draft release notes and a changelog entry for the commits since the last tag
---
1. Find the latest tag with `git describe --tags --abbrev=0`.
2. Read the commits since then with `git log <tag>..HEAD --oneline`.
3. Group user-visible changes under Added, Changed, Fixed, and Removed, and
   link each item to its pull request number when the subject has one.
4. Write the draft into CHANGELOG.md under `## Unreleased`, keeping existing
   entries and matching the surrounding markdown style.
5. Do not bump the version, commit, or tag unless you are asked to.
