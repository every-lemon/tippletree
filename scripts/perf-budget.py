#!/usr/bin/env python3
"""Check the performance budgets in perf/budgets.json against a release binary.

Measures the binary size, the wall time of `tipple --version` (median of
--runs), the peak RSS of that process and every hot-path workload reported by
`tipple perf run --json`, then compares each number with the committed budget.

Exit codes: 0 all within budget, 1 a budget is exceeded with --gate, 2 the
measurement could not run.
"""

import argparse
import json
import os
import statistics
import subprocess
import sys
import time

DEFAULT_BUDGETS = "perf/budgets.json"


def measure_startup(binary, runs):
    """Return (median_ms, max_rss_kb) for `binary --version`."""
    samples = []
    rss = 0
    for _ in range(runs):
        before = resource_children_rss()
        start = time.perf_counter()
        proc = subprocess.run(
            [binary, "--version"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL
        )
        elapsed = (time.perf_counter() - start) * 1000.0
        after = resource_children_rss()
        rss = max(rss, after, before)
        if proc.returncode != 0:
            raise SystemExit(f"perf-budget: {binary} --version exited {proc.returncode}")
        samples.append(elapsed)
    return statistics.median(samples), rss


def resource_children_rss():
    try:
        import resource

        return int(resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss)
    except Exception:
        return 0


def measure_workloads(binary, iterations):
    proc = subprocess.run(
        [binary, "perf", "run", "--iterations", str(iterations), "--json"],
        capture_output=True,
        text=True,
    )
    if proc.returncode not in (0, 1):
        raise SystemExit(f"perf-budget: perf run failed: {proc.stderr.strip()}")
    payload = json.loads(proc.stdout)
    samples = payload.get("run", {}).get("samples", [])
    return {sample["name"]: float(sample["ns_per_iter"]) for sample in samples}


def check(name, actual, budget, higher_is_better=False):
    if budget is None:
        return {"name": name, "actual": actual, "budget": None, "status": "baseline"}
    ok = actual >= budget if higher_is_better else actual <= budget
    return {
        "name": name,
        "actual": actual,
        "budget": budget,
        "status": "ok" if ok else "over",
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", default="target/release/tipple")
    parser.add_argument("--budgets", default=DEFAULT_BUDGETS)
    parser.add_argument("--runs", type=int, default=7)
    parser.add_argument("--iterations", type=int, default=50)
    parser.add_argument("--gate", action="store_true", help="exit 1 when a budget is exceeded")
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args()

    if not os.path.isfile(args.binary):
        print(f"perf-budget: missing binary {args.binary}", file=sys.stderr)
        return 2
    with open(args.budgets, "r", encoding="utf-8") as handle:
        budgets = json.load(handle)

    startup_ms, rss_kb = measure_startup(args.binary, args.runs)
    rows = [
        check("binary_bytes", os.path.getsize(args.binary), budgets.get("binary_bytes")),
        check("startup_ms", round(startup_ms, 2), budgets.get("startup_ms")),
        check("rss_kb", rss_kb, budgets.get("rss_kb")),
    ]
    threshold = float(budgets.get("regression_pct", 10.0))
    baselines = budgets.get("workloads", {})
    for name, ns in sorted(measure_workloads(args.binary, args.iterations).items()):
        baseline = baselines.get(name)
        if baseline is None:
            rows.append(
                {"name": f"workload {name}", "actual": ns, "budget": None, "status": "baseline"}
            )
            continue
        limit = float(baseline) * (1.0 + threshold / 100.0)
        rows.append(
            {
                "name": f"workload {name}",
                "actual": ns,
                "budget": limit,
                "status": "ok" if ns <= limit else "over",
            }
        )

    over = [row for row in rows if row["status"] == "over"]
    if args.json:
        print(json.dumps({"rows": rows, "passed": not over}, indent=2))
    else:
        print(f"{'metric':<32} {'actual':>14} {'budget':>14}  status")
        for row in rows:
            actual = row["actual"]
            budget = "-" if row["budget"] is None else f"{row['budget']:.0f}"
            print(f"{row['name']:<32} {actual!s:>14} {budget:>14}  {row['status']}")
        print("performance budgets passed" if not over else f"{len(over)} budget(s) exceeded")
    return 1 if over and args.gate else 0


if __name__ == "__main__":
    sys.exit(main())
