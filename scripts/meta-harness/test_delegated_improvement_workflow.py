#!/usr/bin/env python3
"""Contract tests for digest-bound governed improvement child receipts."""

from __future__ import annotations

import json
import hashlib
import asyncio
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

REPO = Path(__file__).resolve().parents[2]
MH = REPO / "scripts" / "meta-harness"
sys.path.insert(0, str(MH))

_data_dir = tempfile.TemporaryDirectory(prefix="hsm-meta-harness-test-")
_previous_data_dir = os.environ.get("HSM_META_HARNESS_DATA_DIR")
os.environ["HSM_META_HARNESS_DATA_DIR"] = _data_dir.name
import meta_harness  # noqa: E402
from delegated_improvement_gate import validate_report  # noqa: E402

if _previous_data_dir is None:
    os.environ.pop("HSM_META_HARNESS_DATA_DIR", None)
else:
    os.environ["HSM_META_HARNESS_DATA_DIR"] = _previous_data_dir


class DelegatedImprovementWorkflowTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temp_dir = tempfile.TemporaryDirectory(prefix="hsm-delegated-report-")
        self.root = Path(self.temp_dir.name)
        self.trace_path = self.root / "results" / "delegated_improvement_workflow.ndjson"
        self.trace_path.parent.mkdir()
        self.trace_path.write_text('{"type":"done","finalized":true}\n', encoding="utf-8")
        self.source_path = self.root / "results" / "source.ndjson"
        self.source_path.write_text('{"type":"done","finalized":false}\n', encoding="utf-8")
        packet = {
            "schema": "hsm.company_os.delegated_improvement_input.v1",
            "candidate_id": "candidate-1",
            "source_trace_path": str(self.source_path),
            "source_trace_sha256": hashlib.sha256(self.source_path.read_bytes()).hexdigest(),
        }
        canonical = json.dumps(packet, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode("utf-8")
        self.input_digest = hashlib.sha256(canonical).hexdigest()
        packet["input_sha256"] = self.input_digest
        self.input_packet_path = self.root / "delegated_improvement_input.json"
        self.input_packet_path.write_text(json.dumps(packet, indent=2), encoding="utf-8")
        self.authority_path = self.root / "delegated_improvement_authority.json"

    def tearDown(self) -> None:
        self.temp_dir.cleanup()

    def report(self) -> dict:
        scenario = {
            "scenario_id": "scenario-1",
            "expected_end_state": "the requested record exists",
            "expected_tools": ["company_create_task"],
            "deterministic_evidence": [{"check": "task_created", "expected": True}],
        }
        evidence_by_role = {
            "harness": {
                "root_cause": "the request omitted its owner",
                "fix": "require an owner in the dispatch flow",
                "scenario_card": scenario,
            },
            "simulator": {
                "runtimes": {
                    runtime: self.matrix_evidence(runtime)
                    for runtime in ("speech_to_speech", "cascaded")
                }
            },
            "grader": {
                "cases": [{
                    "scenario_id": "scenario-1",
                    "deterministic_evidence": [{"check": "task_created", "observed": True}],
                    "judge_provenance": {"model": "pinned-judge", "score": 0.95},
                }]
            },
        }
        children = []
        calls = []
        for index, (workflow_role, evidence) in enumerate(evidence_by_role.items(), start=1):
            governance_role = "reviewer" if workflow_role == "grader" else "worker"
            summary = json.dumps({
                "schema": "hsm.company_os.delegated_child_result.v1",
                "workflow_role": workflow_role,
                "status": "success",
                "input_sha256": self.input_digest,
                "evidence": evidence,
            })
            ids = {
                "spawn_id": f"00000000-0000-4000-8000-{index:012d}",
                "run_id": f"10000000-0000-4000-8000-{index:012d}",
                "task_id": f"20000000-0000-4000-8000-{index:012d}",
            }
            receipt = {
                "schema": "hsm.company_os.delegated_child_receipt.v1",
                "status": "success",
                "role": governance_role,
                "workflow_role": workflow_role,
                **ids,
                "summary": summary,
            }
            children.append({
                "role": workflow_role,
                "receipt": receipt,
                "spawn_id": ids["spawn_id"],
                "run_id": ids["run_id"],
                "status": "success",
                "summary": summary,
                "evidence": evidence,
            })
            calls.append({
                "id": workflow_role,
                "tool": "company_delegate_subagent",
                "params": {
                    "role": governance_role,
                    "workflow_role": workflow_role,
                    "wait_for_completion": True,
                    "directive": f"INPUT_PACKET input_sha256={self.input_digest}",
                },
            })
        self.trace_path.write_text("".join(json.dumps(event) + "\n" for event in [
            {"type": "runtime", "payload": {"event_type": "tool_start", "tool_name": "company_tools_batch", "call_id": "batch-1", "input": {"mode": "parallel", "calls": calls}}},
            {"type": "runtime", "payload": {"event_type": "tool_complete", "tool_name": "company_tools_batch", "call_id": "batch-1", "success": True}},
            {"type": "done", "finalized": True, "run_id": "40000000-0000-4000-8000-000000000001"},
        ]), encoding="utf-8")
        parent_run_id = "40000000-0000-4000-8000-000000000001"
        authority = {
            "schema": "hsm.company_os.delegated_improvement_authority.v1",
            "company_id": "50000000-0000-4000-8000-000000000001",
            "parent_run_id": parent_run_id,
            "task_id": "30000000-0000-4000-8000-000000000001",
            "parent_story": {
                "scope": {"company_id": "50000000-0000-4000-8000-000000000001", "run_id": parent_run_id},
                "run": {"id": parent_run_id, "task_id": "30000000-0000-4000-8000-000000000001", "status": "success"},
                "receipts": {"subagents": [{
                    "id": child["spawn_id"],
                    "parent_run_id": parent_run_id,
                    "role": child["receipt"]["role"],
                    "state": "terminal",
                    "child_task_id": child["receipt"]["task_id"],
                    "child_run_id": child["run_id"],
                    "child_status": "success",
                } for child in children]},
            },
            "child_runs": {child["run_id"]: {"run": {
                "id": child["run_id"], "task_id": child["receipt"]["task_id"],
                "status": "success", "summary": child["summary"],
            }} for child in children},
        }
        self.authority_path.write_text(json.dumps(authority), encoding="utf-8")
        simulator = children[1]
        transfer = {
            "schema": "hsm.company_os.delegated_matrix_transfer.v1",
            "company_id": authority["company_id"],
            "task_id": simulator["receipt"]["task_id"],
            "run_id": simulator["run_id"],
            "input_sha256": self.input_digest,
            "runtimes": {},
        }
        for runtime, item in simulator["evidence"]["runtimes"].items():
            transfer["runtimes"][runtime] = {
                "artifact_id": item["bundle_artifact_id"],
                "bundle_sha256": item["bundle_sha256"],
                "matrix_sha256": item["matrix_sha256"],
                "files": {"matrix.json": item["matrix_sha256"]},
                "blob_index": {
                    "id": item["bundle_artifact_id"], "company_id": authority["company_id"],
                    "task_id": simulator["receipt"]["task_id"], "run_id": simulator["run_id"],
                    "artifact_type": "company_os_voice_matrix_bundle",
                    "content_digest": "sha256:" + item["bundle_sha256"],
                },
            }
        self.transfer_path = self.root / "delegated_matrix_transfer.json"
        self.transfer_path.write_text(json.dumps(transfer), encoding="utf-8")
        return {
            "schema": "hsm.company_os.delegated_improvement_workflow.v1",
            "candidate_id": "candidate-1",
            "input_sha256": self.input_digest,
            "status": "complete",
            "children": children,
            "authority_path": str(self.authority_path),
            "authority_sha256": hashlib.sha256(self.authority_path.read_bytes()).hexdigest(),
            "transfer_path": str(self.transfer_path),
            "transfer_sha256": hashlib.sha256(self.transfer_path.read_bytes()).hexdigest(),
        }

    def matrix_evidence(self, runtime: str) -> dict:
        path = self.root / "delegated-matrices" / runtime / "matrix.json"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps({
            "schema_version": "hsm.company_os.voice_eval_matrix.v1",
            "candidate_id": "candidate-1",
            "runtime_mode": runtime,
            "scenarios": [{"scenario_id": "scenario-1", "outcome": "success", "finalized": True}],
        }), encoding="utf-8")
        (path.parent / "bundle.zip").write_bytes(f"bundle-{runtime}".encode())
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        artifact_id = f"30000000-0000-4000-8000-{1 if runtime == 'speech_to_speech' else 2:012d}"
        return {"verdict": "pass", "matrix_sha256": digest,
                "matrix_artifact": {"path": path.relative_to(self.root).as_posix(), "sha256": digest},
                "bundle_artifact_id": artifact_id,
                "bundle_sha256": hashlib.sha256(f"bundle-{runtime}".encode()).hexdigest()}

    def validate(self, report: dict) -> dict:
        result = {
            "response": json.dumps(report),
            "task_id": "30000000-0000-4000-8000-000000000001",
            "score": 1.0,
            "finalized": True,
            "error": False,
            "tool_calls": 3,
            "run_id": "40000000-0000-4000-8000-000000000001",
        }
        return meta_harness._validate_delegated_workflow_reply(
            result,
            candidate_id="candidate-1",
            input_digest=self.input_digest,
            trace_path=self.trace_path,
            input_packet_path=self.input_packet_path,
            authority_path=self.authority_path,
        )

    def test_accepts_three_distinct_complete_child_receipts(self) -> None:
        report = self.validate(self.report())
        self.assertEqual(report["status"], "complete", report["blockers"])
        self.assertEqual(report["blockers"], [])

    def test_rejects_child_receipt_with_wrong_workflow_role(self) -> None:
        report = self.report()
        report["children"][0]["receipt"]["workflow_role"] = "simulator"
        validated = self.validate(report)
        self.assertEqual(validated["status"], "blocked")
        self.assertTrue(any("machine-readable Company OS receipt" in item for item in validated["blockers"]))

    def test_rejects_child_task_id_reused_by_another_receipt(self) -> None:
        report = self.report()
        report["children"][1]["receipt"]["task_id"] = report["children"][0]["receipt"]["task_id"]
        validated = self.validate(report)
        self.assertEqual(validated["status"], "blocked")
        self.assertTrue(any("reuses another child's" in item for item in validated["blockers"]))

    def test_persisted_report_requires_matching_orchestrator_trace_digest(self) -> None:
        report = self.validate(self.report())
        self.assertEqual(report["status"], "complete", report["blockers"])
        self.assertEqual(
            validate_report(report, candidate_id="candidate-1", trace_path=self.trace_path, input_packet_path=self.input_packet_path, candidate_dir=self.root),
            [],
        )
        self.trace_path.write_text('{"type":"tampered"}\n', encoding="utf-8")
        errors = validate_report(report, candidate_id="candidate-1", trace_path=self.trace_path, input_packet_path=self.input_packet_path, candidate_dir=self.root)
        self.assertTrue(any("trace digest does not match" in item for item in errors), errors)

    def test_persisted_report_rejects_blocked_status_even_with_valid_children(self) -> None:
        report = self.validate(self.report())
        report["status"] = "blocked"
        errors = validate_report(report, candidate_id="candidate-1", trace_path=self.trace_path, input_packet_path=self.input_packet_path, candidate_dir=self.root)
        self.assertTrue(any("not complete" in item for item in errors), errors)

    def test_persisted_report_requires_matching_trace_derived_input_packet(self) -> None:
        report = self.validate(self.report())
        self.input_packet_path.write_text('{"input_sha256":"' + self.input_digest + '"}', encoding="utf-8")
        errors = validate_report(report, candidate_id="candidate-1", trace_path=self.trace_path, input_packet_path=self.input_packet_path, candidate_dir=self.root)
        self.assertTrue(any("input packet digest does not match" in item for item in errors), errors)

    def test_persisted_report_rejects_malformed_role_without_crashing(self) -> None:
        report = self.validate(self.report())
        report["children"][0]["role"] = {"unexpected": "object"}
        errors = validate_report(report, candidate_id="candidate-1", trace_path=self.trace_path, input_packet_path=self.input_packet_path, candidate_dir=self.root)
        self.assertTrue(any("exactly one harness" in item for item in errors), errors)

    def test_rejects_synthetic_children_without_delegation_events(self) -> None:
        report_data = self.report()
        self.trace_path.write_text('{"type":"done","finalized":true}\n', encoding="utf-8")
        report = self.validate(report_data)
        self.assertEqual(report["status"], "blocked")
        self.assertTrue(any("company_tools_batch" in item for item in report["blockers"]), report["blockers"])

    def test_rejects_source_trace_changed_after_packet_creation(self) -> None:
        report = self.validate(self.report())
        self.source_path.write_text('{"type":"done","finalized":true}\n', encoding="utf-8")
        errors = validate_report(report, candidate_id="candidate-1", trace_path=self.trace_path, input_packet_path=self.input_packet_path, candidate_dir=self.root)
        self.assertTrue(any("source trace digest" in item for item in errors), errors)

    def test_rejects_grader_case_for_another_scenario(self) -> None:
        report = self.report()
        grader = report["children"][2]
        grader["evidence"]["cases"][0]["scenario_id"] = "unrelated"
        grader["summary"] = json.dumps(json.loads(grader["summary"]) | {"evidence": grader["evidence"]})
        grader["receipt"]["summary"] = grader["summary"]
        validated = self.validate(report)
        self.assertTrue(any("scenario" in item for item in validated["blockers"]), validated["blockers"])

    def test_rejects_unresolvable_simulator_matrix_digest(self) -> None:
        report_data = self.report()
        (self.root / "delegated-matrices/cascaded/matrix.json").unlink()
        report = self.validate(report_data)
        self.assertTrue(any("matrix artifact" in item for item in report["blockers"]), report["blockers"])

    def test_rejects_missing_or_tampered_governed_transfer_receipt(self) -> None:
        report_data = self.report()
        self.transfer_path.unlink()
        report = self.validate(report_data)
        self.assertTrue(any("transfer receipt" in item for item in report["blockers"]), report["blockers"])

        self.transfer_path.write_text('{"forged":true}', encoding="utf-8")
        report_data["transfer_sha256"] = hashlib.sha256(b'{"forged":true}').hexdigest()
        report = self.validate(report_data)
        self.assertTrue(any("transfer identity" in item for item in report["blockers"]), report["blockers"])

    def test_rejects_forged_child_lineage_against_authoritative_story(self) -> None:
        report_data = self.report()
        authority = json.loads(self.authority_path.read_text(encoding="utf-8"))
        authority["parent_story"]["receipts"]["subagents"][0]["child_run_id"] = "99999999-0000-4000-8000-000000000001"
        self.authority_path.write_text(json.dumps(authority), encoding="utf-8")
        report_data["authority_sha256"] = hashlib.sha256(self.authority_path.read_bytes()).hexdigest()
        validated = self.validate(report_data)
        self.assertTrue(any("authoritative" in item for item in validated["blockers"]), validated["blockers"])

    def test_rejects_missing_authoritative_snapshot(self) -> None:
        report_data = self.report()
        self.authority_path.unlink()
        validated = self.validate(report_data)
        self.assertTrue(any("authoritative" in item for item in validated["blockers"]), validated["blockers"])

    def test_fetches_authoritative_child_runs_through_read_only_api(self) -> None:
        self.report()
        expected = json.loads(self.authority_path.read_text(encoding="utf-8"))
        self.authority_path.unlink()
        requests = []

        class Response:
            def __init__(self, body: dict) -> None:
                self.body = body

            def raise_for_status(self) -> None:
                pass

            def json(self) -> dict:
                return self.body

        class Client:
            def __init__(self, **kwargs: object) -> None:
                self.headers = kwargs["headers"]

            async def __aenter__(self) -> "Client":
                return self

            async def __aexit__(self, *_args: object) -> None:
                pass

            async def get(self, url: str) -> Response:
                requests.append(url)
                if url.endswith("/story"):
                    return Response(expected["parent_story"])
                return Response(expected["child_runs"][url.rsplit("/", 1)[-1]])

        with patch("httpx.AsyncClient", Client), patch.dict(os.environ, {"OPERATOR_SECRET": "test-secret"}):
            error = asyncio.run(meta_harness._fetch_delegated_authority(
                expected["company_id"], expected["task_id"], self.trace_path,
                self.authority_path, "http://company-os.test",
            ))
        self.assertIsNone(error)
        self.assertEqual(len(requests), 4)
        self.assertEqual(json.loads(self.authority_path.read_text(encoding="utf-8")), expected)


if __name__ == "__main__":
    unittest.main()
