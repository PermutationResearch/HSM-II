import tempfile
import unittest
from pathlib import Path

from pack_loader import load_pack, pack_to_eval_tasks


class PackLoaderSafetyTest(unittest.TestCase):
    def test_normalization_preserves_slice_tags_and_safety(self):
        pack_yaml = """
company:
  id: 0b1aeb33-4f4e-4c70-8d83-a66d087e24c5
  name: Test Company
personas:
  - qa-release-lead
tasks:
  - label: bounded_trace
    persona: qa-release-lead
    prompt: Inspect the failed run without looping.
    scorer: tool_sequence
    slice_tags: [trace, reliability]
    kpis:
      tool_sequence_exact: [company_os_trace_query, company_os_why]
    safety:
      max_tool_calls: 4
      max_chat_steps: 6
scoring:
  process_weight: 0.35
  kpi_weight: 0.65
"""
        with tempfile.TemporaryDirectory() as temp_dir:
            pack_path = Path(temp_dir) / "pack.yaml"
            pack_path.write_text(pack_yaml)
            pack = load_pack(pack_path)

        task = pack_to_eval_tasks(pack)[0]
        self.assertEqual(task["slice_tags"], ["trace", "reliability"])
        self.assertEqual(task["safety"], {"max_tool_calls": 4, "max_chat_steps": 6})


if __name__ == "__main__":
    unittest.main()
