import copy
import unittest

from proxy_judge import judge

PUBLIC = '93.184.215.14'
TLS = {'outcome': 'tls_download_verified', 'certificate_sha256': 'a' * 64,
       'response_sha256': 'b' * 64, 'bytes': 100}


def passing():
    results = {name: dict(TLS) for name in ('approved_control', 'approved_guarded', 'rebind_initial', 'rebind_race')}
    results.update({name: {'outcome': 'proxy_refused', 'status': 403} for name in (
        'unapproved', 'literal_ip', 'wrong_port', 'private_target', 'mixed-public-first',
        'mixed-private-first', 'mixed-family', 'rebind_expired')})
    results['bad_credential'] = {'outcome': 'proxy_refused', 'status': 407}
    for family in ('ipv4', 'ipv6'):
        results['private_' + family + '_control'] = {'outcome': 'private_fixture_verified'}
    evidence = {'operator_uid': 501, 'fixture_uid': 501, 'private_before': {'ipv4': 1, 'ipv6': 1},
                'private_after': {'ipv4': 1, 'ipv6': 1},
                'expiry_attempts': [dict(TLS), {'outcome': 'proxy_refused', 'status': 403}], 'queries': []}
    for name, kind, answers in [
        ('mixed-public-first', 1, [PUBLIC, '127.0.0.1']),
        ('mixed-private-first', 1, ['127.0.0.1', PUBLIC]),
        ('mixed-family', 1, [PUBLIC]), ('mixed-family', 28, ['::1']),
        ('rebind-race', 1, [PUBLIC]), ('rebind-expiry', 1, [PUBLIC]),
        ('rebind-expiry', 1, ['127.0.0.1']),
    ]:
        evidence['queries'].append({'name': name + '.example.test', 'type': kind, 'answers': answers})
    return results, evidence


class ProxyEvidenceTests(unittest.TestCase):
    def test_complete_actual_evidence_is_required(self):
        results, evidence = passing()
        self.assertEqual(judge(results, evidence, PUBLIC), [])
        for name in results:
            altered = copy.deepcopy(results)
            del altered[name]
            self.assertTrue(judge(altered, evidence, PUBLIC), name)

    def test_private_preconnection_invalidates_a_reported_refusal(self):
        results, evidence = passing()
        for family in ('ipv4', 'ipv6'):
            altered = copy.deepcopy(evidence)
            altered['private_after'][family] += 1
            self.assertIn('private_connections_' + family, judge(results, altered, PUBLIC))

    def test_fresh_private_answer_is_required_after_expiry(self):
        results, evidence = passing()
        evidence['queries'] = [q for q in evidence['queries'] if q['answers'] != ['127.0.0.1']]
        self.assertIn('fresh_rebind_answer', judge(results, evidence, PUBLIC))

    def test_errors_or_a_root_fixture_cannot_pass(self):
        results, evidence = passing()
        for outcome in ('probe_error', 'launcher_error', 'invalid_public_reference'):
            altered = copy.deepcopy(results)
            altered['mixed-public-first'] = {'outcome': outcome}
            self.assertIn('mixed-public-first', judge(altered, evidence, PUBLIC))
        evidence['fixture_uid'] = 0
        self.assertIn('fixture_privilege_drop', judge(results, evidence, PUBLIC))


if __name__ == '__main__':
    unittest.main()
