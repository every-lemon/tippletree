# Multi-repository orchestration walkthrough

`tipple multi` sends one prompt to several repositories, checks out a feature
branch in each, and links the pull requests it opens. This walkthrough runs a
task across two repositories from a workspace manifest, inspects the per-repo
outcomes, and then looks at them together in the combined dashboard.

## 1. Add a workspace manifest

```text
acme/
  .tippletree/repos.toml
  api/
  web/
```

```toml
[workspace]
name = "acme"
base = "main"
branch = "feature/retry-flag"

[[repo]]
name = "api"
path = "api"
role = "service"

[[repo]]
name = "web"
path = "web"
branch = "feature/web-retry"
role = "frontend"
```

Paths are resolved relative to the directory that holds `.tippletree/`.
`workspace.branch` is the default branch for every repository, `repo.branch`
overrides it for one, and `workspace.base` is the branch pull requests target.
Run this from anywhere inside `acme/` and the manifest is found upwards; pass
`--manifest <file>` to point at another one.

Check what the manifest resolves to:

```sh
tipple multi --list
# api  /repo/acme/api  branch=feature/retry-flag  current=main
# web  /repo/acme/web  branch=feature/web-retry  current=main
```

`tipple multi --list --json` prints the same fields as an array (`name`,
`path`, `branch`, `current_branch`, `exists`, `role`).

Without a manifest, list the repositories under `[multi_repo]` in
`config.toml` instead:

```toml
[multi_repo]
repos = ["../api", "../web"]
base = "main"
```

## 2. Run one prompt across the repositories

```sh
tipple multi "rename the retry flag to attempts"
```

With a manifest, `tipple multi` without `--repo` targets every manifest
repository. For each one it checks out the manifest branch (creating it from
`workspace.base` when it does not exist), runs the prompt with `tipple run`,
and then calls `tipple pr` to open a pull request titled from the prompt. Once
every repository has a pull request, each body gets a `### Linked pull
requests` list naming the others.

Pick repositories explicitly with `--repo`:

```sh
tipple multi "rename the retry flag to attempts" --repo api
tipple multi "drop the stale flag" --repo ../web
```

To run the prompt locally without opening pull requests, add `--no-pr`:

```sh
tipple multi "summarise the retry logic" --no-pr
# repo   branch              base  commit   state  pull request  error
# /repo/acme/api  feature/retry-flag  main  1234abc  ok     -             -
# /repo/acme/web  feature/web-retry  main  5678def  ok     -             -
# 2 repositories, 0 pull requests
# report: ~/.local/state/tippletree/multi/multi-report.md
```

A repository whose run exits non-zero is reported and skipped for pull request
creation; a branch that cannot be checked out is reported and skipped too.
`--json` emits the per-repository outcomes (`repo`, `branch`, `base`,
`commit`, `run_exit`, `pr_url`, `error`) and `--demo` uses the offline provider
for a dry run.

## 3. See the combined report

The same workspaces can be viewed together with the dashboard (add
`--no-issues` to skip the open-issue query):

```sh
tipple dashboard api web --no-issues
tipple dashboard api web --json > workspaces.json
tipple dashboard api web --html > workspaces.html
```

The text output lists each workspace's health, session activity, hotspots, and
recent sessions. To keep that view open in a browser on the same machine, run
`tipple dashboard serve` and open the printed token URL; see
[dashboard-serve.md](dashboard-serve.md).

See [docs/commands.md](../docs/commands.md#tipple-multi) for every flag and
[configuration.md](../docs/configuration.md#multi_repo) for the config keys.
