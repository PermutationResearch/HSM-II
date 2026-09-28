#!/usr/bin/env python3
"""Tests for promotion ledger write and M5 export/score/dry-run."""

from __future__ import annotations

import json
import hashlib
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from harness_review_gate import validate as validate_review  # noqa: E402
from company_os_harness_candidate_policy import runtime_policy_digest  # noqa: E402
from company_os_harness_candidate_policy import build_runtime_policy_candidate  # noqa: E402
from test_company_os_harness_candidate_policy import filled_prompt_delta  # noqa: E402

REPO = Path(__file__).resolve().parents[2]
MH = REPO / "scripts" / "meta-harness"
PROMOTE = MH / "company_os_promote_delta.py"
REVIEW = MH / "company_os_harness_review.py"
EXPORT = MH / "company_os_training_export.py"
PRM = MH / "company_os_prm_score.py"
DRY = MH / "company_os_training_dry_run.py"


class PromoteDeltaLedgerTests(unittest.TestCase):
    def test_approved_by_alone_cannot_promote(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            cand = Path(td) / "cand"
            cand.mkdir()
            filled = {
                "candidate_dir": str(cand),
                "schema": "hsm.company_os_harness_delta_filled.v1",
                "source_trace_id": "fixture-trace-001",
            }
            fp = cand / "delta.filled.json"
            fp.write_text(json.dumps(filled), encoding="utf-8")
            pol = cand / "policy.json"
            pol.write_text("{}", encoding="utf-8")
            baseline_pol = cand / "baseline-policy.json"
            baseline_pol.write_text("{}", encoding="utf-8")
            (cand / "before.json").write_text(json.dumps({"n": 10, "finalize_rate": 0.5}), encoding="utf-8")
            (cand / "after.json").write_text(json.dumps({"n": 10, "finalize_rate": 0.8}), encoding="utf-8")

            proc = subprocess.run(
                [
                    sys.executable,
                    str(PROMOTE),
                    "--filled-delta",
                    str(fp),
                    "--policy-path",
                    str(pol),
                    "--baseline-policy",
                    str(baseline_pol),
                    "--before-metrics",
                    str(cand / "before.json"),
                    "--after-metrics",
                    str(cand / "after.json"),
                    "--approved-by",
                    "test-operator",
                    "--candidate-id",
                    "smoke-cand",
                ],
                cwd=str(REPO),
                capture_output=True,
                text=True,
            )
            self.assertEqual(proc.returncode, 2, proc.stderr)
            self.assertIn("--approved-by is not authenticated approval", proc.stderr)
            self.assertFalse((cand / "promotions").exists())

    def test_empty_metrics_are_refused_even_for_dry_run(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            for name, value in (("filled.json", {"candidate_dir": str(root)}), ("policy.json", {}), ("baseline-policy.json", {}), ("before.json", {}), ("after.json", {})):
                (root / name).write_text(json.dumps(value), encoding="utf-8")
            proc = subprocess.run([
                sys.executable, str(PROMOTE), "--filled-delta", str(root / "filled.json"),
                "--policy-path", str(root / "policy.json"), "--baseline-policy", str(root / "baseline-policy.json"), "--before-metrics", str(root / "before.json"),
                "--after-metrics", str(root / "after.json"), "--dry-run",
            ], cwd=str(REPO), capture_output=True, text=True)
            self.assertEqual(proc.returncode, 2)
            self.assertIn("finite finalize_rate", proc.stderr)

    def test_unrelated_policy_change_is_refused(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            filled = filled_prompt_delta()
            filled["candidate_dir"] = str(root)
            baseline: dict = {}
            candidate = build_runtime_policy_candidate(baseline, filled)
            candidate["run_capabilities"] = {"shell": {"enabled": True}}
            for name, value in (
                ("filled.json", filled), ("baseline-policy.json", baseline), ("policy.json", candidate),
                ("before.json", {"n": 10, "finalize_rate": 0.5}), ("after.json", {"n": 10, "finalize_rate": 0.8}),
            ):
                (root / name).write_text(json.dumps(value), encoding="utf-8")
            proc = subprocess.run([
                sys.executable, str(PROMOTE), "--filled-delta", str(root / "filled.json"),
                "--policy-path", str(root / "policy.json"), "--baseline-policy", str(root / "baseline-policy.json"),
                "--before-metrics", str(root / "before.json"), "--after-metrics", str(root / "after.json"), "--dry-run",
            ], cwd=str(REPO), capture_output=True, text=True)
            self.assertEqual(proc.returncode, 2)
            self.assertIn("changes beyond the selected filled delta", proc.stderr)


class HarnessReviewEvidenceTests(unittest.TestCase):
    def test_runner_and_finalizer_bind_exact_policy_and_reviewer_outputs(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            repo = Path(td)
            def git(*args: str) -> str:
                return subprocess.run(["git", *args], cwd=repo, check=True, capture_output=True, text=True).stdout.strip()
            git("init")
            git("config", "user.name", "Harness Test")
            git("config", "user.email", "harness-test@example.invalid")
            (repo / "policy.txt").write_text("base\n", encoding="utf-8")
            git("add", "policy.txt")
            git("commit", "-m", "base")
            base = git("rev-parse", "HEAD")
            (repo / "policy.txt").write_text("candidate\n", encoding="utf-8")
            git("commit", "-am", "candidate")
            policy = {"prompt_program": {"schema": "hsm.company_os.prompt_program.v1", "layers": [{"kind": "company", "version": "v1", "content": "base"}]}}
            policy_path = repo / "runtime-policy.json"
            policy_path.write_text(json.dumps(policy), encoding="utf-8")
            reviewers = []
            for index in range(2):
                stub = repo / f"reviewer-{index}.py"
                stub.write_text('import json, sys\njson.load(sys.stdin)\nprint(json.dumps({"findings": []}))\n', encoding="utf-8")
                reviewers.append({"reviewer_id": f"reviewer-{index}", "command": [sys.executable, str(stub)]})
            config_path = repo / "reviewers.json"
            config_path.write_text(json.dumps({"reviewers": reviewers}), encoding="utf-8")
            draft_path = repo / "draft.json"
            run = subprocess.run([
                sys.executable, str(REVIEW), "run", "--repo", str(repo), "--base", base,
                "--candidate-id", "candidate-1", "--pull-request", "https://github.com/example/project/pull/1",
                "--reviewers", str(config_path), "--candidate-policy", str(policy_path), "--output", str(draft_path),
            ], cwd=str(REPO), capture_output=True, text=True)
            self.assertEqual(run.returncode, 0, run.stderr)
            resolutions_path = repo / "resolutions.json"
            resolutions_path.write_text(json.dumps({"schema_version": "hsm.company_os.harness_review_resolutions.v1", "resolutions": []}), encoding="utf-8")
            report_path = repo / "report.json"
            finish = subprocess.run([
                sys.executable, str(REVIEW), "finalize", "--repo", str(repo), "--draft", str(draft_path),
                "--resolutions", str(resolutions_path), "--output", str(report_path),
            ], cwd=str(REPO), capture_output=True, text=True)
            self.assertEqual(finish.returncode, 0, finish.stderr)
            report = json.loads(report_path.read_text())
            self.assertEqual(report["candidate_runtime_policy_digest"], runtime_policy_digest(policy))
            self.assertEqual(report["review_draft"]["review_input"]["candidate_runtime_policy"], policy)

    def test_review_must_match_git_diff_and_executed_draft(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            repo = Path(td)
            def git(*args: str) -> str:
                return subprocess.run(["git", *args], cwd=repo, check=True, capture_output=True, text=True).stdout.strip()
            git("init")
            git("config", "user.name", "Harness Test")
            git("config", "user.email", "harness-test@example.invalid")
            (repo / "policy.txt").write_text("base\n", encoding="utf-8")
            git("add", "policy.txt")
            git("commit", "-m", "base")
            base = git("rev-parse", "HEAD")
            (repo / "policy.txt").write_text("candidate\n", encoding="utf-8")
            git("commit", "-am", "candidate")
            head = git("rev-parse", "HEAD")
            raw_diff = subprocess.run(["git", "diff", "--binary", "--no-ext-diff", f"{base}...{head}"], cwd=repo, check=True, capture_output=True).stdout
            digest = hashlib.sha256(raw_diff).hexdigest()
            policy = {"prompt_program": {"schema": "hsm.company_os.prompt_program.v1", "layers": [{"kind": "company", "version": "v1", "content": "base"}]}}
            policy_digest = runtime_policy_digest(policy)
            review_input = {
                "protocol": "hsm.company_os.harness_review_input.v1", "candidate_id": "candidate-1",
                "pull_request": "https://github.com/example/project/pull/1", "base_commit": base,
                "reviewed_head_commit": head, "diff_sha256": digest, "prior_reviews": [],
                "candidate_runtime_policy_digest": policy_digest, "candidate_runtime_policy": policy,
                "instructions": "review", "diff_utf8": raw_diff.decode("utf-8"),
            }
            input_digest = hashlib.sha256(json.dumps(review_input, ensure_ascii=False, sort_keys=True).encode()).hexdigest()
            reviewer_output = '{"findings": []}'
            draft = {
                "schema_version": "hsm.company_os.harness_review_draft.v1", "candidate_id": "candidate-1",
                "pull_request": "https://github.com/example/project/pull/1", "base_commit": base,
                "reviewed_head_commit": head, "diff_sha256": digest, "candidate_runtime_policy_digest": policy_digest, "review_input": review_input, "prior_reviews": [],
                "reviewers": [
                    {"reviewer_id": reviewer_id, "findings": [], "execution": {"command": [command], "exit_code": 0, "input_sha256": input_digest, "output_sha256": hashlib.sha256(reviewer_output.encode()).hexdigest(), "output": reviewer_output}}
                    for reviewer_id, command in (("reviewer-a", "review-command-a"), ("reviewer-b", "review-command-b"))
                ],
            }
            report = {
                "schema_version": "hsm.company_os_harness_review.v1", "candidate_id": "candidate-1",
                "pull_request": draft["pull_request"], "base_commit": base, "reviewed_head_commit": head,
                "resolution_head_commit": head, "diff_sha256": digest, "verdict": "pass",
                "candidate_runtime_policy_digest": policy_digest,
                "prior_reviews": [], "reviewers": [{"reviewer_id": row["reviewer_id"], "findings": []} for row in draft["reviewers"]],
                "review_draft": draft,
                "review_draft_sha256": hashlib.sha256((json.dumps(draft, ensure_ascii=False, indent=2, sort_keys=True) + "\n").encode()).hexdigest(),
            }
            schema = json.loads((REPO / "schemas/company_os_harness_review.v1.json").read_text())
            self.assertEqual(validate_review(report, schema, "candidate-1", repo_root=repo), [])
            report["diff_sha256"] = "f" * 64
            self.assertIn("diff_sha256 does not match the reviewed Git diff", validate_review(report, schema, "candidate-1", repo_root=repo))
            report["diff_sha256"] = digest
            report["reviewers"][1]["reviewer_id"] = "invented-reviewer"
            self.assertIn("final reviewer identities differ from executed reviewer draft", validate_review(report, schema, "candidate-1", repo_root=repo))
            report["reviewers"][1]["reviewer_id"] = "reviewer-b"
            report["candidate_runtime_policy_digest"] = "sha256:" + "f" * 64
            self.assertIn("reviewed candidate policy digest does not match", validate_review(report, schema, "candidate-1", repo_root=repo))


class M5TrainingLaneTests(unittest.TestCase):
    def test_export_prm_dry_run(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            jl = root / "turns.jsonl"
            jl.write_text(
                "\n".join(
                    [
                        json.dumps({"turn_id": "a", "score": 0.2, "finalized": False, "response": "x"}),
                        json.dumps({"turn_id": "b", "score": 0.9, "finalized": True, "response": "y"}),
                    ]
                )
                + "\n",
                encoding="utf-8",
            )
            outd = root / "shards"
            r1 = subprocess.run(
                [sys.executable, str(EXPORT), str(jl), "--out-dir", str(outd), "--window-size", "2"],
                cwd=str(REPO),
                capture_output=True,
                text=True,
            )
            self.assertEqual(r1.returncode, 0, r1.stderr)
            shard = Path(r1.stdout.strip().splitlines()[-1])
            r2 = subprocess.run(
                [sys.executable, str(PRM), str(shard), "--in-place"],
                cwd=str(REPO),
                capture_output=True,
                text=True,
            )
            self.assertEqual(r2.returncode, 0, r2.stderr)
            r3 = subprocess.run(
                [sys.executable, str(DRY), str(shard)],
                cwd=str(REPO),
                capture_output=True,
                text=True,
            )
            self.assertEqual(r3.returncode, 0, r3.stderr)
            rep = json.loads(r3.stdout)
            self.assertGreaterEqual(rep.get("window_rows", 0), 1)


if __name__ == "__main__":
    unittest.main()
