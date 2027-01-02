# Profiling and performance baselines

`tipple perf` times a fixed set of hot-path workloads, keeps named baselines
under the state directory, and fails when a change pushes a workload past a
threshold. Every number comes from a real run in the current process; nothing
is estimated.

## Timing hot paths

```sh
tipple perf run
tipple perf run --iterations 500 --filter line_diff
```

The workloads are deterministic functions the tree runs on every turn:
commit-subject analysis, prompt-injection scanning, line diffing, output
truncation, and test-path classification. Each one runs `--iterations` times
(default 200) and is reported as nanoseconds per iteration.

## Recording and checking a baseline

```sh
tipple perf run --save-baseline main
tipple perf run --baseline main --threshold 10
```

- `--save-baseline <label>` writes the run to `<state dir>/perf/<label>.json`.
- `--baseline <label>` (default `main`) compares against that stored run.
- `--threshold <pct>` (default 10) is the largest slowdown that still passes.
  A workload more than that percentage slower than its baseline is reported as
  `regressed`, the command prints the regressed workloads on stderr, and it
  exits with code 1 so CI or a pre-push hook can gate on it.
- Workloads only in the baseline are listed as `missing`, and new ones as
  `new`; neither fails the run.
- `--json` prints one object with `run`, `comparison`, `saved`, and `passed`.

```text
$ tipple perf run --baseline main
perf run current (200 iterations, 5 workloads)
workload                            ns/iter    us/1000
line_diff                            41200.0      41.20
commit_subject_analysis               9100.0       9.10
...

compare main -> current (threshold 10%)
workload                          baseline        current      delta  status
commit_subject_analysis             8500.0         9100.0     +7.1%  ok
line_diff                          41000.0        41200.0     +0.5%  ok
no regressions above 10% (0 improved)
```

```sh
tipple perf list
tipple perf list --json
```

`tipple perf list` prints the stored baselines with their iteration count and
workload count.

## Naming the hottest functions

```sh
tipple perf sample
tipple perf sample -- cargo build
tipple perf sample --iterations 50 --top 5
```

`tipple perf sample [-- <command>]` reports what a run spends its time in:

- With a command, it records the command with `perf record -F 99 -g` and reads
  the top symbols from `perf report`, showing each symbol's share of samples.
- When `perf` is missing or the kernel refuses unprivileged profiling
  (`perf_event_paranoid`), it says why and falls back to the timing wrapper:
  the wrapped command is timed end to end and the built-in workloads are
  ranked by share, so the hottest functions are still named.
- Without a command, the timing wrapper profiles the built-in workloads
  directly, which needs no kernel privileges and works in CI.

`--top <n>` (default 8) caps how many functions are printed, and `--json`
prints the mode (`perf` or `timing-wrapper`), the fallback reason when there is
one, the wrapped command's wall time, and the ranked functions.

See [commands.md](commands.md) for the full flag list and
[bench.md](bench.md) for `tipple bench`, which scores model routes instead.

## Performance budgets in CI

`perf/budgets.json` holds the checked-in budgets the `performance budgets` CI
job compares a release build against:

| Field | Meaning |
| --- | --- |
| `binary_bytes` | largest accepted size of the release `tipple` binary |
| `startup_ms` | largest accepted median wall time of `tipple --version` |
| `rss_kb` | largest accepted peak resident memory of that process |
| `regression_pct` | allowed slowdown for each hot-path workload |
| `workloads` | ns/iter baseline for each `tipple perf run` workload |

The job builds `tipple` in release mode and runs

```sh
python3 scripts/perf-budget.py --binary target/release/tipple
```

which prints one row per metric (`actual`, `budget`, `status`) and always
exits 0 unless `--gate` is passed. The job is informative today: it reports the
numbers on every pull request and does not block a merge. `--json` prints the
same rows as an object.

To take a fresh baseline or raise a budget, run `tipple perf run --json` and
the script with the same binary, then commit the new numbers in
`perf/budgets.json`. A budget change is a deliberate edit in review, never an
automatic bump.
