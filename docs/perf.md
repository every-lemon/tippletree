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
one, the wrapped command's wall time, and the ranked functions. When the
wrapped command exits non-zero, `tipple perf sample` exits with its status in
both text and JSON modes.

See [commands.md](commands.md) for the full flag list and
[bench.md](bench.md) for `tipple bench`, which scores model routes instead.

## Performance budgets

`perf/budgets.json` holds the checked-in budgets for the release binary: its
size, the median wall time of `tipple --version`, the peak resident memory of
that process, and a baseline for every `tipple perf run` workload.

`scripts/perf-budget.py` measures each of them against the budgets and prints
a table:

```sh
cargo build --release -p tipple-cli --bin tipple
python3 scripts/perf-budget.py --binary target/release/tipple
```

- Size, startup time and peak memory pass while they stay at or under budget.
- A workload passes while it stays within `workload_threshold_pct` (default
  25%) of its recorded baseline; a fixed budget is too noisy for a tight
  regression check on shared runners.
- `--gate` exits non-zero when any metric is over budget so a workflow can
  block on it; without it the script only reports.
- `--json` prints the same rows as one object, and `--runs` / `--iterations`
  tune how many samples are taken.

The `Performance budgets (informative)` step in CI builds the release binary
and runs the script with `--gate` and `continue-on-error`, so a regression is
visible on the pull request without blocking it. Raising a budget is a
deliberate edit to `perf/budgets.json` in the same pull request that needs it.

The checked-in baselines were recorded on the `ubuntu-latest` runner from that
step:

| Metric | Budget | Recorded baseline |
| --- | --- | --- |
| binary size | 56 MiB | 53.4 MiB |
| `tipple --version` startup | 4 ms | 2.81 ms |
| peak RSS | 20 MiB | 17,424 KiB |
| `commit_subject_analysis` | 25% over baseline | 5,650 ns/iter |
| `injection_scan` | 25% over baseline | 2,474 ns/iter |
| `line_diff` | 25% over baseline | 3,430 ns/iter |
| `test_path_classification` | 25% over baseline | 5,463 ns/iter |
| `truncate_output` | 25% over baseline | 3,157 ns/iter |
