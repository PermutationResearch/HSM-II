#!/usr/bin/env python3
"""Validate durable evidence emitted by the governed improvement workflow."""

from __future__ import annotations

import hashlib
import json
import re
from pathlib import Path
from typing import Any

WORKFLOW_SCHEMA = "hsm.company_os.delegated_improvement_workflow.v1"
CHILD_SCHEMA = "hsm.company_os.delegated_child_result.v1"
RECEIPT_SCHEMA = "hsm.company_os.delegated_child_receipt.v1"
EXPECTED_ROLES = {"harness", "simulator", "grader"}
UUID_RE = re.compile(
    r"^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[1-5][0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}$"
)
SHA256_RE = re.compile(r"^[a-f0-9]{64}$")


def _inside_file(root: Path, value: Any) -> Path | None:
    if not isinstance(value, str) or not value.strip():
        return None
    path = Path(value)
    try:
        root_real = root.resolve(strict=True)
        resolved = (path if path.is_absolute() else root / path).resolve(strict=True)
        resolved.relative_to(root_real)
    except (OSError, ValueError):
        return None
    return resolved if resolved.is_file() and not path.is_symlink() else None


def _delegation_trace_errors(trace_path: Path, input_digest: str, company_id: Any) -> list[str]:
    """Require one completed, role-exact batch invocation in the saved parent stream."""
    try:
        events = [json.loads(line) for line in trace_path.read_text(encoding="utf-8").splitlines() if line.strip()]
    except (OSError, UnicodeDecodeError, json.JSONDecodeError):
        return ["delegated workflow orchestrator trace is invalid NDJSON"]
    starts: dict[str, dict] = {}
    completions: set[str] = set()
    for event in events:
        if not isinstance(event, dict) or event.get("type") not in {"runtime", "runtime_raw"}:
            continue
        payload = event.get("payload")
        if not isinstance(payload, dict) or payload.get("tool_name") != "company_tools_batch":
            continue
        call_id = payload.get("call_id")
        if not isinstance(call_id, str) or not call_id.strip():
            continue
        if payload.get("event_type") == "tool_start":
            starts[call_id] = payload
        elif payload.get("event_type") in {"tool_complete", "tool_completion"} and payload.get("success") is True:
            completions.add(call_id)
    valid = []
    for call_id, payload in starts.items():
        if call_id not in completions:
            continue
        batch = payload.get("input")
        if not isinstance(batch, dict) or batch.get("mode") != "parallel":
            continue
        calls = batch.get("calls")
        if not isinstance(calls, list) or len(calls) != 3:
            continue
        roles = set()
        for call in calls:
            if not isinstance(call, dict) or call.get("tool") != "company_delegate_subagent":
                break
            role = call.get("id")
            params = call.get("params")
            if not isinstance(params, dict) or not isinstance(role, str) or role not in EXPECTED_ROLES or params.get("workflow_role") != role:
                break
            expected_role = "reviewer" if role == "grader" else "worker"
            directive = params.get("directive")
            if (params.get("role") != expected_role or params.get("wait_for_completion") is not True
                or params.get("dispatch") is False or params.get("confirm") is True
                or not isinstance(directive, str) or input_digest not in directive
                or (isinstance(company_id, str) and params.get("company_id") != company_id)):
                break
            roles.add(role)
        else:
            if roles == EXPECTED_ROLES:
                valid.append(call_id)
    return [] if len(valid) == 1 else ["delegated workflow requires one successful company_tools_batch trace with all three governed child calls"]


