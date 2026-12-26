"""CLI parity and end-to-end verification for the offline artifact commands."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from jsonschema import Draft202012Validator, FormatChecker

MH = Path(__file__).resolve().parent
ROOT = MH.parents[1]
sys.path.insert(0, str(MH))
from harness_artifacts import cli  # noqa: E402
from test_company_os_harness_candidate_policy import filled_prompt_delta  # noqa: E402

REGISTRY = {c["path"]: c for c in json.loads(
    (ROOT / "config/company-os-command-registry.v1.json").read_text()
)["commands"]}
RECEIPT = Draft202012Validator(
    json.loads((ROOT / "schemas/harness_artifact_receipt.v1.json").read_text()),
    format_checker=FormatChecker(),
)


class ArtifactCommands(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.receipts = self.root / "proof"
        self.env = dict(os.environ, HSM_HARNESS_RECEIPT_DIR=str(self.receipts))

    def invoke(self, name, *args, status=0):
        path = MH / f"company_os_{name}.py"
        before = set(self.receipts.glob("*.json"))
        proc = subprocess.run([sys.executable, path, *args], cwd=self.root, env=self.env,
                              text=True, capture_output=True, timeout=20)
        self.assertEqual(proc.returncode, status, proc.stderr)
        [receipt] = set(self.receipts.glob("*.json")) - before
        evidence = json.loads(receipt.read_text())
        RECEIPT.validate(evidence)
        self.assertEqual(evidence["exit_status"], status)
        self.assertEqual(evidence["execution_id"], receipt.stem)
        self.assertEqual(evidence["command"], path.name)
        self.assertNotIn(str(self.root), receipt.read_text())
        entry = REGISTRY[path.relative_to(ROOT).as_posix()]
        self.assertEqual(entry["receipt_schema"], evidence["schema"])
        self.assertEqual(entry["migration"]["typed_target"], f"scripts/meta-harness/harness_artifacts/{name}.py")
        self.assertEqual(entry["timeout"], {"mode": "fixed", "seconds": cli.TIMEOUT_SECONDS})
        self.assertEqual(entry["retry_policy"], {"strategy": "none", "max_attempts": 1})
        self.assertNotIn("execution", entry)
        return proc.stdout

    def test_export_score_and_summarize(self):
        source = self.root / "turns.jsonl"
        source.write_text('{"turn_id":"t","response":"private text","score":1,"finalized":true}\n')
        shard = Path(self.invoke("training_export", source, "--out-dir", self.root).strip())
        original = shard.read_bytes()
        scored = Path(self.invoke("prm_score", shard).strip())
        self.assertEqual(shard.read_bytes(), original)
        self.assertEqual(json.loads(scored.read_text())["windows"][0]["heuristic_prm"], 1.0)
        summary = json.loads(self.invoke("training_dry_run", scored))
        self.assertEqual(summary["window_rows"], 1)
        self.assertEqual(summary["heuristic_prm_histogram"], {"1.0": 1})
        for proof in self.receipts.glob("*.json"):
            self.assertNotIn("private text", proof.read_text())
        self.invoke("training_export", self.root / "missing", status=1)
        self.invoke("prm_score", source, status=1)
        self.invoke("training_dry_run", status=2)

    def test_review_only_candidate(self):
        base = self.root / "policy.json"
        base.write_text(json.dumps({"prompt_program": {"schema": "hsm.company_os.prompt_program.v1",
                         "layers": [{"kind": "company", "version": "v1", "content": "Company policy"}]}}))
        delta = self.root / "delta.json"
        delta.write_text(json.dumps(filled_prompt_delta()))
        candidate = self.root / "candidate.json"
        args = ("--base-policy", base, "--filled-delta", delta, "--output", candidate)
        result = json.loads(self.invoke("harness_candidate_policy", *args))
        self.assertEqual(result["activation"], "none_review_only")
        self.assertNotEqual(result["candidate_policy_digest"], result["baseline_policy_digest"])
        original = candidate.read_bytes()
        self.invoke("harness_candidate_policy", *args, status=2)
        self.assertEqual(candidate.read_bytes(), original)

    def test_voice_scenario_materialization(self):
        pack = self.root / "pack.yaml"
        pack.write_text(json.dumps({"schema_version": "hsm.company_eval_pack.v1", "company": {"id": "demo"},
            "tasks": [{"label": "hello", "persona": "operator", "prompt": "Hi",
                       "kpis": {"judge_rubric": "respond", "judge_expected": "Hello", "done": True}}]}))
        out = self.root / "scenarios"
        result = self.invoke("eval_pack_to_voice_scenarios", pack, "--output-dir", out)
        self.assertEqual(json.loads(result)["scenario_count"], 1)
        self.assertEqual(json.loads((out / "hello.json").read_text())["transcript"], "Hi")
        self.invoke("eval_pack_to_voice_scenarios", pack, "--output-dir", out, status=2)

    def test_stalled_command_is_not_retried(self):
        source = """import sys, time
sys.path.insert(0, sys.argv[1])
from harness_artifacts import cli
cli.TIMEOUT_SECONDS = 1
sys.exit(cli.run("company_os_probe.py", lambda: time.sleep(30)))
"""
        proc = subprocess.run([sys.executable, "-c", source, str(MH)], env=self.env,
                              cwd=self.root, timeout=5, capture_output=True)
        self.assertEqual(proc.returncode, 124, proc.stderr)
        [proof] = self.receipts.glob("*.json")
        record = json.loads(proof.read_text())
        RECEIPT.validate(record)
        self.assertEqual(record["outcome"], "timeout")
