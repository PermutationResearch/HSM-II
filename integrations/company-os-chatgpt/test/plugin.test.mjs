import assert from 'node:assert/strict';
import test from 'node:test';
import { Client } from '@modelcontextprotocol/sdk/client/index.js';
import { InMemoryTransport } from '@modelcontextprotocol/sdk/inMemory.js';
import { createPlugin, CompanyOsMcpClient, READ_TOOLS } from '../dist/server.js';
const companyId = '11111111-1111-4111-8111-111111111111';
async function connect(t, fetchImpl) {
  const client = new CompanyOsMcpClient({ apiBase: 'https://company.example', defaultCompanyId: companyId, principalCompanyId: companyId, principalToken: 'fixture', bearerToken: 'fixture', fetchImpl });
  const plugin = await createPlugin({ client, html: '<html>Fixture UI</html>' });
  const caller = new Client({ name: 'test-host', version: '1' });
  const [a, b] = InMemoryTransport.createLinkedPair();
  await plugin.server.connect(a); await caller.connect(b);
  t.after(async () => { await caller.close(); await plugin.close(); });
  return caller;
}
test('host discovers native entrypoints, reads the UI and receives canonical task evidence', async t => {
  const requests = [];
  const caller = await connect(t, async (url, options) => { requests.push([String(url), options.method]); return new Response(JSON.stringify({ tasks: [{ id: 'task-1', title: 'Review minutes', state: 'open' }] }), { status: 200 }); });
  const { tools } = await caller.listTools();
  assert.equal(tools.length, READ_TOOLS.length + 2);
  assert.ok(tools.every(tool => tool.annotations.readOnlyHint));
  assert.deepEqual(tools.find(tool => tool.name === 'company_os_overview')._meta['openai/ui'].entrypoints, [{ type: 'global' }]);
  assert.deepEqual(tools.find(tool => tool.name === 'company_os_work_evidence')._meta['openai/ui'].entrypoints, [{ type: 'thread' }]);
  const resource = await caller.readResource({ uri: 'ui://company-os/work-and-evidence' });
  assert.equal(resource.contents[0].text, '<html>Fixture UI</html>');
  const result = await caller.callTool({ name: 'company_os_list_tasks', arguments: { limit: 5 } });
  assert.equal(result.structuredContent.schema, 'hsm.company_os.result.v1');
  assert.ok(JSON.stringify(result.structuredContent.data).includes('Review minutes'), JSON.stringify(result.structuredContent));
  assert.ok(requests.some(([url]) => url.includes(`/companies/${companyId}/tasks`) && url.includes('limit=5')));
});
test('cross-company reads are refused before any host request', async t => {
  let requests = 0;
  const caller = await connect(t, async () => { requests++; throw new Error('Unexpected request'); });
  const result = await caller.callTool({ name: 'company_os_list_tasks', arguments: { company_id: '22222222-2222-4222-8222-222222222222' } });
  assert.equal(result.isError, true); assert.equal(requests, 0);
  assert.match(result.content[0].text, /Cross-company/);
});
test('overview retains a failed section and bounds every list', async t => {
  const urls = [];
  const caller = await connect(t, async url => { urls.push(String(url)); return new Response(JSON.stringify(String(url).includes('workflow-approvals') ? { error: 'forbidden' } : { items: [] }), { status: String(url).includes('workflow-approvals') ? 403 : 200 }); });
  const result = await caller.callTool({ name: 'company_os_overview', arguments: {} });
  assert.equal(result.structuredContent.company_id, companyId);
  assert.equal(result.structuredContent.sections.approvals.isError, true);
  assert.equal(result.structuredContent.sections.tasks.structuredContent.outcome.state, 'succeeded');
  assert.equal(urls.filter(url => url.includes('limit=20')).length, 3);
});