def _authority_errors(report: dict, packet: dict, candidate_dir: Path | None, trace_path: Path | None) -> list[str]:
    if candidate_dir is None:
        return ["delegated workflow authoritative Company OS snapshot requires a candidate directory"]
    expected_path = candidate_dir / "delegated_improvement_authority.json"
    recorded = report.get("authority_path")
    path = _inside_file(candidate_dir, recorded)
    if path is None or path != expected_path.resolve() or report.get("authority_sha256") is None:
        return ["delegated workflow authoritative Company OS snapshot is missing or unsafe"]
    raw = path.read_bytes()
    if hashlib.sha256(raw).hexdigest() != report.get("authority_sha256"):
        return ["delegated workflow authoritative Company OS snapshot digest does not match"]
    try:
        authority = json.loads(raw)
    except (UnicodeDecodeError, json.JSONDecodeError):
        return ["delegated workflow authoritative Company OS snapshot is invalid JSON"]
    if not isinstance(authority, dict) or authority.get("schema") != "hsm.company_os.delegated_improvement_authority.v1":
        return ["delegated workflow authoritative Company OS snapshot schema is invalid"]
    story = authority.get("parent_story")
    run = story.get("run") if isinstance(story, dict) else None
    scope = story.get("scope") if isinstance(story, dict) else None
    receipts = story.get("receipts") if isinstance(story, dict) else None
    subagents = receipts.get("subagents") if isinstance(receipts, dict) else None
    parent_run_id = authority.get("parent_run_id")
    orchestrator = report.get("orchestrator")
    if (not isinstance(run, dict) or not isinstance(subagents, list) or len(subagents) != 3
        or not isinstance(parent_run_id, str) or not UUID_RE.fullmatch(parent_run_id)
        or run.get("id") != parent_run_id or run.get("task_id") != authority.get("task_id")
        or run.get("status") != "success" or not isinstance(scope, dict)
        or scope.get("company_id") != authority.get("company_id") or scope.get("run_id") != parent_run_id
        or not isinstance(orchestrator, dict) or authority.get("task_id") != orchestrator.get("task_id")
        or (isinstance(packet.get("company_id"), str) and authority.get("company_id") != packet["company_id"])):
        return ["delegated workflow authoritative parent run identity or status does not match"]
    try:
        trace_events = [json.loads(line) for line in trace_path.read_text(encoding="utf-8").splitlines() if line.strip()] if trace_path else []
    except (OSError, UnicodeDecodeError, json.JSONDecodeError):
        trace_events = []
    done_ids = {event.get("run_id") for event in trace_events if isinstance(event, dict) and event.get("type") == "done" and isinstance(event.get("run_id"), str)}
    if done_ids != {parent_run_id}:
        return ["delegated workflow authoritative parent run does not match the saved orchestrator trace"]
    child_runs = authority.get("child_runs")
    children = report.get("children")
    if not isinstance(child_runs, dict) or not isinstance(children, list):
        return ["delegated workflow authoritative child run details are missing"]
    for child in children:
        if not isinstance(child, dict) or not isinstance(child.get("receipt"), dict):
            continue
        receipt = child["receipt"]
        if not isinstance(receipt.get("run_id"), str) or not isinstance(receipt.get("spawn_id"), str):
            return ["delegated workflow authoritative child receipt has invalid identifiers"]
        spawn_rows = [row for row in subagents if isinstance(row, dict) and row.get("id") == receipt.get("spawn_id")]
        if len(spawn_rows) != 1:
            return ["delegated workflow authoritative spawn lineage does not match child receipt"]
        spawn = spawn_rows[0]
        if (spawn.get("parent_run_id") != parent_run_id or spawn.get("role") != receipt.get("role")
            or spawn.get("state") != "terminal" or spawn.get("child_status") != "success"
            or spawn.get("child_task_id") != receipt.get("task_id")
            or spawn.get("child_run_id") != receipt.get("run_id")):
            return ["delegated workflow authoritative spawn lineage does not match child receipt"]
        detail = child_runs.get(receipt.get("run_id"))
        child_run = detail.get("run") if isinstance(detail, dict) else None
        if (not isinstance(child_run, dict) or child_run.get("id") != receipt.get("run_id")
            or child_run.get("task_id") != receipt.get("task_id") or child_run.get("status") != "success"
            or child_run.get("summary") != receipt.get("summary")):
            return ["delegated workflow authoritative child run summary does not match receipt"]
    return []


