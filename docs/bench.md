# Benchmarks

`tipple bench` scores several model routes on the same tasks and tells you
which route to put behind a role. It reuses eval suites ([evals.md](evals.md))
as the task set, so a repository's `.tippletree/evals/*.toml` files double as
that repo's benchmark.

## Scoring routes

```sh
tipple bench run core --models anthropic/claude-sonnet-4-5,ollama/qwen2.5-coder:7b
tipple bench run .tippletree/evals/team.toml \
  --models openai/gpt-5,anthropic/claude-sonnet-4-5 \
  --role coder --filter write
tipple bench run core --models ollama/qwen2.5-coder:7b --demo --json
```

- The suite argument resolves exactly like `tipple eval run`: a file path, a
  `.tippletree/evals/<name>.toml` suite, or a built-in (`core`, `prompts`).
  It defaults to `core` when omitted.
- `--models` takes a comma-separated list of `provider/model` routes. The
  provider part must be a known provider name; a bare model id uses
  `general.default_provider`.
- Every route runs the full suite (or the cases matching `--filter`) in fresh
  temporary workspaces through the normal agent loop, exactly like
  `tipple eval run`.
- Each route is scored on cases passed, average case duration, tokens, and
  cost. Rank order is pass rate first, then lower cost, then faster runtime.
- Runs are saved under `<state dir>/bench/<id>.json`; `--no-save` skips that.
- `--json` prints only the run object on stdout; the `saved: …` and
  `roles.<role>: set to …` notes go to stderr so the output stays parseable.

## Reading results

```text
bench bench-1798790000000 (suite core · role coder, 2 routes)
route                              passed      avg       tokens      cost
ollama/qwen2.5-coder:7b              2/2      1.4s        3100/380          -
anthropic/claude-sonnet-4-5          1/2      3.8s        4200/520    $0.0142
best: ollama/qwen2.5-coder:7b (100% pass)
```

```sh
tipple bench report                 # newest saved run
tipple bench report bench-1798790000000 --json
```

## Picking a route per role

`tipple bench pick` reads a run and selects the highest scoring route for a
role. Roles are the `[roles]` names: `planner`, `coder`, `summariser`,
`subagent`, and `reviewer`.

```sh
tipple bench pick --role coder
tipple bench pick --role coder --apply
tipple bench pick --role planner --run bench-1798790000000 --json
```

Without `--apply` nothing is written. With `--apply` the pick is stored as
`roles.<role>.provider` and `roles.<role>.model` in `config.toml`, so role
routing sends that role's work to the measured winner. `--role` defaults to
the role recorded on the run with `bench run --role`, and `--run` defaults to
the newest saved run.

`tipple bench run --role coder --apply` does the run and the write in one
step, which is the usual loop when trying to improve a role:

```sh
tipple bench run core \
  --models ollama/qwen2.5-coder:7b,anthropic/claude-sonnet-4-5 \
  --role coder --apply
```

## Exit codes

`bench run` exits 0 when it produced a comparison and non-zero for invalid
input (unknown role, empty route list, unreadable suite, unknown run id).
