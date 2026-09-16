import importlib.util
import json
import os
import stat
import subprocess
import sys
import tempfile
import unittest
from datetime import datetime, timezone
from pathlib import Path


ROOT = Path(__file__).resolve().parent.parent
MODULE_PATH = ROOT / "scripts/company_os_vector_optimizer.py"
SPEC = importlib.util.spec_from_file_location("company_os_vector_optimizer", MODULE_PATH)
MODULE = importlib.util.module_from_spec(SPEC)
assert SPEC and SPEC.loader
SPEC.loader.exec_module(MODULE)

DATASET_SHA256 = "sha256:" + "d" * 64
QUERY_SET_SHA256 = "sha256:" + "e" * 64


def config():
    return {
        "schema": MODULE.CONFIG_SCHEMA,
        "optimizer_id": "fixture-v1",
        "as_of": "2026-09-15",
        "authority": {
            "canonical_store": "postgres",
            "parquet_role": "tenant_scoped_offline_projection",
            "search_sink_role": "derived_candidate_index",
            "apply_mode": "proposal_only",
        },
        "requirements": {
            "min_embedding_coverage": 0.95,
            "min_query_count": 100,
            "min_ann_recall_at_10": 0.95,
            "min_retrieval_recall_at_10": 0.74,
            "min_retrieval_hit_at_10": 0.84,
            "max_p95_latency_ms": 50,
            "max_index_bytes": None,
            "max_build_seconds": None,
        },
        "selection": {
            "rank_by": [
                "index_bytes_asc",
                "p95_latency_ms_asc",
                "build_seconds_asc",
                "recall_at_10_desc",
                "candidate_id_asc",
            ]
        },
        "evidence": {
            "state": "fixture",
            "sources": ["fixture"],
            "caveats": ["fixture"],
        },
    }


def candidate(candidate_id, *, ann_recall, retrieval_recall, retrieval_hit, latency, size, build=10):
    return {
        "candidate_id": candidate_id,
        "engine": "pgvector",
        "parameters": {"algorithm": candidate_id},
        "dataset_sha256": DATASET_SHA256,
        "query_set_sha256": QUERY_SET_SHA256,
        "query_count": 100,
        "ann_recall_at_10": ann_recall,
        "retrieval_recall_at_10": retrieval_recall,
        "retrieval_hit_at_10": retrieval_hit,
        "p95_latency_ms": latency,
        "index_bytes": size,
        "build_seconds": build,
    }


def measurements(coverage=1.0):
    total = 100
    embedded = int(total * coverage)
    return {
        "schema": MODULE.MEASUREMENTS_SCHEMA,
        "inventory": {"total_row_count": total, "embedded_row_count": embedded},
        "dataset": {"format": "parquet", "sha256": DATASET_SHA256, "row_count": embedded},
        "candidates": [
            candidate("large-fast", ann_recall=0.99, retrieval_recall=0.80, retrieval_hit=0.90, latency=10, size=1000),
            candidate("small-pass", ann_recall=0.96, retrieval_recall=0.75, retrieval_hit=0.85, latency=20, size=400),
            candidate("small-slow", ann_recall=0.97, retrieval_recall=0.78, retrieval_hit=0.88, latency=60, size=300),
        ],
    }


class VectorOptimizerTests(unittest.TestCase):
    def test_selects_lowest_cost_candidate_that_meets_every_gate(self):
        report = MODULE.evaluate_vector_optimizer(config(), measurements())

        self.assertEqual(report["status"], "recommendation_ready")
        self.assertEqual(report["recommendation"]["candidate_id"], "small-pass")
        self.assertFalse(report["authority"]["automatic_index_changes"])
        slow = next(item for item in report["candidate_assessments"] if item["candidate_id"] == "small-slow")
        self.assertEqual(slow["reasons"], ["p95_latency_above_ceiling"])

    def test_refuses_to_optimize_an_incompletely_embedded_corpus(self):
        report = MODULE.evaluate_vector_optimizer(config(), measurements(coverage=0.30))

        self.assertEqual(report["status"], "measurement_blocked")
        self.assertIn("embedding_coverage_below_floor", report["blockers"])
        self.assertIsNone(report["recommendation"])

    def test_checked_in_policy_refuses_to_invent_ann_or_latency_targets(self):
        checked_in = json.loads(
            (ROOT / "config/company-os-vector-optimizer.v1.json").read_text(encoding="utf-8")
        )
        report = MODULE.evaluate_vector_optimizer(checked_in, measurements())

        self.assertEqual(report["status"], "measurement_blocked")
        self.assertEqual(
            report["blockers"],
            ["ann_recall_requirement_unset", "latency_requirement_unset"],
        )
        self.assertIsNone(report["recommendation"])

    def test_refuses_candidate_evidence_from_another_snapshot(self):
        evidence = measurements()
        evidence["candidates"][0]["dataset_sha256"] = "sha256:" + "f" * 64

        with self.assertRaisesRegex(MODULE.VectorOptimizerError, "not bound to the supplied Parquet snapshot"):
            MODULE.evaluate_vector_optimizer(config(), evidence)

    @unittest.skipUnless(importlib.util.find_spec("pyarrow"), "pyarrow is optional")
    def test_parquet_projection_contains_no_raw_text_and_is_mode_0600(self):
        import pyarrow.parquet as pq

        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "vectors.parquet"
            rows = [
                ("00000000-0000-0000-0000-000000000001", [0.1, 0.2, 0.3], datetime(2026, 9, 15, tzinfo=timezone.utc)),
                ("00000000-0000-0000-0000-000000000002", [0.4, 0.5, 0.6], datetime(2026, 9, 15, tzinfo=timezone.utc)),
            ]
            manifest = MODULE.write_parquet_snapshot(
                rows,
                output_path=output,
                company_id="00000000-0000-0000-0000-000000000010",
                total_row_count=2,
                embedded_row_count=2,
                snapshot_at="2026-09-15T12:00:00+00:00",
                batch_size=1,
            )

            table = pq.read_table(output)
            self.assertEqual(table.column_names, ["memory_id", "embedding", "updated_at"])
            self.assertEqual(table.num_rows, 2)
            self.assertFalse(manifest["authority"]["contains_raw_text"])
            self.assertTrue(manifest["authority"]["candidate_ids_require_postgres_reauthorization"])
            self.assertEqual(stat.S_IMODE(os.stat(output).st_mode), 0o600)
            manifest_path = output.with_suffix(".parquet.manifest.json")
            self.assertEqual(stat.S_IMODE(os.stat(manifest_path).st_mode), 0o600)

    def test_cli_emits_a_deterministic_proposal_only_report(self):
        with tempfile.TemporaryDirectory() as directory:
            directory_path = Path(directory)
            config_path = directory_path / "config.json"
            measurements_path = directory_path / "measurements.json"
            output_path = directory_path / "report.json"
            config_path.write_text(json.dumps(config()), encoding="utf-8")
            measurements_path.write_text(json.dumps(measurements()), encoding="utf-8")

            stdout = subprocess.check_output(
                [
                    sys.executable,
                    str(MODULE_PATH),
                    "evaluate",
                    "--config",
                    str(config_path),
                    "--measurements",
                    str(measurements_path),
                    "--out",
                    str(output_path),
                ],
                text=True,
            )
            report = json.loads(stdout)
            self.assertEqual(report, json.loads(output_path.read_text(encoding="utf-8")))
            self.assertEqual(report["recommendation"]["candidate_id"], "small-pass")
            self.assertEqual(stat.S_IMODE(os.stat(output_path).st_mode), 0o600)


if __name__ == "__main__":
    unittest.main()