def _transfer_errors(report: dict, candidate_dir: Path | None) -> list[str]:
    """Recheck the imported child blob inventory and every materialized byte."""
    if candidate_dir is None:
        return ["delegated matrix transfer requires a candidate directory"]
    path = _inside_file(candidate_dir, report.get("transfer_path"))
    expected = (candidate_dir / "delegated_matrix_transfer.json").resolve()
    if path != expected or not isinstance(report.get("transfer_sha256"), str):
        return ["governed delegated matrix transfer receipt is missing or unsafe"]
    raw = path.read_bytes()
    if hashlib.sha256(raw).hexdigest() != report["transfer_sha256"]:
        return ["governed delegated matrix transfer receipt digest differs from file bytes"]
    try:
        transfer = json.loads(raw)
    except (UnicodeDecodeError, json.JSONDecodeError):
        return ["governed delegated matrix transfer receipt is invalid JSON"]
    children = report.get("children")
    simulator = next((row for row in children if isinstance(row, dict) and row.get("role") == "simulator"), None) if isinstance(children, list) else None
    receipt = simulator.get("receipt") if isinstance(simulator, dict) else None
    runtimes = simulator.get("evidence", {}).get("runtimes") if isinstance(simulator, dict) and isinstance(simulator.get("evidence"), dict) else None
    authority_path = _inside_file(candidate_dir, report.get("authority_path"))
    try:
        authority = json.loads(authority_path.read_bytes()) if authority_path else None
    except (UnicodeDecodeError, json.JSONDecodeError):
        authority = None
    if (not isinstance(transfer, dict) or transfer.get("schema") != "hsm.company_os.delegated_matrix_transfer.v1"
        or not isinstance(receipt, dict) or not isinstance(runtimes, dict)
        or not isinstance(authority, dict)
        or transfer.get("company_id") != authority.get("company_id")
        or transfer.get("task_id") != receipt.get("task_id")
        or transfer.get("run_id") != receipt.get("run_id")
        or transfer.get("input_sha256") != report.get("input_sha256")):
        return ["governed delegated matrix transfer identity differs from child run"]
    imported = transfer.get("runtimes")
    if not isinstance(imported, dict) or set(imported) != {"speech_to_speech", "cascaded"}:
        return ["governed delegated matrix transfer needs both voice runtimes"]
    errors: list[str] = []
    for mode in ("speech_to_speech", "cascaded"):
        child = runtimes.get(mode)
        item = imported[mode]
        if not isinstance(child, dict) or not isinstance(item, dict):
            errors.append(f"{mode} governed transfer row is invalid")
            continue
        blob_index = item.get("blob_index")
        if (not isinstance(blob_index, dict)
            or blob_index.get("id") != child.get("bundle_artifact_id")
            or blob_index.get("company_id") != transfer["company_id"]
            or blob_index.get("task_id") != transfer["task_id"]
            or blob_index.get("run_id") != transfer["run_id"]
            or blob_index.get("artifact_type") != "company_os_voice_matrix_bundle"
            or blob_index.get("content_digest") != f"sha256:{child.get('bundle_sha256')}"
            or item.get("artifact_id") != child.get("bundle_artifact_id")
            or item.get("bundle_sha256") != child.get("bundle_sha256")
            or item.get("matrix_sha256") != child.get("matrix_sha256")
            or child.get("matrix_artifact") != {"path": f"delegated-matrices/{mode}/matrix.json", "sha256": item.get("matrix_sha256")}):
            errors.append(f"{mode} governed transfer does not match the simulator child blob receipt")
            continue
        files = item.get("files")
        if not isinstance(files, dict) or files.get("matrix.json") != item["matrix_sha256"]:
            errors.append(f"{mode} governed transfer file inventory is invalid")
            continue
        archive_copy = _inside_file(candidate_dir, f"delegated-matrices/{mode}/bundle.zip")
        if archive_copy is None or hashlib.sha256(archive_copy.read_bytes()).hexdigest() != item["bundle_sha256"]:
            errors.append(f"{mode} governed transfer archive is missing or changed")
        for relative, declared in files.items():
            if not isinstance(relative, str) or not isinstance(declared, str) or not SHA256_RE.fullmatch(declared):
                errors.append(f"{mode} governed transfer contains an invalid file digest")
                continue
            materialized = _inside_file(candidate_dir, f"delegated-matrices/{mode}/{relative}")
            if materialized is None or not materialized.is_relative_to((candidate_dir / "delegated-matrices" / mode).resolve()):
                errors.append(f"{mode} governed transfer file is missing or unsafe")
            elif hashlib.sha256(materialized.read_bytes()).hexdigest() != declared:
                errors.append(f"{mode} governed transfer file digest differs from receipt")
    return errors


