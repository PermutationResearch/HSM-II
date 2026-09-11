#!/usr/bin/env python3
"""Run an embeddable software or Company OS task benchmark manifest."""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import platform
import re
try:
    import resource
except ImportError:  # pragma: no cover - resource is unavailable on Windows
    resource = None
import statistics
import subprocess
import sys
import time
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Optional


MANIFEST_SCHEMA = "hsm.company_benchmark.v1"
RESULT_SCHEMA = "hsm.company_benchmark_result.v1"
IDENTIFIER = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._:/-]*$")
RESOURCE_STATS = {
    "cpu_time_ms": lambda usage: (usage.ru_utime + usage.ru_stime) * 1_000,
    "user_cpu_time_ms": lambda usage: usage.ru_utime * 1_000,
    "system_cpu_time_ms": lambda usage: usage.ru_stime * 1_000,
    "input_blocks": lambda usage: usage.ru_inblock,
    "output_blocks": lambda usage: usage.ru_oublock,
    "voluntary_context_switches": lambda usage: usage.ru_nvcsw,
    "involuntary_context_switches": lambda usage: usage.ru_nivcsw,
    "minor_page_faults": lambda usage: usage.ru_minflt,
    "major_page_faults": lambda usage: usage.ru_majflt,
}


class ManifestError(Exception):
    """The manifest or a referenced result is invalid."""


class WorkloadError(Exception):
    """The benchmarked command did not complete successfully."""


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manifest", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--markdown", required=True, type=Path)
    parser.add_argument(
        "--root",
        type=Path,
        default=Path.cwd(),
        help="root for workload cwd and result paths (default: current directory)",
    )
    parser.add_argument("--sha", default=os.environ.get("GITHUB_SHA", "unknown"))
    parser.add_argument("--ref", default=os.environ.get("GITHUB_REF", "local"))
    parser.add_argument("--mode", default="local")
    return parser.parse_args()


def require_object(value: Any, label: str) -> dict[str, Any]:
    if not isinstance(value, dict):
        raise ManifestError(f"{label} must be an object")
    return value


def reject_unknown(value: dict[str, Any], allowed: set[str], label: str) -> None:
    unknown = sorted(set(value) - allowed)
    if unknown:
        raise ManifestError(f"{label} contains unknown field(s): {', '.join(unknown)}")


def positive_number(value: Any, label: str, allow_zero: bool = False) -> float:
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise ManifestError(f"{label} must be a number")
    number = float(value)
    if not math.isfinite(number) or number < 0 or (number == 0 and not allow_zero):
        qualifier = "non-negative" if allow_zero else "positive"
        raise ManifestError(f"{label} must be a finite {qualifier} number")
    return number


def bounded_integer(value: Any, label: str, minimum: int, maximum: int) -> int:
    if isinstance(value, bool) or not isinstance(value, int):
        raise ManifestError(f"{label} must be an integer")
    if value < minimum or value > maximum:
        raise ManifestError(f"{label} must be between {minimum} and {maximum}")
    return value


