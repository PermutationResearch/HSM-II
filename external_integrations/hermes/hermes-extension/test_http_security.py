"""Exercise the public optional-adapter HTTP boundary without a Hermes runtime."""
import importlib.util
import os
import sys
import tempfile
import unittest
from pathlib import Path
import httpx

spec = importlib.util.spec_from_file_location('hermes_review_server', os.getenv('HERMES_REVIEW_SERVER_FILE', str(Path(__file__).with_name('server.py'))))
server = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = server
spec.loader.exec_module(server)
server.HERMES_AVAILABLE = False

class HttpSecurityTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.old_token = os.environ.get('HSM_HERMES_AUTH_TOKEN')
        os.environ['HSM_HERMES_AUTH_TOKEN'] = 'fixture-token'
        self.client = httpx.AsyncClient(transport=httpx.ASGITransport(app=server.app), base_url='http://fixture')

    async def asyncTearDown(self):
        await self.client.aclose()
        if self.old_token is None:
            os.environ.pop('HSM_HERMES_AUTH_TOKEN', None)
        else:
            os.environ['HSM_HERMES_AUTH_TOKEN'] = self.old_token

    async def test_unauthenticated_execution_is_denied(self):
        response = await self.client.post('/api/v1/execute', json={'prompt': 'fixture'})
        self.assertEqual(response.status_code, 401)

    async def test_unconfigured_authentication_is_unavailable(self):
        os.environ.pop('HSM_HERMES_AUTH_TOKEN')
        response = await self.client.get('/api/v1/health')
        self.assertEqual(response.status_code, 503)

    async def test_missing_runtime_never_reports_task_success(self):
        response = await self.client.post('/api/v1/execute', headers={'Authorization': 'Bearer fixture-token'}, json={'prompt': 'fixture'})
        self.assertEqual(response.status_code, 503)

    async def test_skill_traversal_is_a_conflict_without_outside_write(self):
        with tempfile.TemporaryDirectory() as directory:
            old_home = os.environ.get('HOME')
            os.environ['HOME'] = directory
            try:
                response = await self.client.post('/api/v1/skills/sync', headers={'Authorization': 'Bearer fixture-token'}, json=[{'name': 'x/../../victim', 'description': 'fixture', 'content': 'bad'}])
                self.assertEqual(response.status_code, 200)
                self.assertEqual(len(response.json()['conflicts']), 1)
                self.assertEqual(response.json()['imported'], [])
                self.assertFalse((Path(directory) / '.hermes' / 'victim.md').exists())
            finally:
                if old_home is None:
                    os.environ.pop('HOME', None)
                else:
                    os.environ['HOME'] = old_home

if __name__ == '__main__':
    unittest.main()
