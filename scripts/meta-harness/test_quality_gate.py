#!/usr/bin/env python3
"""The end-of-run quality gate must fail on a non-finite aggregate, not wave it through."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import meta_harness  # noqa: E402


class QualityGateTests(unittest.TestCase):
    def test_nan_mean_score_fails_the_gate(self) -> None:
        failures = meta_harness.quality_gate_failures({"mean_score": float("nan"), "finalize_rate": 1.0}, 0.6, -1.0)
        self.assertEqual(len(failures), 1, failures)
        self.assertIn("mean_score", failures[0])

    def test_nan_finalize_rate_fails_the_gate(self) -> None:
        failures = meta_harness.quality_gate_failures({"mean_score": 0.9, "finalize_rate": float("nan")}, -1.0, 1.0)
        self.assertEqual(len(failures), 1, failures)
        self.assertIn("finalize_rate", failures[0])

    def test_finite_values_gate_as_before(self) -> None:
        agg = {"mean_score": 0.5, "finalize_rate": 1.0}
        self.assertEqual(len(meta_harness.quality_gate_failures(agg, 0.6, 1.0)), 1)
        self.assertEqual(meta_harness.quality_gate_failures(agg, 0.5, 1.0), [])
        self.assertEqual(meta_harness.quality_gate_failures({"mean_score": float("nan"), "finalize_rate": 1.0}, -1.0, -1.0), [], "a disabled gate stays disabled")


if __name__ == "__main__":
    unittest.main()