def validate_manifest(document: Any) -> dict[str, Any]:
    manifest = require_object(document, "manifest")
    reject_unknown(
        manifest,
        {"schema_version", "name", "description", "workload", "metrics", "policy", "metadata"},
        "manifest",
    )
    if manifest.get("schema_version") != MANIFEST_SCHEMA:
        raise ManifestError(f"schema_version must be {MANIFEST_SCHEMA!r}")

    name = manifest.get("name")
    if not isinstance(name, str) or not IDENTIFIER.fullmatch(name) or len(name) > 160:
        raise ManifestError("name must be a 1..160 character identifier")
    description = manifest.get("description", "")
    if not isinstance(description, str) or len(description) > 2_000:
        raise ManifestError("description must be a string of at most 2000 characters")

    workload = require_object(manifest.get("workload"), "workload")
    reject_unknown(
        workload,
        {"argv", "cwd", "warmups", "samples", "timeout_seconds", "result"},
        "workload",
    )
    argv = workload.get("argv")
    if (
        not isinstance(argv, list)
        or not argv
        or len(argv) > 128
        or any(not isinstance(item, str) or not item or len(item) > 8_192 for item in argv)
    ):
        raise ManifestError("workload.argv must be a non-empty array of command arguments")
    cwd = workload.get("cwd", ".")
    if not isinstance(cwd, str) or not cwd or len(cwd) > 1_024:
        raise ManifestError("workload.cwd must be a non-empty string")
    workload["warmups"] = bounded_integer(workload.get("warmups", 1), "workload.warmups", 0, 1_000)
    workload["samples"] = bounded_integer(workload.get("samples", 10), "workload.samples", 1, 10_000)
    workload["timeout_seconds"] = positive_number(
        workload.get("timeout_seconds", 60), "workload.timeout_seconds"
    )
    if workload["timeout_seconds"] > 86_400:
        raise ManifestError("workload.timeout_seconds must not exceed 86400")

    result = workload.get("result")
    if result is not None:
        result = require_object(result, "workload.result")
        reject_unknown(result, {"kind", "path"}, "workload.result")
        kind = result.get("kind")
        if kind not in {"stdout_json", "json_file"}:
            raise ManifestError("workload.result.kind must be stdout_json or json_file")
        if kind == "json_file" and (not isinstance(result.get("path"), str) or not result["path"]):
            raise ManifestError("workload.result.path is required for json_file")
        if kind == "stdout_json" and "path" in result:
            raise ManifestError("workload.result.path is not allowed for stdout_json")

    raw_metrics = manifest.get("metrics")
    if not isinstance(raw_metrics, list) or not raw_metrics:
        raise ManifestError("metrics must be a non-empty array")
    if len(raw_metrics) > 256:
        raise ManifestError("metrics must contain at most 256 entries")
    names: set[str] = set()
    for index, raw_metric in enumerate(raw_metrics):
        label = f"metrics[{index}]"
        metric = require_object(raw_metric, label)
        reject_unknown(
            metric,
            {
                "name",
                "description",
                "unit",
                "higher_is_better",
                "source",
                "budget",
                "regression_budget",
                "max_cv",
            },
            label,
        )
        metric_name = metric.get("name")
        if (
            not isinstance(metric_name, str)
            or not IDENTIFIER.fullmatch(metric_name)
            or len(metric_name) > 160
        ):
            raise ManifestError(f"{label}.name must be a 1..160 character identifier")
        if metric_name in names:
            raise ManifestError(f"duplicate metric name: {metric_name}")
        names.add(metric_name)
        unit = metric.get("unit")
        if not isinstance(unit, str) or not unit or len(unit) > 32:
            raise ManifestError(f"{label}.unit must be a 1..32 character string")
        if not isinstance(metric.get("higher_is_better"), bool):
            raise ManifestError(f"{label}.higher_is_better must be boolean")
        source = require_object(metric.get("source"), f"{label}.source")
        reject_unknown(source, {"kind", "path", "stat"}, f"{label}.source")
        source_kind = source.get("kind")
        if source_kind not in {"wall_time_ms", "json_path", "resource_usage"}:
            raise ManifestError(
                f"{label}.source.kind must be wall_time_ms, json_path, or resource_usage"
            )
        if source_kind == "json_path":
            path = source.get("path")
            if not isinstance(path, str) or not path or len(path) > 512:
                raise ManifestError(f"{label}.source.path is required for json_path")
            if result is None:
                raise ManifestError(f"{label} uses json_path but workload.result is absent")
            if "stat" in source:
                raise ManifestError(f"{label}.source.stat is not allowed for json_path")
        elif source_kind == "resource_usage":
            stat = source.get("stat")
            if stat not in RESOURCE_STATS:
                choices = ", ".join(sorted(RESOURCE_STATS))
                raise ManifestError(f"{label}.source.stat must be one of: {choices}")
            if "path" in source:
                raise ManifestError(f"{label}.source.path is not allowed for resource_usage")
            if resource is None:
                raise ManifestError("resource_usage metrics are unavailable on this platform")
        elif "path" in source or "stat" in source:
            raise ManifestError(
                f"{label}.source.path/stat is not allowed for wall_time_ms"
            )
        if "budget" in metric:
            metric["budget"] = positive_number(metric["budget"], f"{label}.budget", allow_zero=True)
        if "regression_budget" in metric:
            metric["regression_budget"] = positive_number(
                metric["regression_budget"], f"{label}.regression_budget", allow_zero=True
            )
        if "max_cv" in metric:
            metric["max_cv"] = positive_number(metric["max_cv"], f"{label}.max_cv", allow_zero=True)

    policy = manifest.get("policy", {})
    policy = require_object(policy, "policy")
    reject_unknown(policy, {"max_cv"}, "policy")
    if "max_cv" in policy:
        policy["max_cv"] = positive_number(policy["max_cv"], "policy.max_cv", allow_zero=True)
    manifest["policy"] = policy
    return manifest


