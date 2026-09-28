import importlib.util
import json
import unittest
from pathlib import Path


spec = importlib.util.spec_from_file_location("provider_cache_probe", Path(__file__).with_name("provider_cache_probe.py"))
probe = importlib.util.module_from_spec(spec)
spec.loader.exec_module(probe)


class CacheProbeTests(unittest.TestCase):
    def test_repeated_prefix_and_policy_change(self):
        first = probe.request_body("fixture-model", "policy 1", "q1")
        repeated = probe.request_body("fixture-model", "policy 1", "q2")
        changed = probe.request_body("fixture-model", "policy 2", "q2")
        self.assertEqual(probe.prefix_digest(first, "fixture-route"), probe.prefix_digest(repeated, "fixture-route"))
        self.assertNotEqual(probe.prefix_digest(first, "fixture-route"), probe.prefix_digest(changed, "fixture-route"))

    def test_missing_usage_stays_unknown(self):
        self.assertEqual(probe.parse_usage({})["cache_hit_tokens"], None)
        self.assertEqual(probe.parse_usage({"prompt_tokens_details": {"cached_tokens": 120}})["cache_hit_tokens"], 120)

    def test_cost_delta_requires_matching_model_prefix_and_token_counts(self):
        cold = {"reported_model": "model-a", "input_tokens": 2506, "output_tokens": 3, "reported_cost_usd": 0.0010072}
        warm = {**cold, "reported_cost_usd": 0.0002776}
        expected = {
            "same_underlying_model_for_repeated_prefix": True,
            "comparable_usage_for_cost_delta": True,
            "observed_reported_cost_delta_usd": 0.0007296,
            "observed_reported_cost_reduction_ratio": 0.724384,
        }
        self.assertEqual(probe.cost_comparison([cold, warm], ["same", "same"]), expected)
        for altered, prefixes in [
            ({**warm, "reported_model": "model-b"}, ["same", "same"]),
            (warm, ["same", "changed"]),
            ({**warm, "output_tokens": 4}, ["same", "same"]),
            ({**warm, "input_tokens": None}, ["same", "same"]),
        ]:
            result = probe.cost_comparison([cold, altered], prefixes)
            self.assertFalse(result["comparable_usage_for_cost_delta"])
            self.assertIsNone(result["observed_reported_cost_delta_usd"])


if __name__ == "__main__":
    unittest.main()
