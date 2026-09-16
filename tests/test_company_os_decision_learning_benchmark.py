import importlib.util
import json
import pathlib
import tempfile
import unittest


ROOT = pathlib.Path(__file__).resolve().parents[1]
MODULE_PATH = ROOT / "scripts" / "company_os_decision_learning_benchmark.py"
SPEC = importlib.util.spec_from_file_location("decision_learning_benchmark", MODULE_PATH)
benchmark = importlib.util.module_from_spec(SPEC)
assert SPEC.loader is not None
SPEC.loader.exec_module(benchmark)


class DecisionLearningBenchmarkTests(unittest.TestCase):
    def test_paired_arms_receive_identical_scenarios_each_round(self):
        report = benchmark.run_benchmark(benchmark.no_signal_fixture(rounds=2))
        baseline = [
            (row["round"], row["scenario_id"], row["optimal_utility"])
            for row in report["traces"]
            if row["arm"] == "without_company_os_learning"
        ]
        learning = [
            (row["round"], row["scenario_id"], row["optimal_utility"])
            for row in report["traces"]
            if row["arm"] == "with_qualified_company_os_learning"
        ]
        self.assertEqual(baseline, learning)

    def test_learning_arm_admits_only_complete_past_evidence(self):
        report = benchmark.run_benchmark(benchmark.known_signal_fixture(rounds=4))
        learning_rows = [
            row
            for row in report["traces"]
            if row["arm"] == "with_qualified_company_os_learning"
        ]

        round_one = [row for row in learning_rows if row["round"] == 1]
        self.assertTrue(round_one)
        self.assertTrue(all(row["eligible_learning_ids"] == [] for row in round_one))

        high_growth_round_two = next(
            row
            for row in learning_rows
            if row["round"] == 2 and row["segment"] == "high_growth"
        )
        self.assertEqual(high_growth_round_two["eligible_learning_ids"], ["learn-high-growth"])
        self.assertEqual(high_growth_round_two["recommendation"], "priority")

        supply_round_three = next(
            row
            for row in learning_rows
            if row["round"] == 3 and row["segment"] == "supply_shock"
        )
        self.assertNotIn("learn-supply-shock", supply_round_three["eligible_learning_ids"])

        all_eligible = {
            learning_id
            for row in learning_rows
            for learning_id in row["eligible_learning_ids"]
        }
        self.assertNotIn("poison-stable-without-promotion", all_eligible)

    def test_round_metrics_are_derived_from_decision_traces(self):
        traces = [
            {
                "realized_utility": 100.0,
                "minimum_utility": 0.0,
                "optimal_utility": 100.0,
                "regret": 0.0,
                "recommendation_regret": 0.0,
                "human_override": False,
                "cost_units": 0.2,
                "valid_evidence_citations": 1,
                "total_evidence_citations": 1,
            },
            {
                "realized_utility": 50.0,
                "minimum_utility": 0.0,
                "optimal_utility": 100.0,
                "regret": 50.0,
                "recommendation_regret": 60.0,
                "human_override": True,
                "cost_units": 1.7,
                "valid_evidence_citations": 0,
                "total_evidence_citations": 1,
            },
        ]
        metrics = benchmark.score_round(traces, 7, benchmark.LEARNING_ARM)
        self.assertEqual(metrics["round"], 7)
        self.assertEqual(metrics["decisions"], 2)
        self.assertAlmostEqual(metrics["outcome_quality"], 0.75)
        self.assertAlmostEqual(metrics["regret"], 25.0)
        self.assertAlmostEqual(metrics["recommendation_regret"], 30.0)
        self.assertAlmostEqual(metrics["override_rate"], 0.5)
        self.assertAlmostEqual(metrics["total_cost_units"], 1.9)
        self.assertAlmostEqual(metrics["evidence_accuracy"], 0.5)

    def test_known_signal_improves_across_rounds_and_reports_difference_in_differences(self):
        report = benchmark.run_benchmark(benchmark.known_signal_fixture(rounds=5))
        baseline = report["without_learning"]
        learning = report["with_qualified_learning"]

        self.assertEqual([row["outcome_quality"] for row in baseline], [baseline[0]["outcome_quality"]] * 5)
        self.assertGreater(learning[-1]["outcome_quality"], learning[0]["outcome_quality"])
        self.assertLess(learning[-1]["regret"], learning[0]["regret"])
        self.assertLess(learning[-1]["override_rate"], learning[0]["override_rate"])
        self.assertLess(learning[-1]["total_cost_units"], learning[0]["total_cost_units"])
        self.assertGreater(learning[-1]["evidence_accuracy"], learning[0]["evidence_accuracy"])
        self.assertGreater(report["difference_in_differences"]["outcome_quality"], 0.0)
        self.assertLess(report["difference_in_differences"]["regret"], 0.0)
        self.assertTrue(report["learning_advantage_observed"])
        self.assertEqual(report["claim_assessment"]["earned_claim_level"], "none")
        self.assertIn(
            "decision-effective", report["claim_assessment"]["prohibited_claims"]
        )

    def test_no_signal_control_remains_flat_and_does_not_claim_an_advantage(self):
        report = benchmark.run_benchmark(benchmark.no_signal_fixture(rounds=5))
        for baseline, learning in zip(
            report["without_learning"], report["with_qualified_learning"]
        ):
            for metric in (
                "outcome_quality",
                "regret",
                "recommendation_regret",
                "override_rate",
                "total_cost_units",
                "evidence_accuracy",
            ):
                self.assertEqual(baseline[metric], learning[metric])
        self.assertFalse(report["learning_advantage_observed"])
        self.assertEqual(report["claim_assessment"]["earned_claim_level"], "none")

    def test_cli_writes_report_trace_and_round_curve_artifacts(self):
        with tempfile.TemporaryDirectory() as directory:
            output_dir = pathlib.Path(directory)
            report_path = output_dir / "report.json"
            trace_path = output_dir / "decisions.jsonl"
            curve_path = output_dir / "rounds.csv"
            exit_code = benchmark.main(
                [
                    "--fixture",
                    "known-signal",
                    "--rounds",
                    "4",
                    "--output",
                    str(report_path),
                    "--trace-output",
                    str(trace_path),
                    "--csv-output",
                    str(curve_path),
                    "--quiet",
                ]
            )
            self.assertEqual(exit_code, 0)
            report = json.loads(report_path.read_text())
            self.assertTrue(report["learning_advantage_observed"])
            self.assertEqual(len(trace_path.read_text().splitlines()), 32)
            csv_lines = curve_path.read_text().splitlines()
            self.assertIn("outcome_quality", csv_lines[0])
            self.assertEqual(len(csv_lines), 9)


if __name__ == "__main__":
    unittest.main()
