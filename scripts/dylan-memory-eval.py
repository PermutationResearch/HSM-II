#!/usr/bin/env python3
"""Compare DYLAN with its exact scan on historical benchmark embeddings.

This does not connect to Company OS or measure its production search path.
"""
import argparse
import hashlib
import json
import math
import statistics
import struct
import subprocess
import tempfile
import time
from pathlib import Path


def run(command):
    start = time.perf_counter()
    subprocess.run(command, check=True, capture_output=True, text=True)
    return time.perf_counter() - start


def write_input(vectors, path, labels_path, dimension):
    with path.open("wb") as output, labels_path.open("w") as labels:
        for i, vector in enumerate(vectors.values()):
            if len(vector) < dimension:
                raise ValueError("embedding has fewer dimensions than requested")
            vector = vector[:dimension]
            norm = math.sqrt(sum(value * value for value in vector))
            if not math.isfinite(norm) or norm == 0:
                raise ValueError("embedding must have a finite, nonzero norm")
            output.write(struct.pack("<i", dimension))
            output.write(struct.pack(f"<{dimension}f", *(value / norm for value in vector)))
            # Synthetic labels provide a repeatable filter; they are not real metadata.
            labels.write(f"{1 + i % 10}\n")


def read_hits(path):
    hits = {}
    for line in path.read_text().splitlines():
        fields = line.split("\t")
        if len(fields) >= 3 and fields[0].isdigit():
            hits.setdefault(int(fields[0]), []).append(int(fields[1]))
    return hits


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dylan", type=Path, required=True, help="path to the authors' CLI")
    parser.add_argument("--embeddings", type=Path, required=True, help="historical benchmark JSON")
    parser.add_argument("--dimension", type=int, default=768)
    parser.add_argument("--repeats", type=int, default=3, help="timed runs after one warm-up")
    args = parser.parse_args()
    if args.dimension <= 0 or args.repeats <= 0:
        parser.error("dimension and repeats must be positive")
    executable = str(args.dylan.resolve(strict=True))
    raw = args.embeddings.read_bytes()
    data = json.loads(raw)
    with tempfile.TemporaryDirectory(prefix="dylan-memory-eval-") as directory:
        work = Path(directory)
        for kind in ("sessions", "queries"):
            write_input(data[kind], work / f"{kind}.fvecs", work / f"{kind}.csv", args.dimension)
        index = work / "index.ind3"
        build_seconds = run([executable, "build", "--vectors", str(work / "sessions.fvecs"),
                             "--labels", str(work / "sessions.csv"), "--label-num", "10",
                             "--capacity", str(len(data["sessions"])), "--output", str(index)])
        common = [executable, "search", "--index", str(index), "--vectors", str(work / "queries.fvecs"),
                  "--labels", str(work / "queries.csv"), "--match", "containment", "--k", "10"]
        results, truth = {}, None
        for name, option in (("exact", ["--exact", "1"]), ("ef32", ["--ef", "32"]),
                             ("ef64", ["--ef", "64"]), ("ef128", ["--ef", "128"])):
            output = work / f"{name}.tsv"
            elapsed = [run(common + option + ["--output", str(output)]) for _ in range(args.repeats + 1)]
            hits = read_hits(output)
            if len(hits) != len(data["queries"]) or any(len(row) != 10 for row in hits.values()):
                raise ValueError(f"{name}: expected ten hits per query")
            results[name] = {"median_batch_seconds": statistics.median(elapsed[1:]),
                             "batch_seconds": elapsed[1:]}
            if truth is None:
                truth = hits
            else:
                if hits.keys() != truth.keys():
                    raise ValueError("query IDs differ from exact baseline")
                results[name]["recall_at_10"] = sum(
                    len(set(hits[q]) & set(truth[q])) / 10 for q in truth
                ) / len(truth)
        print(json.dumps({"scope": "DYLAN CLI versus DYLAN exact scan; not Company OS end-to-end",
                          "embeddings_sha256": hashlib.sha256(raw).hexdigest(),
                          "sessions": len(data["sessions"]), "queries": len(data["queries"]),
                          "dimension": args.dimension, "labels": "synthetic, ten equal groups",
                          "build_seconds": build_seconds, "index_bytes": index.stat().st_size,
                          "results": results}, indent=2))


if __name__ == "__main__":
    main()