def load_manifest(path: Path) -> tuple[dict[str, Any], str]:
    try:
        raw = path.read_bytes()
        document = json.loads(raw)
    except (OSError, json.JSONDecodeError) as error:
        raise ManifestError(f"cannot read manifest {path}: {error}") from error
    return validate_manifest(document), f"sha256:{hashlib.sha256(raw).hexdigest()}"


def expand_token(value: str, phase: str, index: int) -> str:
    return os.path.expandvars(value.replace("{phase}", phase).replace("{sample}", str(index)))


def json_path(document: Any, path: str) -> Any:
    current = document
    for segment in path.split("."):
        if not segment:
            raise ManifestError(f"invalid empty JSON path segment in {path!r}")
        if isinstance(current, dict) and segment in current:
            current = current[segment]
        elif isinstance(current, list) and segment.isdigit() and int(segment) < len(current):
            current = current[int(segment)]
        else:
            raise ManifestError(f"JSON result has no value at {path!r}")
    return current


def parse_payload(
    result_spec: Optional[dict[str, Any]],
    stdout: str,
    root: Path,
    phase: str,
    index: int,
) -> tuple[dict[str, Any], list[str]]:
    if result_spec is None:
        return {}, []
    if result_spec["kind"] == "stdout_json":
        lines = [line for line in stdout.splitlines() if line.strip()]
        if not lines:
            raise ManifestError("workload.result expected JSON on the final stdout line")
        try:
            payload = json.loads(lines[-1])
        except json.JSONDecodeError as error:
            raise ManifestError(f"final stdout line is not valid JSON: {error}") from error
        evidence = payload.get("evidence_refs", []) if isinstance(payload, dict) else []
    else:
        rendered = expand_token(result_spec["path"], phase, index)
        result_path = Path(rendered).expanduser()
        if not result_path.is_absolute():
            result_path = root / result_path
        try:
            payload = json.loads(result_path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError) as error:
            raise ManifestError(f"cannot read workload result {result_path}: {error}") from error
        try:
            display_path = result_path.resolve().relative_to(root.resolve()).as_posix()
        except ValueError:
            display_path = str(result_path.resolve())
        evidence = [f"file:{display_path}"]
        if isinstance(payload, dict):
            evidence.extend(payload.get("evidence_refs", []))

    if not isinstance(payload, dict):
        raise ManifestError("workload JSON result must be an object")
    if not isinstance(evidence, list) or any(not isinstance(item, str) or not item for item in evidence):
        raise ManifestError("workload evidence_refs must be an array of non-empty strings")
    return payload, list(dict.fromkeys(evidence))[:64]


def numeric_metric(value: Any, name: str) -> float:
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise ManifestError(f"metric {name!r} must resolve to a number")
    number = float(value)
    if not math.isfinite(number):
        raise ManifestError(f"metric {name!r} must resolve to a finite number")
    return number


