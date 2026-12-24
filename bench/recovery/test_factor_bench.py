"""Behavioral checks of the crossed workflow and blind replay."""
import json
import unittest

from factor_bench import auto_search, cells
from factor_flow import Workflow
from factor_report import ARMS, contrasts, register_check


class ExampleModel:
    """A scripted external model service for checking observable outcomes."""
    def __init__(self, answers):
        self.answers = iter(answers)
        self.prompts = []

    def generate(self, prompt, *args, **kwargs):
        self.prompts.append(prompt)
        return str(len(self.prompts)), dict(result=dict(
            response=json.dumps(dict(rule=next(self.answers))), done_reason="stop",
            model="test", done=True, eval_count=12, prompt_eval_count=27))


def fixture():
    return dict(name="arithmetic", instructions=[dict(asm="ret")],
                zword=dict(pseudocode="int probe(int x0)"), truth=list(range(4096)))


def solver(*answers):
    model = ExampleModel(answers)
    return Workflow(None, {"model":"test"}, model), model


class WorkflowTests(unittest.TestCase):
    def test_same_answer_with_and_without_binding(self):
        flow, model = solver("return x0")
        a = flow.score(fixture(), "0000", 1, 0, 0)
        b = flow.score(fixture(), "0000", 1, 1, 0)
        self.assertEqual((a["exact"], b["exact"]), (0, 1))
        self.assertEqual(len(model.prompts), 1)

    def test_repair_gets_runtime_error_but_never_reference_output(self):
        flow, model = solver("return typo", "return x")
        case = fixture()
        case["truth"][13] = 100007
        row = flow.score(case, "0000", 0, 0, 1)
        self.assertEqual(row["miss"], [13, 13, 100007])
        self.assertIn("Interpreter feedback", model.prompts[1])
        self.assertNotIn("100007", "".join(model.prompts))
        self.assertNotIn("probe(int", "".join(model.prompts))

    def test_runnable_wrong_answer_does_not_trigger_oracle_retry(self):
        flow, _ = solver("return x + 2")
        self.assertEqual(flow.score(fixture(), "1111", 1, 1, 1)["matches"], 0)

    def test_fallback_drops_inference_and_preserves_runnable_rule(self):
        flow, model = solver("return 2", "return unknown")
        row = flow.score(fixture(), "0110", 1, 0, 1)
        self.assertEqual(row["matches"], 1)
        self.assertIn("probe(int", model.prompts[0])
        self.assertNotIn("probe(int", model.prompts[1])

    def test_blind_control_withholds_diagnostic(self):
        flow, model = solver("return bad", "return x")
        row = flow.score(fixture(), "0000", 1, 0, 1, True)
        self.assertEqual(row["exact"], 1)
        self.assertNotIn("Interpreter feedback", model.prompts[1])

    def test_register_replay_is_separate_from_primary_scores(self):
        case = fixture()
        raw = dict(response=json.dumps({"rule":"return (w0 + x0) // 2"}), done_reason="stop")
        index = {(case["name"], a, z, n, 0):dict(calls=["saved"], exact=0)
                 for a in ("base", "auto") for z in (0, 1) for n in (0, 1)}
        rows = list(register_check(index, {"saved":raw}, {case["name"]:case}))
        self.assertEqual([r["both"] for r in rows], [1, 1, 1, 1])
        self.assertEqual(sum(r["exact"] for r in index.values()), 0)

    def test_equal_scores_keep_incumbent(self):
        policy, log = auto_search("0000", lambda _: 1, 8)
        self.assertEqual(policy, "0000")
        self.assertEqual(len(set(r["policy"] for r in log)), 8)

    def test_known_factor_and_off_diagonal_controls(self):
        arms = dict.fromkeys([*ARMS.values(), "matched"], "0000")
        cases = {"a":{"group":"group"}, "b":{"group":"group"}}
        index = {(name, arm, z, n, r): {"exact":n} for name in cases
                 for arm, _, z, n, r, _ in cells(arms)}
        self.assertEqual(len(index), 88)
        totals = {r["factor"]:r for r in contrasts(index, cases)}
        self.assertEqual(totals["Normalization"]["pp"], 100)
        self.assertEqual(totals["Normalization"]["pairs"], 32)
        self.assertEqual(totals["GEPA"]["pp"], 0)
        self.assertEqual(totals["Feedback vs blind retry"]["pp"], 0)
