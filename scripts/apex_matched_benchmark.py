#!/usr/bin/env python3
"""Freeze and report matched Company OS versus direct APEX runs.

The reporter is deliberately conservative: an empty ``verifier_results`` list,
missing trajectories, a Harbor exception, or a missing numeric reward is an
infrastructure-invalid measurement, not a failed agent score.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import statistics
import sys
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

from apex_deterministic_verifier import normalize_eur


SCHEMA = "hsm.apex.matched_benchmark.v1"


def _read_json(path: Path) -> Any:
    return _decode_json(path.read_bytes(), str(path))


def _decode_json(raw: bytes, label: str) -> Any:
    def unique(pairs):
        result = {}
        for key, value in pairs:
            if key in result:
                raise ValueError(f"duplicate JSON key: {key}")
            result[key] = value
        return result
    try:
        return json.loads(raw, object_pairs_hook=unique, parse_constant=lambda x: (_ for _ in ()).throw(ValueError(x)))
    except (ValueError, UnicodeError) as error:
        raise ValueError(f"invalid JSON artifact {label}: {error}") from error


def _sha256(path: Path) -> str:
    return "sha256:" + hashlib.sha256(path.read_bytes()).hexdigest()


def _artifact(root: Path, reference: Any) -> tuple[Path, bytes]:
    if not isinstance(reference, dict) or set(reference) != {"path", "sha256"}:
        raise ValueError("every artifact needs an explicit relative path and SHA-256 digest")
    relative = Path(reference["path"])
    if relative.is_absolute() or not relative.parts or ".." in relative.parts:
        raise ValueError("artifact path must remain inside the selected trial directory")
    path = root
    for part in relative.parts:
        path = path / part
        if path.is_symlink():
            raise ValueError("symlink artifact paths are not evidence")
    raw = path.read_bytes()
    if hashlib.sha256(raw).hexdigest() != reference["sha256"]:
        raise ValueError(f"artifact digest mismatch: {relative}")
    return path, raw


def _iso_seconds(start: Any, finish: Any) -> float | None:
    if not isinstance(start, str) or not isinstance(finish, str):
        return None
    try:
        a = datetime.fromisoformat(start.replace("Z", "+00:00"))
        b = datetime.fromisoformat(finish.replace("Z", "+00:00"))
    except ValueError:
        return None
    return max(0.0, (b - a).total_seconds())


def _numeric(value: Any) -> float | None:
    return float(value) if isinstance(value, (int, float)) and not isinstance(value, bool) and math.isfinite(float(value)) else None


def inspect_arm(arm: dict, *, task_id: str, expected: str) -> dict[str, Any]:
    root = Path(arm["run_dir"])
    if root.is_symlink():
        raise ValueError("trial directory must not be a symlink")
    artifacts = arm.get("artifacts")
    required = {"capture", "task", "result", "trajectory", "grader"}
    if not isinstance(artifacts, dict) or set(artifacts) != required:
        raise ValueError("explicit capture/task/result/trajectory/grader artifact references required; legacy directory searches are unverified")
    loaded = {key: _artifact(root, reference) for key, reference in artifacts.items()}
    documents = {key: _decode_json(raw, str(path)) for key, (path, raw) in loaded.items() if key != "task"}
    if not all(isinstance(value, dict) for value in documents.values()):
        raise ValueError("JSON evidence artifacts must be objects")
    capture, result, details, transcript = (documents[key] for key in ("capture", "result", "grader", "trajectory"))
    if capture.get("schema") != "hsm.apex.execution_capture.v1" or capture.get("capture_source") != "harbor_codex_runner":
        raise ValueError("runner execution capture is required")
    if capture.get("task_id") != task_id or arm.get("task_id") != task_id:
        raise ValueError("task_id does not match runner capture")
    if capture.get("task_content_sha256") != artifacts["task"]["sha256"]:
        raise ValueError("task content digest does not match capture")
    for key in ("harness", "budget", "tool_exposure"):
        if not isinstance(capture.get(key), dict) or not capture[key]:
            raise ValueError(f"runner capture missing {key}")
    model = capture.get("model")
    configured_model = ((result.get("config") or {}).get("agent") or {}).get("model_name")
    if not isinstance(model, str) or not model or capture.get("invocation_model", model) != (transcript.get("agent") or {}).get("model_name") or model != configured_model:
        raise ValueError("model mismatch between runner capture, trajectory, and trial result")
    task_text = loaded["task"][1].decode("utf-8")
    user_messages = [step.get("message") for step in transcript.get("steps", []) if isinstance(step, dict) and step.get("source") == "user"]
    if task_text not in user_messages:
        raise ValueError("trajectory does not contain the captured task content")
    result_path, trajectory = loaded["result"][0], loaded["trajectory"][0]
    reward = None
    exception = None
    if isinstance(result, dict):
        reward = _numeric(((result.get("verifier_result") or {}).get("rewards") or {}).get("reward"))
        exception = result.get("exception_info")
    verifier_results = details.get("verifier_results") if isinstance(details, dict) else None
    grader_status = details.get("grading_run_status") if isinstance(details, dict) else None
    grader_valid = isinstance(verifier_results, list) and bool(verifier_results) and grader_status == "success"
    final_text = None
    normalized = None
    extraction = None
    if trajectory is not None:
        final_text = next((step["message"].strip() for step in reversed(transcript.get("steps", [])) if isinstance(step, dict) and step.get("source") == "agent" and isinstance(step.get("message"), str) and step["message"].strip() and not step["message"].startswith("Executed ")), None)
        extraction = "structured_trajectory" if final_text else "none"
        normalized_answer = normalize_eur(final_text) if final_text else None
        normalized = normalized_answer.normalized if normalized_answer else None
    latency = None
    agent_latency = None
    tokens = {"input": None, "cached": None, "output": None}
    cost = None
    if isinstance(result, dict):
        latency = _iso_seconds(result.get("started_at"), result.get("finished_at"))
        execution = result.get("agent_execution") or {}
        agent_latency = _iso_seconds(execution.get("started_at"), execution.get("finished_at"))
        agent = result.get("agent_result") or {}
        tokens = {
            "input": _numeric(agent.get("n_input_tokens")),
            "cached": _numeric(agent.get("n_cache_tokens")),
            "output": _numeric(agent.get("n_output_tokens")),
        }
        cost = _numeric(agent.get("cost_usd"))
    if exception or result is None or trajectory is None:
        status = "infrastructure_failure"
        reason = "Harbor result/trajectory missing or exception_info is set."
    elif not grader_valid:
        status = "invalid_grader"
        reason = "Verifier did not return a successful run with a non-empty verifier_results list."
    elif reward is None:
        status = "invalid_grader"
        reason = "Verifier result has no numeric reward."
    else:
        status = "pass" if reward == 1.0 and normalized == expected else "agent_failure"
        reason = "deterministic verifier and normalized answer matched" if status == "pass" else "verifier returned a non-passing result"
    return {
        "run_dir": str(root),
        "result_path": str(result_path) if result_path else None,
        "trajectory_path": str(trajectory) if trajectory else None,
        "grader_details": str(loaded["grader"][0]),
        "artifacts": artifacts,
        "execution_capture": capture,
        "status": status,
        "reason": reason,
        "reward": reward,
        "grader_valid": grader_valid,
        "grader_status": grader_status,
        "verifier_results_count": len(verifier_results) if isinstance(verifier_results, list) else 0,
        "final_text": final_text,
        "normalized_answer": normalized,
        "extraction": extraction,
        "latency_seconds": latency,
        "agent_latency_seconds": agent_latency,
        "tokens": tokens,
        "cost_usd": cost,
    }


def wilson(successes: int, trials: int, z: float = 1.959963984540054) -> dict[str, float | None]:
    if trials <= 0:
        return {"low": None, "high": None}
    p = successes / trials
    denominator = 1 + z * z / trials
    center = (p + z * z / (2 * trials)) / denominator
    half = z * math.sqrt((p * (1 - p) + z * z / (4 * trials)) / trials) / denominator
    return {"low": max(0.0, center - half), "high": min(1.0, center + half)}


def mean_ci(values: list[float]) -> dict[str, float | None]:
    if not values:
        return {"mean": None, "low": None, "high": None, "n": 0}
    mean = statistics.fmean(values)
    if len(values) == 1:
        half = 0.0
    else:
        half = 1.959963984540054 * statistics.stdev(values) / math.sqrt(len(values))
    return {"mean": mean, "low": mean - half, "high": mean + half, "n": len(values)}


def _aggregate(records: list[dict[str, Any]]) -> dict[str, Any]:
    attempts = len(records)
    valid = [r for r in records if r["status"] in {"pass", "agent_failure"}]
    passes = [r for r in valid if r["status"] == "pass"]
    infra = [r for r in records if r["status"] in {"infrastructure_failure", "invalid_grader"}]
    def values(key: str) -> list[float]:
        return [r[key] for r in valid if isinstance(r.get(key), (int, float))]
    token_values = {
        name: mean_ci([r["tokens"][name] for r in valid if isinstance(r["tokens"].get(name), (int, float))])
        for name in ("input", "cached", "output")
    }
    return {
        "attempts": attempts,
        "valid_trials": len(valid),
        "passes": len(passes),
        "agent_failures": len([r for r in valid if r["status"] == "agent_failure"]),
        "infrastructure_failures": len(infra),
        "pass_rate": len(passes) / len(valid) if valid else None,
        "pass_rate_wilson_95": wilson(len(passes), len(valid)),
        "infrastructure_failure_rate": len(infra) / attempts if attempts else None,
        "latency_seconds": mean_ci(values("latency_seconds")),
        "agent_latency_seconds": mean_ci(values("agent_latency_seconds")),
        "tokens": token_values,
        "cost_usd": mean_ci(values("cost_usd")),
    }


def _paired(records: list[dict[str, Any]]) -> dict[str, Any]:
    pairs = [r for r in records if r.get("company_os", {}).get("status") in {"pass", "agent_failure"} and r.get("direct", {}).get("status") in {"pass", "agent_failure"}]
    def diffs(key: str) -> list[float]:
        out = []
        for pair in pairs:
            a, b = pair["company_os"], pair["direct"]
            av, bv = a.get(key), b.get(key)
            if isinstance(av, (int, float)) and isinstance(bv, (int, float)):
                out.append(float(av) - float(bv))
        return out
    pass_diffs = [float(r["company_os"]["status"] == "pass") - float(r["direct"]["status"] == "pass") for r in pairs]
    return {
        "paired_valid_trials": len(pairs),
        "company_os_minus_direct": {
            "pass_indicator": mean_ci(pass_diffs),
            "latency_seconds": mean_ci(diffs("latency_seconds")),
            "agent_latency_seconds": mean_ci(diffs("agent_latency_seconds")),
            "input_tokens": mean_ci([a - b for a, b in zip(
                [r["company_os"]["tokens"]["input"] for r in pairs if isinstance(r["company_os"]["tokens"].get("input"), (int, float)) and isinstance(r["direct"]["tokens"].get("input"), (int, float))],
                [r["direct"]["tokens"]["input"] for r in pairs if isinstance(r["company_os"]["tokens"].get("input"), (int, float)) and isinstance(r["direct"]["tokens"].get("input"), (int, float))],
            )]),
            "cost_usd": mean_ci(diffs("cost_usd")),
        },
    }


def report(manifest: dict[str, Any]) -> dict[str, Any]:
    if manifest.get("schema") != SCHEMA:
        raise ValueError(f"manifest schema must be {SCHEMA}")
    expected = str(manifest.get("expected_answer") or "EUR 393.0")
    experiment = manifest.get("experiment") or {"vary": [], "reason": "Matched execution configuration"}
    axes = experiment.get("vary")
    if not isinstance(axes, list) or len(set(axes)) != len(axes) or not set(axes) <= {"harness", "tool_exposure"} or not str(experiment.get("reason", "")).strip():
        raise ValueError("experiment may vary only declared harness/tool_exposure axes with a reason")
    if not manifest.get("tasks"):
        raise ValueError("a matched report requires at least one task pair")
    records = []
    seen_runs = set()
    for task in manifest.get("tasks") or []:
        if not isinstance(task, dict):
            raise ValueError("tasks must contain objects")
        task_id = task.get("task_id")
        company = task.get("company_os") or {}
        direct = task.get("direct") or {}
        if not task_id or company.get("task_id", task_id) != direct.get("task_id", task_id):
            raise ValueError(f"unmatched task IDs for {task_id!r}")
        for arm in (company, direct):
            identity = str(Path(arm["run_dir"]).resolve())
            if identity in seen_runs:
                raise ValueError("a trial directory cannot be counted twice")
            seen_runs.add(identity)
        c = inspect_arm(company, task_id=task_id, expected=expected)
        d = inspect_arm(direct, task_id=task_id, expected=expected)
        for key in ("task_content_sha256", "task_config_sha256", "model", "invocation_model", "budget", "harness", "tool_exposure"):
            if key not in axes and c["execution_capture"].get(key) != d["execution_capture"].get(key):
                raise ValueError(f"unmatched {key} for task {task_id}")
        if manifest.get("model") not in (None, c["execution_capture"]["model"]):
            raise ValueError("manifest model disagrees with observed trial configuration")
        records.append({"task_id": task_id, "company_os": c, "direct": d})
    return {
        "schema": SCHEMA,
        "generated_at": datetime.now(timezone.utc).isoformat(timespec="seconds").replace("+00:00", "Z"),
        "model": manifest.get("model"),
        "experiment": experiment,
        "evidence_scope": "Captured runner configuration, task bytes and configured tool exposure; hashes prove integrity, not independent execution attestation.",
        "expected_answer": expected,
        "normalizer": "apex_deterministic_verifier.v1",
        "manifest_digest": "sha256:" + hashlib.sha256(json.dumps(manifest, sort_keys=True, separators=(",", ":"), allow_nan=False).encode()).hexdigest(),
        "manifest_digest_basis": "canonical_json",
        "tasks": records,
        "aggregate": {
            "company_os": _aggregate([r["company_os"] for r in records]),
            "direct": _aggregate([r["direct"] for r in records]),
        },
        "paired": _paired(records),
    }


def markdown(result: dict[str, Any]) -> str:
    lines = [
        "# APEX matched benchmark",
        "",
        f"Expected normalized answer: `{result['expected_answer']}` · Model: `{result.get('model')}`",
        "",
        "| Arm | Attempts | Valid | Passes | Pass rate (Wilson 95%) | Infrastructure failures | Latency mean (95% CI) | Input tokens mean | Cost mean USD |",
        "| --- | ---: | ---: | ---: | --- | ---: | ---: | ---: | ---: |",
    ]
    for arm in ("company_os", "direct"):
        a = result["aggregate"][arm]
        ci = a["pass_rate_wilson_95"]
        rate = "—" if a["pass_rate"] is None else f"{a['pass_rate']:.3f} ({ci['low']:.3f}–{ci['high']:.3f})"
        latency = a["latency_seconds"]
        latency_text = "—" if latency["mean"] is None else f"{latency['mean']:.1f} ({latency['low']:.1f}–{latency['high']:.1f})"
        inp = a["tokens"]["input"]["mean"]
        cost = a["cost_usd"]["mean"]
        lines.append(f"| {arm} | {a['attempts']} | {a['valid_trials']} | {a['passes']} | {rate} | {a['infrastructure_failures']} ({(a['infrastructure_failure_rate'] or 0):.3f}) | {latency_text} | {'—' if inp is None else f'{inp:.0f}'} | {'—' if cost is None else f'{cost:.4f}'} |")
    lines.extend(["", "## Task outcomes", "", "| Task ID | Company OS | Direct |", "| --- | --- | --- |"])
    for task in result["tasks"]:
        lines.append(f"| `{task['task_id']}` | {task['company_os']['status']} / {task['company_os']['normalized_answer'] or '—'} | {task['direct']['status']} / {task['direct']['normalized_answer'] or '—'} |")
    p = result["paired"]
    lines.extend(["", f"Paired valid trials: **{p['paired_valid_trials']}**. Company OS minus direct latency/token/cost deltas are in the JSON report.", ""])
    return "\n".join(lines)


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manifest", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--markdown", required=True, type=Path)
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    try:
        manifest_raw = args.manifest.read_bytes()
        manifest = _decode_json(manifest_raw, str(args.manifest))
        if not isinstance(manifest, dict):
            raise ValueError("manifest must be a JSON object")
        result = report(manifest)
        result["manifest_artifact_sha256"] = "sha256:" + hashlib.sha256(manifest_raw).hexdigest()
    except (KeyError, TypeError, ValueError, OSError) as error:
        print(f"matched benchmark: {error}", file=sys.stderr)
        return 2
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.markdown.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    args.markdown.write_text(markdown(result), encoding="utf-8")
    print(args.markdown.read_text(encoding="utf-8"), end="")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
