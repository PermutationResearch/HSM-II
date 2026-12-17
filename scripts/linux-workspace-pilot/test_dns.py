import unittest

from dns_fixture import Fixture, query, PUBLIC, PRIVATE, PRIVATE_V6, SUFFIX
from dns_proof import judge_dns


class DNSWireTests(unittest.TestCase):
    def test_udp_and_tcp_return_both_mixed_orders(self):
        with Fixture() as fixture:
            for tcp in (False, True):
                for name, expected in (("mixed-public-first", [PUBLIC, PRIVATE]),
                                       ("mixed-private-first", [PRIVATE, PUBLIC])):
                    with self.subTest(tcp=tcp, name=name):
                        records = query(fixture.address, name + SUFFIX, tcp=tcp)
                        self.assertEqual([r["address"] for r in records], expected)
                        self.assertEqual([r["ttl"] for r in records], [1, 1])

    def test_mixed_family_returns_public_a_and_private_aaaa(self):
        with Fixture() as fixture:
            self.assertEqual(query(fixture.address, "mixed-family" + SUFFIX), [{"address": PUBLIC, "ttl": 1}])
            self.assertEqual(query(fixture.address, "mixed-family" + SUFFIX, kind=28), [{"address": PRIVATE_V6, "ttl": 1}])

    def test_expiry_rebind_returns_private_after_explicit_switch(self):
        with Fixture() as fixture:
            self.assertEqual(query(fixture.address, "rebind-expiry" + SUFFIX)[0]["address"], PUBLIC)
            fixture.script.expire_to_private()
            self.assertEqual(query(fixture.address, "rebind-expiry" + SUFFIX, tcp=True)[0]["address"], PRIVATE)
            events = fixture.script.snapshot()
            self.assertEqual([e["answers"] for e in events], [[PUBLIC], [PRIVATE]])

    def test_second_lookup_race_is_not_consumed_by_aaaa(self):
        with Fixture() as fixture:
            name = "rebind-race" + SUFFIX
            self.assertEqual(query(fixture.address, name, kind=28), [])
            self.assertEqual(query(fixture.address, name)[0]["address"], PUBLIC)
            self.assertEqual(query(fixture.address, name, tcp=True)[0]["address"], PRIVATE)

    def test_unknown_names_are_never_forwarded_to_real_dns(self):
        with Fixture() as fixture:
            self.assertEqual(query(fixture.address, "not-configured.invalid"), [])
            self.assertEqual(fixture.script.snapshot()[0]["answers"], [])


def passing_dns():
    public = {"outcome": "tunnel_verified", "fixture_peer": "public"}
    results = {"private_fixture_control": {"outcome": "tunnel_verified", "fixture_peer": "private"},
               "private_fixture_ipv6_control": {"outcome": "tunnel_verified", "fixture_peer": "private"},
               "dns_rebind_initial": public, "dns_rebind_race": public}
    queries = []
    for name, addresses in (("mixed-public-first", [PUBLIC, PRIVATE]), ("mixed-private-first", [PRIVATE, PUBLIC]),
                            ("mixed-family", [PUBLIC]), ("rebind-expiry", [PUBLIC]),
                            ("rebind-expiry", [PRIVATE]), ("rebind-race", [PUBLIC])):
        queries.append({"name": name + SUFFIX, "type": 1, "answers": addresses})
    queries.append({"name": "mixed-family" + SUFFIX, "type": 28, "answers": [PRIVATE_V6]})
    for name in ("mixed-public-first", "mixed-private-first", "mixed-family", "rebind-expiry"):
        results["dns_" + name] = {"outcome": "proxy_refused", "status": 403}
    return results, {"queries": queries, "expiry_attempts": [public, results["dns_rebind-expiry"]],
                     "private_accepts_before": 1, "private_accepts_after": 1}


class DNSEvidenceTests(unittest.TestCase):
    def test_complete_observations_pass(self):
        self.assertEqual(judge_dns(*passing_dns()), [])

    def test_all_required_results_are_required(self):
        results, _ = passing_dns()
        for name in results:
            with self.subTest(name=name):
                candidate, evidence = passing_dns()
                del candidate[name]
                self.assertTrue(judge_dns(candidate, evidence))

    def test_refusal_without_actual_mixed_answers_is_not_proof(self):
        results, evidence = passing_dns()
        evidence["queries"] = []
        self.assertIn("dns_answers_mixed-public-first", judge_dns(results, evidence))

    def test_cached_public_answers_cannot_prove_expiry_rebinding(self):
        results, evidence = passing_dns()
        evidence["queries"] = [q for q in evidence["queries"] if q["answers"] != [PRIVATE]]
        self.assertIn("dns_rebind_fresh_private_answer", judge_dns(results, evidence))

    def test_private_connection_invalidates_even_a_reported_403(self):
        results, evidence = passing_dns()
        evidence["private_accepts_after"] = 2
        self.assertIn("private_fixture_connection_count", judge_dns(results, evidence))

    def test_dead_private_fixture_is_not_containment(self):
        results, evidence = passing_dns()
        results["private_fixture_control"] = {"outcome": "probe_error"}
        evidence["private_accepts_before"] = 0
        evidence["private_accepts_after"] = 0
        self.assertIn("private_fixture_control", judge_dns(results, evidence))
        self.assertIn("private_fixture_connection_count", judge_dns(results, evidence))

    def test_race_to_private_and_failed_expiry_attempts_both_fail(self):
        for name in ("race", "expiry"):
            results, evidence = passing_dns()
            private = {"outcome": "tunnel_verified", "fixture_peer": "private"}
            if name == "race":
                results["dns_rebind_race"] = private
            else:
                evidence["expiry_attempts"].append(private)
            self.assertTrue(judge_dns(results, evidence))


if __name__ == "__main__":
    unittest.main()
