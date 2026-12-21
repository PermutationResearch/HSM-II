#!/usr/bin/env python3
"""Prepare public LongMemEval DYLAN candidate IDs for the isolated Rust evaluation."""

import argparse
import hashlib
import json
import math
import struct
import subprocess
import tempfile
import time
from pathlib import Path


def write_vectors(path, vectors):
    with path.open("wb") as output:
        for vector in vectors:
            norm = math.sqrt(sum(value * value for value in vector))
            if not math.isfinite(norm) or norm == 0:
                raise ValueError("vectors must have finite nonzero norms")
            output.write(struct.pack("<i", len(vector)))
            output.write(
                struct.pack(f"<{len(vector)}f", *(value / norm for value in vector))
            )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dylan", type=Path, required=True)
    parser.add_argument("--embeddings", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--k", type=int, default=200)
    parser.add_argument("--ef", type=int, default=200)
    args = parser.parse_args()
    if args.output.exists() or args.k < 1 or args.ef < args.k:
        parser.error("output must be new and ef must be at least k >= 1")
    raw = args.embeddings.read_bytes()
    data = json.loads(raw)
    sessions, queries = sorted(data["sessions"]), sorted(data["queries"])
    if args.k > len(sessions):
        parser.error("k exceeds the corpus size")
    with tempfile.TemporaryDirectory(prefix="dylan-eval-") as directory:
        work = Path(directory)
        write_vectors(work / "base.fvecs", (data["sessions"][key] for key in sessions))
        write_vectors(work / "query.fvecs", (data["queries"][key] for key in queries))
        (work / "base.csv").write_text("1\n" * len(sessions))
        (work / "query.csv").write_text("1\n" * len(queries))
        cli = str(args.dylan.resolve(strict=True))
        started = time.perf_counter()
        subprocess.run(
            [
                cli,
                "build",
                "--vectors",
                str(work / "base.fvecs"),
                "--labels",
                str(work / "base.csv"),
                "--label-num",
                "1",
                "--capacity",
                str(len(sessions)),
                "--output",
                str(work / "index.ind3"),
            ],
            check=True,
            capture_output=True,
            text=True,
        )
        build_seconds = time.perf_counter() - started
        started = time.perf_counter()
        subprocess.run(
            [
                cli,
                "search",
                "--index",
                str(work / "index.ind3"),
                "--vectors",
                str(work / "query.fvecs"),
                "--labels",
                str(work / "query.csv"),
                "--match",
                "containment",
                "--k",
                str(args.k),
                "--ef",
                str(args.ef),
                "--output",
                str(work / "hits.tsv"),
            ],
            check=True,
            capture_output=True,
            text=True,
        )
        search_seconds = time.perf_counter() - started
        candidates = {key: [] for key in queries}
        for line in (work / "hits.tsv").read_text().splitlines():
            fields = line.split("\t")
            if len(fields) >= 3 and fields[0].isdigit():
                candidates[queries[int(fields[0])]].append(sessions[int(fields[1])])
        if any(
            len(ids) != args.k or len(set(ids)) != args.k for ids in candidates.values()
        ):
            raise ValueError("DYLAN did not return k unique candidates for every query")
        result = {
            "embeddings_sha256": hashlib.sha256(raw).hexdigest(),
            "dimensions": data["dimensions"],
            "k": args.k,
            "ef": args.ef,
            "build_seconds": build_seconds,
            "batch_search_seconds": search_seconds,
            "candidates": candidates,
        }
        with args.output.open("x") as output:
            json.dump(result, output)
            output.write("\n")


if __name__ == "__main__":
    main()
