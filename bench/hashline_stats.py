"""Summarize hashline CSVs. Each observation is one complete corpus sweep."""

import argparse
import csv
import statistics
from collections import defaultdict


def summarize(path, unit):
    totals = defaultdict(lambda: defaultdict(int))
    counts = defaultdict(int)
    latency = []
    with open(path, newline="") as source:
        for row in csv.DictReader(source):
            lines = int(row["lines"])
            ns = int(row["ns"])
            latency.append(ns / 1e6)
            group = "<1000" if lines < 1000 else "1000-2999" if lines < 3000 else ">=3000"
            for key in ("all", group):
                totals[key][row["sample"]] += ns
                counts[key] += 1
    print(path)
    print(
        f"per {unit} p50={statistics.median(latency):.3f} ms  "
        f"p99={statistics.quantiles(latency, n=100, method='inclusive')[-1]:.3f} ms"
    )
    for key, samples in sorted(totals.items()):
        ms = [ns / 1e6 for ns in samples.values()]
        print(
            f"{key:>10}  {counts[key] // len(ms):3} files  n={len(ms)}  "
            f"median={statistics.median(ms):.3f} ms  "
            f"variance={statistics.pvariance(ms):.3f} ms²  "
            f"CV={statistics.pstdev(ms) / statistics.mean(ms):.2%}"
        )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--history", action="store_true", help="each row times a full history")
    parser.add_argument("files", nargs="+")
    args = parser.parse_args()
    for filename in args.files:
        summarize(filename, "history" if args.history else "edit")
