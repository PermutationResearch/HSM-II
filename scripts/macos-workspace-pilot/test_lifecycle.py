import io
import unittest

from lifecycle_client import heartbeat
from lifecycle_proof import CHECKS, judge


class ReferenceSocket:
    """A deterministic external TLS-stream seam; HTTPResponse remains real."""
    def sendall(self, _data):
        pass

    def makefile(self, _mode):
        return io.BytesIO(b'HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\ntest\r\n0\r\n\r\n')


class LifecycleEvidenceTests(unittest.TestCase):
    def test_chunked_keepalive_is_a_live_positive_control(self):
        self.assertTrue(heartbeat(ReferenceSocket()))

    def test_missing_closure_rotation_or_join_cannot_pass(self):
        report = {'checks': {name: True for name in CHECKS}, 'revocation_ms': 20, 'loss_ms': 30,
                  'controls': {'before_revoke_keepalive': True, 'before_loss_keepalive': True}}
        self.assertEqual(judge(report), [])
        for name in CHECKS:
            changed = dict(report, checks={**report['checks'], name: False})
            self.assertIn(name, judge(changed))
        for invalid in (-1, 10000, True, None):
            self.assertIn('revocation_ms', judge(dict(report, revocation_ms=invalid)))


if __name__ == '__main__':
    unittest.main()
