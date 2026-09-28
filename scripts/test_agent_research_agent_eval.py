"""Regression check for a source-grounded answer rejected by the eval rubric."""

import json
import runpy
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


class AgentResearchEvalScoringTest(unittest.TestCase):
    def test_local_javascript_omission_counts_as_exclusion(self):
        fixture = json.loads((ROOT / "docs/company-os/examples/agent-research-agent-eval.v2.json").read_text())
        case = next(row for row in fixture["cases"] if row["id"] == "declaration_units")
        run = json.loads((ROOT / "docs/company-os/evidence/runs/agent_research_agent_eval_protocol_v2_20260927/declaration_units-research.json").read_text())
        score = runpy.run_path(str(ROOT / "scripts/agent-research-agent-eval.py"))["score"]
        result = score(case, run["answer"], {case["source"]})
        self.assertTrue(result["passed"], result)


if __name__ == "__main__":
    unittest.main()
