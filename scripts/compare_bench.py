#!/usr/bin/env python3
"""Compare benchmark result documents and enforce regression budgets."""

from __future__ import annotations

import argparse
import json
import math
import os
import sys
from pathlib import Path
from typing import Any, Optional


class InputError(Exception):
    pass


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", required=True, type=Path)
    parser.add_argument("--head", required=True, type=Path)
    parser.add_argument(
        "--threshold",
        type=float,
        default=os.environ.get("PERF_FAIL_THRESHOLD", "0.10"),
    )
    parser.add_argument("--min-samples", type=int, default=20)
    parser.add_argument("--max-cv", type=float, default=0.15)
    parser.add_argument("--markdown", required=True, type=Path)
    parser.add_argument("--json-out", required=True, type=Path)
    return parser.parse_args()


def read_document(path: Path) -> dict[str, Any]:
    try:
        document = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as error:
        raise InputError(f"cannot read {path}: {error}") from error
    if not isinstance(document, dict) or document.get("schema_version") != 1:
        raise InputError(f"{path}: expected schema_version 1")
    metrics = document.get("metrics")
    if not isinstance(metrics, list) or not metrics:
        raise InputError(f"{path}: metrics must be a non-empty array")
    return document


def metric_map(document: dict[str, Any], path: Path) -> dict[str, dict[str, Any]]:
    mapped = {}
    for index, metric in enumerate(document["metrics"]):
        if not isinstance(metric, dict):
            raise InputError(f"{path}: metric {index} must be an object")
        name = metric.get("name")
        if not isinstance(name, str) or not name:
            raise InputError(f"{path}: metric {index} has no valid name")
        if name in mapped:
            raise InputError(f"{path}: duplicate metric {name!r}")
        for field in ("value", "stddev"):
            value = metric.get(field)
            if not isinstance(value, (int, float)) or not math.isfinite(value):
                raise InputError(f"{path}: {name}.{field} must be finite")
        if metric["value"] < 0:
            raise InputError(f"{path}: {name}.value must not be negative")
        if metric["stddev"] < 0:
            raise InputError(f"{path}: {name}.stddev must not be negative")
        if not isinstance(metric.get("samples"), int) or metric["samples"] < 1:
            raise InputError(f"{path}: {name}.samples must be a positive integer")
        if not isinstance(metric.get("unit"), str) or not metric["unit"]:
            raise InputError(f"{path}: {name}.unit must be a non-empty string")
        if not isinstance(metric.get("higher_is_better"), bool):
            raise InputError(f"{path}: {name}.higher_is_better must be boolean")
        regression_budget = metric.get("regression_budget")
        if regression_budget is not None and (
            isinstance(regression_budget, bool)
            or not isinstance(regression_budget, (int, float))
            or not math.isfinite(regression_budget)
            or regression_budget < 0
        ):
            raise InputError(f"{path}: {name}.regression_budget must be finite and non-negative")
        mapped[name] = metric
    return mapped


def coefficient_of_variation(metric: dict[str, Any]) -> float:
    value = abs(float(metric["value"]))
    stddev = float(metric["stddev"])
    if value == 0:
        return 0.0 if stddev == 0 else math.inf
    return stddev / value


def fmt_value(metric: Optional[dict[str, Any]]) -> str:
    if metric is None:
        return "missing"
    return f"{float(metric['value']):,.1f} {metric['unit']}"


def compare(args: argparse.Namespace) -> tuple[bool, str, dict[str, Any]]:
    if args.threshold < 0 or args.min_samples < 1 or args.max_cv < 0:
        raise InputError("threshold/max-cv must be non-negative and min-samples positive")

    base_document = read_document(args.base)
    head_document = read_document(args.head)
    base_metrics = metric_map(base_document, args.base)
    head_metrics = metric_map(head_document, args.head)

    rows = []
    failures = []
    results = []

    for name, base in base_metrics.items():
        head = head_metrics.get(name)
        reasons = []
        delta = None
        configured_threshold = base.get("regression_budget")
        threshold = float(args.threshold if configured_threshold is None else configured_threshold)

        if head is None:
            reasons.append("missing from head")
        else:
            if base["unit"] != head["unit"]:
                reasons.append("unit changed")
            if base["higher_is_better"] != head["higher_is_better"]:
                reasons.append("direction changed")
            for label, metric in (("base", base), ("head", head)):
                if metric["samples"] < args.min_samples:
                    reasons.append(
                        f"{label} samples {metric['samples']} < {args.min_samples}"
                    )
                cv = coefficient_of_variation(metric)
                if cv > args.max_cv:
                    reasons.append(f"{label} CV {cv:.3f} > {args.max_cv:.3f}")

            base_value = float(base["value"])
            head_value = float(head["value"])
            if base_value == 0:
                delta = 0.0 if head_value == 0 else None
                worse_from_zero = (
                    head_value < 0 if base["higher_is_better"] else head_value > 0
                )
                if worse_from_zero:
                    reasons.append("regression from a zero baseline")
                regression = 0.0
            else:
                delta = (head_value - base_value) / base_value
                regression = -delta if base["higher_is_better"] else delta
            if regression > threshold:
                reasons.append(
                    f"regression {regression * 100:.2f}% > {threshold * 100:.2f}%"
                )

        passed = not reasons
        status = "PASS" if passed else "FAIL: " + "; ".join(reasons)
        if not passed:
            failures.append(name)
        delta_text = "n/a" if delta is None else f"{delta * 100:+.2f}%"
        rows.append(
            f"| `{name}` | {fmt_value(base)} | {fmt_value(head)} | {delta_text} | "
            f"{threshold * 100:.1f}% | {status} |"
        )
        results.append(
            {
                "name": name,
                "base": base["value"],
                "head": None if head is None else head["value"],
                "delta": delta,
                "threshold": threshold,
                "status": "pass" if passed else "fail",
                "reasons": reasons,
            }
        )

    for name in sorted(set(head_metrics) - set(base_metrics)):
        head = head_metrics[name]
        rows.append(f"| `{name}` | new | {fmt_value(head)} | n/a | n/a | NEW (not gated) |")
        results.append(
            {
                "name": name,
                "base": None,
                "head": head["value"],
                "delta": None,
                "threshold": None,
                "status": "new",
                "reasons": [],
            }
        )

    passed = not failures
    summary = "Performance gate passed." if passed else "Performance gate failed."
    markdown = "\n".join(
        [
            summary,
            "",
            f"Default threshold: {args.threshold * 100:.1f}% · minimum samples: {args.min_samples} · maximum CV: {args.max_cv:.2f}",
            "",
            "| Metric | Base | Head | Delta | Max regression | Status |",
            "| --- | ---: | ---: | ---: | ---: | --- |",
            *rows,
            "",
        ]
    )
    result = {
        "schema_version": 1,
        "status": "pass" if passed else "fail",
        "threshold": args.threshold,
        "min_samples": args.min_samples,
        "max_cv": args.max_cv,
        "base_git_sha": base_document.get("git_sha"),
        "head_git_sha": head_document.get("git_sha"),
        "metrics": results,
    }
    return passed, markdown, result


def main() -> int:
    args = parse_args()
    try:
        passed, markdown, result = compare(args)
        args.markdown.parent.mkdir(parents=True, exist_ok=True)
        args.json_out.parent.mkdir(parents=True, exist_ok=True)
        args.markdown.write_text(markdown, encoding="utf-8")
        args.json_out.write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
        print(markdown, end="")
        return 0 if passed else 1
    except InputError as error:
        print(f"compare_bench: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