def validate_report(
    report: Any,
    *,
    candidate_id: str,
    trace_path: Path | None = None,
    input_packet_path: Path | None = None,
    candidate_dir: Path | None = None,
) -> list[str]:
    """Return blockers; an empty list means the persisted workflow evidence is valid."""
    errors: list[str] = []
    if not isinstance(report, dict) or report.get("schema") != WORKFLOW_SCHEMA:
        return ["delegated workflow report has an unsupported schema"]
    if report.get("candidate_id") != candidate_id:
        errors.append("delegated workflow candidate_id does not match")
    if report.get("status") != "complete" or report.get("blockers") not in (None, []):
        errors.append("delegated workflow report is not complete or contains blockers")
    input_digest = report.get("input_sha256")
    if not isinstance(input_digest, str) or not SHA256_RE.fullmatch(input_digest):
        errors.append("delegated workflow input_sha256 must be lowercase SHA-256")
    packet: dict[str, Any] = {}
    if input_packet_path is not None:
        if not input_packet_path.is_file() or input_packet_path.is_symlink():
            errors.append("delegated workflow input packet is missing or unsafe")
        else:
            try:
                packet = json.loads(input_packet_path.read_text(encoding="utf-8"))
                if not isinstance(packet, dict):
                    raise TypeError("input packet must be an object")
                packet_digest = packet.pop("input_sha256")
                canonical = json.dumps(packet, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode("utf-8")
                actual_packet_digest = hashlib.sha256(canonical).hexdigest()
                if packet_digest != input_digest or actual_packet_digest != input_digest:
                    errors.append("delegated workflow input packet digest does not match")
                recorded_input = report.get("input_packet_path")
                if not isinstance(recorded_input, str) or Path(recorded_input).resolve() != input_packet_path.resolve():
                    errors.append("delegated workflow report does not name the verified input packet")
                if packet.get("candidate_id") != candidate_id:
                    errors.append("delegated workflow input packet candidate_id does not match")
                source_digest = packet.get("source_trace_sha256")
                source_path = _inside_file(candidate_dir, packet.get("source_trace_path")) if candidate_dir is not None else None
                if not isinstance(source_digest, str) or not SHA256_RE.fullmatch(source_digest) or source_path is None:
                    errors.append("delegated workflow source trace path or digest is missing or unsafe")
                elif hashlib.sha256(source_path.read_bytes()).hexdigest() != source_digest:
                    errors.append("delegated workflow source trace digest does not match")
            except (OSError, json.JSONDecodeError, KeyError, TypeError):
                errors.append("delegated workflow input packet is invalid")
                packet = {}
        if candidate_dir is not None:
            try:
                input_packet_path.resolve(strict=True).relative_to(candidate_dir.resolve(strict=True))
            except (OSError, ValueError):
                errors.append("delegated workflow input packet must stay inside its candidate directory")

    children = report.get("children")
    if not isinstance(children, list):
        errors.append("delegated workflow children must be an array")
        children = []
    roles = [row.get("role") if isinstance(row.get("role"), str) else None for row in children if isinstance(row, dict)]
    if len(children) != 3 or set(roles) != EXPECTED_ROLES or len(roles) != len(children):
        errors.append("delegated workflow must contain exactly one harness, simulator, and grader child")

    seen_ids: set[str] = set()
    scenario_id: str | None = None
    grader_ids: set[str] = set()
    matrix_ids: dict[str, set[str]] = {}
    for child in children:
        if not isinstance(child, dict):
            errors.append("delegated workflow child rows must be objects")
            continue
        role = child.get("role")
        if not isinstance(role, str) or role not in EXPECTED_ROLES:
            continue
        if child.get("status") != "success":
            errors.append(f"{role} child did not report successful completion")
            continue
        spawn_id = child.get("spawn_id")
        run_id = child.get("run_id")
        summary = child.get("summary")
        if not isinstance(spawn_id, str) or not UUID_RE.fullmatch(spawn_id):
            errors.append(f"{role} child has an invalid spawn UUID")
            continue
        if not isinstance(run_id, str) or not UUID_RE.fullmatch(run_id):
            errors.append(f"{role} child has an invalid run UUID")
            continue
        receipt = child.get("receipt")
        expected_role = "reviewer" if role == "grader" else "worker"
        if not isinstance(receipt, dict) or any((
            receipt.get("schema") != RECEIPT_SCHEMA,
            receipt.get("status") != "success",
            receipt.get("role") != expected_role,
            receipt.get("workflow_role") != role,
            receipt.get("spawn_id") != spawn_id,
            receipt.get("run_id") != run_id,
            receipt.get("summary") != summary,
        )):
            errors.append(f"{role} child report does not preserve its machine-readable Company OS receipt")
            continue
        task_id = receipt.get("task_id")
        if not isinstance(task_id, str) or not UUID_RE.fullmatch(task_id):
            errors.append(f"{role} child receipt has an invalid task UUID")
            continue
        current_ids = {spawn_id, run_id, task_id}
        if len(current_ids) != 3:
            errors.append(f"{role} child receipt reuses its own task, run, or spawn ID")
            continue
        if seen_ids.intersection(current_ids):
            errors.append(f"{role} child receipt reuses another child's task, run, or spawn ID")
            continue
        seen_ids.update(current_ids)

        try:
            child_summary = json.loads(summary) if isinstance(summary, str) else None
        except json.JSONDecodeError:
            child_summary = None
        if (
            not isinstance(child_summary, dict)
            or child_summary.get("schema") != CHILD_SCHEMA
            or child_summary.get("workflow_role") != role
            or child_summary.get("status") != "success"
            or child_summary.get("input_sha256") != input_digest
        ):
            errors.append(f"{role} child summary is missing its role/status/input digest receipt")
            continue
        evidence = child.get("evidence")
        if not isinstance(evidence, dict) or evidence != child_summary.get("evidence"):
            errors.append(f"{role} child evidence does not match its exact run summary")
            continue
        if role == "harness":
            scenario = evidence.get("scenario_card")
            scenario_valid = (
                isinstance(scenario, dict)
                and isinstance(scenario.get("scenario_id"), str)
                and bool(scenario["scenario_id"].strip())
                and isinstance(scenario.get("expected_end_state"), (str, dict, list))
                and bool(scenario["expected_end_state"])
                and isinstance(scenario.get("expected_tools"), list)
                and all(isinstance(tool, str) and tool.strip() for tool in scenario["expected_tools"])
                and isinstance(scenario.get("deterministic_evidence"), list)
                and bool(scenario["deterministic_evidence"])
            )
            if not all(isinstance(evidence.get(field), (str, dict)) and evidence[field] for field in ("root_cause", "fix")) or not scenario_valid:
                errors.append(f"{role} child lacks one root cause, one fix, or a complete deterministic scenario card")
            else:
                scenario_id = scenario["scenario_id"].strip()
        elif role == "simulator":
            runtimes = evidence.get("runtimes")
            if not isinstance(runtimes, dict) or any(
                not isinstance(runtimes.get(runtime), dict)
                or runtimes[runtime].get("verdict") != "pass"
                or not isinstance(runtimes[runtime].get("matrix_sha256"), str)
                or not SHA256_RE.fullmatch(runtimes[runtime]["matrix_sha256"])
                for runtime in ("speech_to_speech", "cascaded")
            ):
                errors.append("simulator child must provide passing voice matrices with valid digests for both runtimes")
            elif candidate_dir is not None:
                for runtime in ("speech_to_speech", "cascaded"):
                    runtime_evidence = runtimes[runtime]
                    artifact = runtime_evidence.get("matrix_artifact")
                    path = _inside_file(candidate_dir, artifact.get("path")) if isinstance(artifact, dict) else None
                    if path is None or artifact.get("sha256") != runtime_evidence["matrix_sha256"]:
                        errors.append(f"{runtime} matrix artifact is missing or unsafe")
                        continue
                    if hashlib.sha256(path.read_bytes()).hexdigest() != runtime_evidence["matrix_sha256"]:
                        errors.append(f"{runtime} matrix artifact digest does not match")
                        continue
                    try:
                        matrix = json.loads(path.read_text(encoding="utf-8"))
                    except (OSError, UnicodeDecodeError, json.JSONDecodeError):
                        errors.append(f"{runtime} matrix artifact is invalid JSON")
                        continue
                    if (not isinstance(matrix, dict) or matrix.get("schema_version") != "hsm.company_os.voice_eval_matrix.v1"
                        or matrix.get("candidate_id") != candidate_id or matrix.get("runtime_mode") != runtime
                        or not isinstance(matrix.get("scenarios"), list) or not matrix["scenarios"]):
                        errors.append(f"{runtime} matrix artifact has invalid candidate/runtime/scenario binding")
                        continue
                    rows = matrix["scenarios"]
                    ids = [row.get("scenario_id") for row in rows if isinstance(row, dict)]
                    if (len(ids) != len(rows) or any(not isinstance(value, str) or not value.strip() for value in ids)
                        or len(ids) != len(set(ids)) or any(
                        row.get("outcome") != "success" or row.get("finalized") is not True for row in rows
                    )):
                        errors.append(f"{runtime} matrix artifact contains failed or duplicate scenarios")
                    else:
                        matrix_ids[runtime] = set(ids)
        elif role == "grader":
            cases = evidence.get("cases")
            if not isinstance(cases, list) or not cases or any(
                not isinstance(case, dict)
                or not isinstance(case.get("scenario_id"), str)
                or not case.get("scenario_id", "").strip()
                or not isinstance(case.get("deterministic_evidence"), list)
                or not case.get("deterministic_evidence")
                or not isinstance(case.get("judge_provenance"), dict)
                or not case.get("judge_provenance")
                for case in cases
            ):
                errors.append("grader child must provide deterministic evidence and judge provenance for every scenario")
            else:
                grader_ids = {case["scenario_id"].strip() for case in cases}
                if len(grader_ids) != len(cases):
                    errors.append("grader child has duplicate scenario IDs")

    if scenario_id is not None:
        if grader_ids != {scenario_id}:
            errors.append("grader child scenario IDs do not match the harness scenario")
        for runtime, ids in matrix_ids.items():
            if ids != {scenario_id}:
                errors.append(f"{runtime} matrix scenario IDs do not match the harness scenario")

    orchestrator = report.get("orchestrator")
    if not isinstance(orchestrator, dict) or orchestrator.get("finalized") is not True:
        errors.append("orchestrator run did not finish successfully")
    else:
        if not isinstance(orchestrator.get("task_id"), str) or not UUID_RE.fullmatch(orchestrator["task_id"]):
            errors.append("orchestrator report has an invalid task UUID")
        trace_digest = orchestrator.get("trace_sha256")
        if not isinstance(trace_digest, str) or not SHA256_RE.fullmatch(trace_digest):
            errors.append("orchestrator report has an invalid trace digest")
        if trace_path is not None:
            if not trace_path.is_file() or trace_path.is_symlink():
                errors.append("delegated workflow orchestrator trace is missing or unsafe")
            else:
                actual = hashlib.sha256(trace_path.read_bytes()).hexdigest()
                if actual != trace_digest:
                    errors.append("delegated workflow orchestrator trace digest does not match")
                if isinstance(input_digest, str) and SHA256_RE.fullmatch(input_digest):
                    errors.extend(_delegation_trace_errors(trace_path, input_digest, packet.get("company_id")))
                recorded_path = orchestrator.get("trace_path")
                if not isinstance(recorded_path, str) or Path(recorded_path).resolve() != trace_path.resolve():
                    errors.append("delegated workflow report does not name the verified orchestrator trace")
            if candidate_dir is not None:
                try:
                    trace_path.resolve(strict=True).relative_to(candidate_dir.resolve(strict=True))
                except (OSError, ValueError):
                    errors.append("delegated workflow trace must stay inside its candidate directory")

    errors.extend(_authority_errors(report, packet, candidate_dir, trace_path))
    errors.extend(_transfer_errors(report, candidate_dir))
    return errors
