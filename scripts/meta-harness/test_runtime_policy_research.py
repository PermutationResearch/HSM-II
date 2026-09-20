#!/usr/bin/env python3
"""Behavior tests for governed runtime-mechanism research artifacts."""

from __future__ import annotations

import unittest
import json
import subprocess
import sys
import tempfile
from pathlib import Path

from runtime_policy_research import (
    build_research_contract,
    execute_research_pipeline,
    propose_runtime_policy_delta,
    record_candidate_evaluation,
    task_set_digest,
)
from company_os_promote_runtime_policy import build_research_delta_payload


FROZEN_METRICS = {
    "quality_score": {"minimum_delta": 0.0},
    "success_rate": {"maximum_drop": 0.01},
    "visible_output_bytes": {"maximum_ratio": 0.75},
    "input_tokens": {"maximum_ratio": 0.80},
    "cost_usd": {"maximum_ratio": 1.00},
}


class RuntimePolicyResearchTests(unittest.TestCase):
    def test_contract_cli_seals_explicit_task_partitions(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            metrics_path = root / "metrics.json"
            output_path = root / "contract.json"
            metrics_path.write_text(json.dumps(FROZEN_METRICS), encoding="utf-8")
            proc = subprocess.run(
                [
                    sys.executable,
                    str(Path(__file__).with_name("runtime_policy_research.py")),
                    "seal-contract",
                    "--search-task-id",
                    "search-b",
                    "--search-task-id",
                    "search-a",
                    "--held-out-task-id",
                    "held-a",
                    "--frozen-metrics",
                    str(metrics_path),
                    "--out",
                    str(output_path),
                ],
                capture_output=True,
                text=True,
            )

            self.assertEqual(proc.returncode, 0, proc.stderr)
            contract = json.loads(output_path.read_text(encoding="utf-8"))
            self.assertEqual(
                contract["search_set"]["task_ids"], ["search-a", "search-b"]
            )
            self.assertEqual(contract["held_out_set"]["task_ids"], ["held-a"])
            self.assertTrue(contract["sealed"])

    def test_contract_seals_disjoint_search_and_held_out_tasks(self) -> None:
        contract = build_research_contract(
            search_task_ids=["search-b", "search-a"],
            held_out_task_ids=["held-b", "held-a"],
            frozen_metrics=FROZEN_METRICS,
        )

        self.assertEqual(
            contract["schema_version"], "hsm.runtime_policy_research_contract.v1"
        )
        self.assertEqual(contract["search_set"]["task_ids"], ["search-a", "search-b"])
        self.assertEqual(
            contract["search_set"]["sha256"],
            task_set_digest(["search-a", "search-b"]),
        )
        self.assertTrue(contract["sealed"])

        with self.assertRaisesRegex(ValueError, "must be disjoint"):
            build_research_contract(
                search_task_ids=["same"],
                held_out_task_ids=["same"],
                frozen_metrics=FROZEN_METRICS,
            )

    def test_proposal_is_a_typed_review_only_runtime_policy_delta(self) -> None:
        contract = build_research_contract(
            search_task_ids=["search-a"],
            held_out_task_ids=["held-a"],
            frozen_metrics=FROZEN_METRICS,
        )

        proposal = propose_runtime_policy_delta(
            contract=contract,
            candidate_id="receipt-v1",
            parent_candidate_id="preview-control",
            generation=0,
            failure_tags=["context_loss", "large_tool_output"],
        )

        delta = proposal["runtime_policy_delta"]
        self.assertEqual(delta["schema_version"], "hsm.runtime_policy_delta.v1")
        self.assertEqual(delta["policy_kind"], "observation_projection")
        self.assertEqual(
            delta["patch"]["observation_projection"],
            {"mode": "verified_evidence_receipt", "max_quote_lines": 4},
        )
        self.assertEqual(delta["apply_policy"], "review_only")
        self.assertTrue(delta["human_approval_required"])
        self.assertFalse(delta["activation_authorized"])
        self.assertEqual(proposal["lineage"]["parent_candidate_id"], "preview-control")
        self.assertEqual(proposal["lineage"]["generation"], 0)

    def test_evaluation_persists_economics_quality_lineage_and_rollback_evidence(
        self,
    ) -> None:
        contract = build_research_contract(
            search_task_ids=["search-a"],
            held_out_task_ids=["held-a"],
            frozen_metrics=FROZEN_METRICS,
        )
        proposal = propose_runtime_policy_delta(
            contract=contract,
            candidate_id="receipt-v1",
            parent_candidate_id="preview-control",
            generation=0,
            failure_tags=["large_tool_output"],
        )
        search = self._summary(
            contract, "search_set", quality=0.82, visible_bytes=700, input_tokens=750
        )
        held_out = self._summary(
            contract, "held_out_set", quality=0.81, visible_bytes=720, input_tokens=780
        )
        release = {
            "schema_version": "hsm.eval_release_gate_report.v1",
            "verdict": "pass",
            "candidate_id": "receipt-v1",
            "candidate_artifact_sha256": "a" * 64,
            "baseline_artifact_sha256": "b" * 64,
            "matrix_cell_count": 18,
            "findings": [],
            "metrics": {},
        }
        rollback = {
            "tested": True,
            "target_policy": "immediate_preview",
            "evidence_sha256": "c" * 64,
        }

        record = record_candidate_evaluation(
            proposal=proposal,
            search_summary=search,
            held_out_summary=held_out,
            release_matrix_report=release,
            rollback_evidence=rollback,
        )

        self.assertEqual(record["decision"], "eligible_for_human_review")
        self.assertEqual(record["promotion_status"], "review_required")
        self.assertFalse(record["activation_authorized"])
        self.assertEqual(record["lineage"], proposal["lineage"])
        self.assertEqual(
            record["evidence"]["held_out"]["candidate"]["activation_count"], 20
        )
        self.assertEqual(
            record["evidence"]["held_out"]["candidate"]["failure_tags"], []
        )
        self.assertEqual(record["rollback_evidence"], rollback)

        payload = build_research_delta_payload(
            research_record_path=Path("runs/research/receipt-v1.json"),
            research_record=record,
            title="Observation receipt candidate",
            source_ref="runs/research/receipt-v1.json",
        )
        self.assertEqual(payload["source"], "meta_harness_runtime_research")
        self.assertEqual(payload["delta"]["apply_policy"], "review_only")
        self.assertFalse(payload["delta"]["activation_authorized"])
        self.assertEqual(payload["evidence"]["record_sha256"], record["record_sha256"])
        self.assertEqual(payload["evidence"]["promotion_status"], "review_required")

    def test_evaluation_fails_closed_on_task_seal_mismatch(self) -> None:
        contract = build_research_contract(
            search_task_ids=["search-a"],
            held_out_task_ids=["held-a"],
            frozen_metrics=FROZEN_METRICS,
        )
        proposal = propose_runtime_policy_delta(
            contract=contract,
            candidate_id="receipt-v1",
            parent_candidate_id=None,
            generation=0,
            failure_tags=[],
        )
        search = self._summary(
            contract, "search_set", quality=0.82, visible_bytes=700, input_tokens=750
        )
        held_out = self._summary(
            contract, "held_out_set", quality=0.81, visible_bytes=720, input_tokens=780
        )
        held_out["task_set_sha256"] = "0" * 64

        with self.assertRaisesRegex(ValueError, "held_out task-set seal mismatch"):
            record_candidate_evaluation(
                proposal=proposal,
                search_summary=search,
                held_out_summary=held_out,
                release_matrix_report={
                    "schema_version": "hsm.eval_release_gate_report.v1",
                    "verdict": "pass",
                    "candidate_id": "receipt-v1",
                },
                rollback_evidence={"tested": True},
            )

    def test_evaluation_fails_closed_on_candidate_binding_mismatch(self) -> None:
        contract = build_research_contract(
            search_task_ids=["search-a"],
            held_out_task_ids=["held-a"],
            frozen_metrics=FROZEN_METRICS,
        )
        proposal = propose_runtime_policy_delta(
            contract=contract,
            candidate_id="receipt-v1",
            parent_candidate_id=None,
            generation=0,
            failure_tags=[],
        )
        search = self._summary(
            contract, "search_set", quality=0.82, visible_bytes=700, input_tokens=750
        )
        search["candidate_id"] = "different-candidate"
        held_out = self._summary(
            contract, "held_out_set", quality=0.81, visible_bytes=720, input_tokens=780
        )

        with self.assertRaisesRegex(ValueError, "search candidate binding mismatch"):
            record_candidate_evaluation(
                proposal=proposal,
                search_summary=search,
                held_out_summary=held_out,
                release_matrix_report={},
                rollback_evidence={},
            )

    def test_existing_proposer_cli_emits_runtime_candidate_without_code_mutation(
        self,
    ) -> None:
        contract = build_research_contract(
            search_task_ids=["search-a"],
            held_out_task_ids=["held-a"],
            frozen_metrics=FROZEN_METRICS,
        )
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            contract_path = root / "contract.json"
            taxonomy_path = root / "taxonomy.json"
            output_path = root / "proposal.json"
            contract_path.write_text(json.dumps(contract), encoding="utf-8")
            taxonomy_path.write_text(
                json.dumps(
                    {
                        "dominant_failure": "CONTEXT_LOSS",
                        "classifications": [
                            {"failure_type": "CONTEXT_LOSS"},
                            {"failure_type": "TIMEOUT_INFRA"},
                        ],
                    }
                ),
                encoding="utf-8",
            )

            command = [
                sys.executable,
                str(Path(__file__).with_name("proposer.py")),
                "--taxonomy",
                str(taxonomy_path),
                "--proposal-kind",
                "runtime-policy",
                "--research-contract",
                str(contract_path),
                "--candidate-id",
                "receipt-v2",
                "--parent-candidate-id",
                "receipt-v1",
                "--generation",
                "1",
                "--output",
                str(output_path),
            ]
            proc = subprocess.run(command, capture_output=True, text=True)

            self.assertEqual(proc.returncode, 0, proc.stderr)
            proposal = json.loads(output_path.read_text(encoding="utf-8"))
            self.assertEqual(proposal["candidate_id"], "receipt-v2")
            self.assertEqual(
                proposal["runtime_policy_delta"]["patch"]["observation_projection"],
                {"mode": "verified_evidence_receipt", "max_quote_lines": 8},
            )
            self.assertIn("CONTEXT_LOSS", proposal["failure_tags"])

            refused = subprocess.run(
                command + ["--apply"], capture_output=True, text=True
            )
            self.assertEqual(refused.returncode, 2)
            self.assertIn("cannot be applied by the proposer", refused.stderr)

    def test_record_cli_persists_bound_candidate_artifact(self) -> None:
        contract = build_research_contract(
            search_task_ids=["search-a"],
            held_out_task_ids=["held-a"],
            frozen_metrics=FROZEN_METRICS,
        )
        proposal = propose_runtime_policy_delta(
            contract=contract,
            candidate_id="receipt-v1",
            parent_candidate_id="preview-control",
            generation=0,
            failure_tags=["large_tool_output"],
        )
        artifacts = {
            "proposal.json": proposal,
            "search.json": self._summary(
                contract,
                "search_set",
                quality=0.82,
                visible_bytes=700,
                input_tokens=750,
            ),
            "held.json": self._summary(
                contract,
                "held_out_set",
                quality=0.81,
                visible_bytes=720,
                input_tokens=780,
            ),
            "release.json": {
                "schema_version": "hsm.eval_release_gate_report.v1",
                "verdict": "pass",
                "candidate_id": "receipt-v1",
                "candidate_artifact_sha256": "a" * 64,
                "baseline_artifact_sha256": "b" * 64,
                "matrix_cell_count": 18,
                "findings": [],
            },
            "rollback.json": {
                "tested": True,
                "target_policy": "immediate_preview",
                "evidence_sha256": "c" * 64,
            },
        }
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            for name, artifact in artifacts.items():
                (root / name).write_text(json.dumps(artifact), encoding="utf-8")
            output_path = root / "record.json"
            proc = subprocess.run(
                [
                    sys.executable,
                    str(Path(__file__).with_name("runtime_policy_research.py")),
                    "record",
                    "--proposal",
                    str(root / "proposal.json"),
                    "--search-summary",
                    str(root / "search.json"),
                    "--held-out-summary",
                    str(root / "held.json"),
                    "--release-matrix-report",
                    str(root / "release.json"),
                    "--rollback-evidence",
                    str(root / "rollback.json"),
                    "--out",
                    str(output_path),
                ],
                capture_output=True,
                text=True,
            )

            self.assertEqual(proc.returncode, 0, proc.stderr)
            record = json.loads(output_path.read_text(encoding="utf-8"))
            self.assertEqual(record["decision"], "eligible_for_human_review")
            self.assertFalse(record["activation_authorized"])
            self.assertEqual(
                record["evidence"]["release_matrix"]["matrix_cell_count"], 18
            )

    def test_execute_pipeline_runs_every_real_driver_stage_and_binds_receipts(self) -> None:
        contract = build_research_contract(
            search_task_ids=["search-a"],
            held_out_task_ids=["held-a"],
            frozen_metrics=FROZEN_METRICS,
        )
        proposal = propose_runtime_policy_delta(
            contract=contract,
            candidate_id="receipt-v1",
            parent_candidate_id=None,
            generation=0,
            failure_tags=[],
        )
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            proposal_path = root / "input-proposal.json"
            driver_path = root / "driver.py"
            proposal_path.write_text(json.dumps(proposal), encoding="utf-8")
            driver_path.write_text(
                "import argparse,json\n"
                "p=argparse.ArgumentParser(); p.add_argument('--stage'); p.add_argument('--proposal'); p.add_argument('--contract'); p.add_argument('--task-set'); p.add_argument('--out'); a=p.parse_args()\n"
                "proposal=json.load(open(a.proposal)); contract=json.load(open(a.contract)); cid=proposal['candidate_id']\n"
                "if a.stage in ('search','held_out'):\n"
                " key='search_set' if a.stage=='search' else 'held_out_set'; result={'schema_version':'hsm.runtime_policy_eval_summary.v1','candidate_id':cid,'eval_pack_sha256':'d'*64,'task_set_sha256':contract[key]['sha256'],'candidate':{'quality_score':0.82,'success_rate':0.99,'visible_output_bytes':700,'input_tokens':750,'cost_usd':0.01,'activation_count':2,'failure_tags':[]},'baseline':{'quality_score':0.80,'success_rate':1.0,'visible_output_bytes':1000,'input_tokens':1000,'cost_usd':0.01,'activation_count':2,'failure_tags':[]}}\n"
                "elif a.stage=='release_matrix': result={'schema_version':'hsm.eval_release_gate_report.v1','verdict':'pass','candidate_id':cid,'candidate_artifact_sha256':'a'*64,'baseline_artifact_sha256':'b'*64,'matrix_cell_count':18,'findings':[]}\n"
                "else: result={'tested':True,'target_policy':'immediate_preview','evidence_sha256':'c'*64}\n"
                "open(a.out,'w').write(json.dumps(result))\n",
                encoding="utf-8",
            )

            record = execute_research_pipeline(
                proposal_path=proposal_path,
                proposal=proposal,
                driver=driver_path,
                output_dir=root / "run",
                timeout_seconds=30,
            )

            self.assertEqual(record["decision"], "eligible_for_human_review")
            self.assertEqual(
                [receipt["stage"] for receipt in record["execution_receipts"]],
                ["search", "held_out", "release_matrix", "rollback"],
            )
            self.assertTrue(
                all("output_sha256" in receipt for receipt in record["execution_receipts"])
            )
            self.assertFalse(record["activation_authorized"])

    @staticmethod
    def _summary(
        contract: dict,
        partition: str,
        *,
        quality: float,
        visible_bytes: int,
        input_tokens: int,
    ) -> dict:
        return {
            "schema_version": "hsm.runtime_policy_eval_summary.v1",
            "candidate_id": "receipt-v1",
            "eval_pack_sha256": "d" * 64,
            "task_set_sha256": contract[partition]["sha256"],
            "candidate": {
                "quality_score": quality,
                "success_rate": 0.99,
                "visible_output_bytes": visible_bytes,
                "input_tokens": input_tokens,
                "cost_usd": 0.01,
                "activation_count": 20,
                "failure_tags": [],
            },
            "baseline": {
                "quality_score": 0.80,
                "success_rate": 1.0,
                "visible_output_bytes": 1000,
                "input_tokens": 1000,
                "cost_usd": 0.01,
                "activation_count": 20,
                "failure_tags": ["large_tool_output"],
            },
        }


if __name__ == "__main__":
    unittest.main()