def run_once(
    manifest: dict[str, Any], root: Path, phase: str, index: int
) -> tuple[dict[str, float], list[str], float]:
    workload = manifest["workload"]
    argv = [expand_token(item, phase, index) for item in workload["argv"]]
    cwd_value = expand_token(workload.get("cwd", "."), phase, index)
    cwd = Path(cwd_value).expanduser()
    if not cwd.is_absolute():
        cwd = root / cwd
    environment = os.environ.copy()
    environment.update(
        {
            "COMPANY_OS_BENCHMARK_NAME": manifest["name"],
            "COMPANY_OS_BENCHMARK_PHASE": phase,
            "COMPANY_OS_BENCHMARK_SAMPLE": str(index),
        }
    )
    before_usage = resource.getrusage(resource.RUSAGE_CHILDREN) if resource is not None else None
    started = time.perf_counter_ns()
    try:
        completed = subprocess.run(
            argv,
            cwd=cwd,
            env=environment,
            check=False,
            capture_output=True,
            text=True,
            timeout=workload["timeout_seconds"],
        )
    except (OSError, subprocess.TimeoutExpired) as error:
        raise WorkloadError(f"{phase} {index} could not complete: {error}") from error
    elapsed_ms = (time.perf_counter_ns() - started) / 1_000_000.0
    after_usage = resource.getrusage(resource.RUSAGE_CHILDREN) if resource is not None else None
    if completed.returncode != 0:
        raise WorkloadError(f"{phase} {index} exited with status {completed.returncode}")

    payload, evidence = parse_payload(workload.get("result"), completed.stdout, root, phase, index)
    usage_values = {}
    if before_usage is not None and after_usage is not None:
        usage_values = {
            name: max(0.0, float(reader(after_usage) - reader(before_usage)))
            for name, reader in RESOURCE_STATS.items()
        }
    values: dict[str, float] = {}
    for metric in manifest["metrics"]:
        source = metric["source"]
        if source["kind"] == "wall_time_ms":
            raw = elapsed_ms
        elif source["kind"] == "resource_usage":
            raw = usage_values[source["stat"]]
        else:
            raw = json_path(payload, source["path"])
        values[metric["name"]] = numeric_metric(raw, metric["name"])
    return values, evidence, elapsed_ms


def normalized_arch() -> str:
    machine = platform.machine().lower()
    return {
        "x86_64": "X64",
        "amd64": "X64",
        "aarch64": "ARM64",
        "arm64": "ARM64",
    }.get(machine, platform.machine())


def summarize(
    manifest: dict[str, Any],
    samples: list[dict[str, Any]],
) -> tuple[list[dict[str, Any]], list[str]]:
    metrics = []
    failures = []
    default_max_cv = manifest["policy"].get("max_cv")
    for definition in manifest["metrics"]:
        name = definition["name"]
        values = [sample["values"][name] for sample in samples]
        median = float(statistics.median(values))
        stddev = float(statistics.pstdev(values))
        cv = None if median == 0 else stddev / abs(median)
        reasons = []
        budget = definition.get("budget")
        if budget is not None:
            if definition["higher_is_better"] and median < budget:
                reasons.append(f"median {median:g} is below required minimum {budget:g}")
            if not definition["higher_is_better"] and median > budget:
                reasons.append(f"median {median:g} exceeds allowed maximum {budget:g}")
        max_cv = definition.get("max_cv", default_max_cv)
        if max_cv is not None:
            if cv is None:
                reasons.append("coefficient of variation is undefined for a zero median")
            elif cv > max_cv:
                reasons.append(f"CV {cv:.3f} exceeds {max_cv:.3f}")
        status = "fail" if reasons else "pass"
        if reasons:
            failures.extend(f"{name}: {reason}" for reason in reasons)
        metrics.append(
            {
                "name": name,
                "description": definition.get("description", ""),
                "unit": definition["unit"],
                "value": median,
                "samples": len(values),
                "stddev": stddev,
                "coefficient_of_variation": cv,
                "higher_is_better": definition["higher_is_better"],
                "budget": budget,
                "regression_budget": definition.get("regression_budget"),
                "status": status,
                "reasons": reasons,
                "delta": None,
            }
        )
    return metrics, failures


