#!/usr/bin/env python3
"""Check the tipple binary against the budgets in perf/budgets.json.

Measures binary size, startup time, peak memory and the built-in perf
workloads, compares each against the checked-in budget, and prints a table.
With --gate the script exits non-zero when a metric is over budget or a
workload regressed past the threshold.
"""

import argparse
import json
import os
import statistics
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_BUDGET = ROOT / "perf" / "budgets.json"


def measure_startup_ms(binary: str, runs: int) -> float:
    samples = []
    for _ in range(runs):
        start = time.perf_counter()
        subprocess.run(
            [binary, "--version"],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            check=False,
        )
        samples.append((time.perf_counter() - start) * 1000.0)
    return statistics.median(samples)


def measure_peak_memory_kb(binary: str) -> int:
    proc = subprocess.Popen(
        [binary, "--version"],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    _, status, usage = os.wait4(proc.pid, 0)
    proc.returncode = os.waitstatus_to_exitcode(status)
    return int(usage.ru_maxrss)


def measure_workloads(binary: str, iterations: int) -> dict:
    result = subprocess.run(
        [binary, "perf", "run", "--iterations", str(iterations), "--json"],
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode != 0:
        raise SystemExit(
            f"perf-budget: `tipple perf run` failed: {result.stderr.strip()}"
        )
    payload = json.loads(result.stdout)
    return {
        sample["name"]: sample["ns_per_iter"] for sample in payload["run"]["samples"]
    }


def percent_delta(measured: float, budget: float) -> float:
    if budget <= 0:
        return 0.0
    return (measured - budget) / budget * 100.0


def format_delta(delta: float) -> str:
    return f"{delta:+.1f}%"


def format_bytes(size: int) -> str:
    return f"{size / (1024 * 1024):.1f} MiB"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--binary",
        default=str(ROOT / "target" / "release" / "tipple"),
        help="path to the tipple binary to measure",
    )
    parser.add_argument(
        "--budgets",
        default=str(DEFAULT_BUDGET),
        help="path to the budget file",
    )
    parser.add_argument("--runs", type=int, default=7, help="startup time runs")
    parser.add_argument(
        "--iterations",
        type=int,
        default=200,
        help="iterations per perf workload",
    )
    parser.add_argument("--json", action="store_true", help="print JSON")
    parser.add_argument(
        "--gate",
        action="store_true",
        help="exit non-zero when a metric is over budget",
    )
    args = parser.parse_args()

    binary = args.binary
    if not os.path.isfile(binary):
        raise SystemExit(f"perf-budget: binary not found: {binary}")

    budget_path = Path(args.budgets)
    budgets = {}
    if budget_path.is_file():
        budgets = json.loads(budget_path.read_text(encoding="utf-8"))
    workload_budgets = budgets.get("workloads", {})
    threshold_pct = float(budgets.get("workload_threshold_pct", 25.0))

    size_bytes = os.path.getsize(binary)
    startup_ms = measure_startup_ms(binary, args.runs)
    peak_memory_kb = measure_peak_memory_kb(binary)
    workloads = measure_workloads(binary, args.iterations)

    rows = []
    failures = []

    def add_row(name: str, unit: str, measured: float, budget, label: str):
        if budget is None:
            rows.append(
                {
                    "metric": name,
                    "measured": measured,
                    "budget": None,
                    "delta_pct": None,
                    "status": "no budget",
                    "unit": unit,
                    "display": label,
                }
            )
            return
        delta = percent_delta(measured, float(budget))
        limit = threshold_pct if name.startswith("workload ") else 0.0
        status = "ok" if delta <= limit else "over"
        if status == "over":
            failures.append(f"{name}: {label} vs budget {budget} ({format_delta(delta)})")
        rows.append(
            {
                "metric": name,
                "measured": measured,
                "budget": float(budget),
                "delta_pct": delta,
                "status": status,
                "unit": unit,
                "display": label,
            }
        )

    add_row(
        "binary_size_bytes",
        "bytes",
        float(size_bytes),
        budgets.get("binary_size_bytes"),
        format_bytes(size_bytes),
    )
    add_row(
        "startup_ms",
        "ms",
        startup_ms,
        budgets.get("startup_ms"),
        f"{startup_ms:.2f} ms",
    )
    add_row(
        "peak_memory_kb",
        "KiB",
        float(peak_memory_kb),
        budgets.get("peak_memory_kb"),
        f"{peak_memory_kb} KiB",
    )
    for name in sorted(workloads):
        value = workloads[name]
        add_row(
            f"workload {name}",
            "ns/iter",
            value,
            workload_budgets.get(name),
            f"{value:.0f} ns",
        )

    passed = not failures
    if args.json:
        print(json.dumps({"rows": rows, "passed": passed}, indent=2))
    else:
        header = f"{'metric':<32}{'measured':>14}{'budget':>14}{'delta':>10}  status"
        print(header)
        for row in rows:
            budget_text = (
                "n/a"
                if row["budget"] is None
                else (
                    format_bytes(int(row["budget"]))
                    if row["unit"] == "bytes"
                    else (
                        f"{row['budget']:.2f} ms"
                        if row["unit"] == "ms"
                        else (
                            f"{row['budget']:.0f} ns"
                            if row["unit"] == "ns/iter"
                            else f"{row['budget']:.0f} KiB"
                        )
                    )
                )
            )
            delta_text = (
                "-" if row["delta_pct"] is None else format_delta(row["delta_pct"])
            )
            print(
                f"{row['metric']:<32}{row['display']:>14}{budget_text:>14}"
                f"{delta_text:>10}  {row['status']}"
            )
        if failures:
            print("\nover budget:", file=sys.stderr)
            for failure in failures:
                print(f"  {failure}", file=sys.stderr)
        elif budgets:
            print(f"\nall metrics within budget (workload threshold {threshold_pct:g}%)")

    if args.gate and not passed:
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
