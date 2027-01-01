# Blame the commit (auto-bisect)

When a test or build fails, TippleTree can bisect git history to find the
commit that introduced the failure. Every candidate commit is checked out in
a throwaway `git worktree` under the temp directory and tested with your
command; the user's working tree, index, and branch are never touched and
worktrees are removed after each check.

## CLI

```sh
tipple bisect --test "cargo test -p my-crate my_test" 
tipple bisect --test "pytest tests/test_parser.py" --good v1.2.0 --bad HEAD
tipple bisect --test "npm test" --max-steps 12 --timeout-ms 60000 --json
```

| Flag | Meaning |
| --- | --- |
| `--test <CMD>` | shell command run in each candidate worktree; non-zero exit means the bad state |
| `--good <REV>` | known good revision; when omitted, first-parent history is walked back until the check passes |
| `--bad <REV>` | known bad revision (default `HEAD`) |
| `--max-steps <N>` | maximum commits tested (default 20) |
| `--timeout-ms <N>` | per-commit timeout in milliseconds (default 120000) |
| `--json` | print the full structured result |

The command first verifies the check fails at the bad revision, then binary
searches first-parent commits between good and bad. Output lists every tested
commit, the culprit commit (sha, subject, author, date), the culprit patch
(up to 4000 characters), and a `git revert <short>` hint. If the step budget
runs out first, the remaining candidate range is reported and the exit code is
1.

## Agent tool

The built-in `bisect` tool exposes the same search to the agent:

```json
{"test": "cargo test", "good": "HEAD~20", "bad": "HEAD", "max_steps": 12}
```

It uses the default tool permission (like `shell`), so sandbox and approval
rules apply. The result includes the culprit diff so the agent can explain the
change and offer a fix or a revert. When `found` is false, `candidates` lists
the untested commits.

## Safety

- No `git checkout`, `git bisect`, or ref mutation runs in the user's
  worktree: each check uses a detached worktree at a unique temp path.
- Worktrees are removed and pruned after every check, including on failure.
- A test that passes at the bad revision stops immediately with
  `nothing to bisect` instead of producing a bogus culprit.