def format_value(value: Optional[float], unit: str) -> str:
    return "—" if value is None else f"{value:,.4g} {unit}".strip()


def render_markdown(result: dict[str, Any]) -> str:
    rows = []
    for metric in result["metrics"]:
        direction = "minimum" if metric["higher_is_better"] else "maximum"
        budget = "—" if metric["budget"] is None else f"{direction} {format_value(metric['budget'], metric['unit'])}"
        regression = (
            "default"
            if metric["regression_budget"] is None
            else f"{metric['regression_budget'] * 100:.1f}%"
        )
        cv = "—" if metric["coefficient_of_variation"] is None else f"{metric['coefficient_of_variation']:.3f}"
        reasons = "; ".join(metric["reasons"])
        status = "PASS" if metric["status"] == "pass" else f"FAIL — {reasons}"
        rows.append(
            f"| `{metric['name']}` | {format_value(metric['value'], metric['unit'])} | "
            f"{format_value(metric['stddev'], metric['unit'])} | {cv} | {budget} | "
            f"{regression} | {status} |"
        )
    evidence = sorted(
        {reference for sample in result["sample_results"] for reference in sample["evidence_refs"]}
    )
    lines = [
        f"# Benchmark: {result['benchmark_name']}",
        "",
        f"**Verdict: {result['status'].upper()}**",
        "",
        result.get("description", ""),
        "" if result.get("description") else None,
        f"Samples: {len(result['sample_results'])} · Manifest: `{result['manifest_digest']}`",
        "",
        "| Metric | Median | Stddev | CV | Absolute budget | Max regression | Status |",
        "| --- | ---: | ---: | ---: | --- | ---: | --- |",
        *rows,
    ]
    if evidence:
        lines.extend(["", "## Evidence", "", *[f"- `{item}`" for item in evidence]])
    return "\n".join(line for line in lines if line is not None) + "\n"


def execute(args: argparse.Namespace) -> tuple[dict[str, Any], str]:
    manifest, digest = load_manifest(args.manifest.resolve())
    root = args.root.resolve()
    for index in range(manifest["workload"]["warmups"]):
        run_once(manifest, root, "warmup", index)

    samples = []
    for index in range(manifest["workload"]["samples"]):
        values, evidence, elapsed_ms = run_once(manifest, root, "sample", index)
        samples.append(
            {
                "index": index,
                "elapsed_ms": elapsed_ms,
                "values": values,
                "evidence_refs": evidence,
            }
        )

    metrics, failures = summarize(manifest, samples)
    result = {
        "schema": RESULT_SCHEMA,
        "schema_version": 1,
        "benchmark_name": manifest["name"],
        "description": manifest.get("description", ""),
        "manifest_digest": digest,
        "git_sha": args.sha,
        "git_ref": args.ref,
        "measured_at": datetime.now(timezone.utc).isoformat(timespec="seconds").replace("+00:00", "Z"),
        "runner_os": platform.system(),
        "runner_arch": normalized_arch(),
        "mode": args.mode,
        "status": "fail" if failures else "pass",
        "failures": failures,
        "metrics": metrics,
        "sample_results": samples,
        "metadata": manifest.get("metadata", {}),
    }
    return result, render_markdown(result)


def main() -> int:
    args = parse_args()
    try:
        result, markdown = execute(args)
    except ManifestError as error:
        print(f"company-os-benchmark: invalid input: {error}", file=sys.stderr)
        return 2
    except WorkloadError as error:
        print(f"company-os-benchmark: workload failed: {error}", file=sys.stderr)
        return 1

    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.markdown.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    args.markdown.write_text(markdown, encoding="utf-8")
    print(markdown, end="")
    return 0 if result["status"] == "pass" else 1


if __name__ == "__main__":
    raise SystemExit(main())
