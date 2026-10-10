import test from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { once } from 'node:events';
import { pathToFileURL, fileURLToPath } from 'node:url';
const moduleUrl = process.env.HSM_MEMORY_SOURCE_INVENTORY_TEST_MODULE ? pathToFileURL(process.env.HSM_MEMORY_SOURCE_INVENTORY_TEST_MODULE) : new URL('./company-os-memory-source-inventory.mjs', import.meta.url);
const { collectSourceInventory } = await import(moduleUrl);
const ROOT = fileURLToPath(new URL('..', import.meta.url));
const COMPANY = '00000000-0000-0000-0000-000000000001';
const RECORD = '00000000-0000-0000-0000-000000000002';
const FOREIGN = '00000000-0000-0000-0000-000000000003';
const row = { id: RECORD, company_id: COMPANY, source_type: 'connector_artifacts', source_uri: 'https://private.example/doc?secret=private-token', metadata: { private: 'secret-body' }, extracted_text: 'secret-body', extraction_status: 'failed', created_at: '2026-10-10T01:00:00Z', memory_id: null };
async function fixture(artifacts, options = {}) {
  const requests = [];
  const server = createServer((request, response) => {
    requests.push({ path: request.url, principal: request.headers['x-hsm-principal-token'], bearer: request.headers.authorization });
    if (options.status) { response.writeHead(options.status, options.headers); response.end('private-server-diagnostic'); return; }
    const body = request.url.includes('/memory/artifacts') ? { artifacts } : request.url.includes('/memory-candidates') ? { candidates: [] } : { entries: [] };
    response.writeHead(200, { 'content-type': 'application/json' }); response.end(JSON.stringify(body));
  });
  server.listen(0, '127.0.0.1'); await once(server, 'listening');
  try {
    const report = await collectSourceInventory({ root: ROOT, apiUrl: `http://127.0.0.1:${server.address().port}`, companyId: COMPANY, principalToken: 'private-principal', bearerToken: 'private-bearer' });
    return { report, requests };
  } finally { server.closeAllConnections(); await new Promise(resolve => server.close(resolve)); }
}

test('actual selected-company HTTP reads preserve opaque state and exclude content and credentials', async () => {
  const { report, requests } = await fixture([row]);
  assert.equal(report.all_reads_observed, true);
  assert.equal(report.records.artifacts[0].state, 'failed');
  assert.equal(report.records.artifacts[0].artifact_id, RECORD);
  assert.equal(report.records.artifacts[0].created_at, '2026-10-10T01:00:00.000Z');
  assert.match(report.records.artifacts[0].source_uri_sha256, /^[a-f0-9]{64}$/);
  for (const request of requests) {
    assert.ok(request.path.startsWith(`/api/company/companies/${COMPANY}/`));
    assert.equal(request.principal, 'private-principal'); assert.equal(request.bearer, 'Bearer private-bearer');
  }
  for (const secret of ['secret-body', 'private-token', 'private.example', 'private-principal', 'private-bearer']) assert.ok(!JSON.stringify(report).includes(secret));
  assert.equal(report.maturity_gate_passed, false);
});

test('foreign record refuses the whole observation without exposing identity or counts', async () => {
  const { report } = await fixture([{ ...row, company_id: FOREIGN }]);
  assert.equal(report.all_reads_observed, false);
  assert.equal(report.canonical_reads[0].reason_code, 'tenant_binding_refused');
  assert.deepEqual(report.records.artifacts, []);
  assert.ok(!JSON.stringify(report).includes(FOREIGN));
  assert.equal(report.canonical_reads[0].observed_rows, undefined);
});

test('caller connector/decision/playbook labels never establish capture adapters', async () => {
  const { report } = await fixture([row, { ...row, source_type: 'decisions' }, { ...row, source_type: 'playbook' }]);
  const families = Object.fromEntries(report.source_families.map(family => [family.family, family]));
  assert.equal(families.connector_artifacts.availability, 'unavailable');
  assert.equal(families.decisions.availability, 'unavailable');
  assert.equal(families.tasks.availability, 'conditional_generated_candidate');
  assert.equal(families.playbooks.availability, 'partial_reviewed_store_promotion');
  assert.equal(report.records.artifacts.length, 3);
  assert.equal(report.maturity_gate_passed, false);
});

test('authorization refusal and redirect never disclose backend diagnostics or forward credentials', async () => {
  for (const status of [403, 302]) {
    const { report, requests } = await fixture([], { status, headers: { location: 'https://foreign.example/secret' } });
    assert.equal(report.all_reads_observed, false); assert.equal(requests.length, 3);
    assert.ok(!JSON.stringify(report).includes('private-server-diagnostic')); assert.ok(!JSON.stringify(report).includes('foreign.example'));
  }
});

test('missing principal and remote plaintext origin refuse before making requests', async () => {
  let requests = 0;
  const fetchImpl = () => { requests += 1; throw new Error('unexpected'); };
  await assert.rejects(collectSourceInventory({ root: ROOT, apiUrl: 'http://127.0.0.1:1', companyId: COMPANY, principalToken: '', fetchImpl }), /selected_company_principal_required/);
  await assert.rejects(collectSourceInventory({ root: ROOT, apiUrl: 'http://remote.example', companyId: COMPANY, principalToken: 'private', fetchImpl }), /plaintext_remote_api_refused/);
  assert.equal(requests, 0);
});
