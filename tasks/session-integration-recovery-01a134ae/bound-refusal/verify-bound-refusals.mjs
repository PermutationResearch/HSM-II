import assert from 'node:assert/strict';
import { createHash, randomUUID, sign } from 'node:crypto';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';

const hash = text => 'sha256:' + createHash('sha256').update(text).digest('hex');
const digest = value => hash(JSON.stringify(value));
const correlation = (grant, action, method, path, tool, code) => ({
  run_id: grant.claims.run_id, grant_id: grant.claims.grant_id, action_id: action,
  method, route_digest: hash(path), tool_digest: hash(tool), code,
});
const match = (row, expected) => Object.entries(expected).every(([key, value]) => row?.[key] === value);

// All calls use real HTTP against generated companies. Receipt assertions never use SQL.
export async function verifyBoundRefusals({ request, humanRequest, receiptRead, companyId, otherCompanyId,
  principal, workerScopes, workspace, grant, verifyGrant, signingKey, evidence }) {
  const base = `/api/company/companies/${companyId}`;
  assert.equal(grant.claims.company_id, companyId);
  assert.equal(grant.claims.task_id, null);
  const results = [];
  const progress = () => writeFileSync(join(evidence, 'refusal-results.json'),
    `${JSON.stringify({ phase: 'cases_running', outcomes: results }, null, 2)}\n`, { mode: 0o600 });
  const gov = async (company = companyId) => (await receiptRead(`/api/company/companies/${company}/governance/events?action=run_capability_action_refused&limit=200`)).events;
  const bound = (selected, action, tool) => ({ 'x-hsm-run-capability-grant': selected.payload,
    'x-hsm-run-capability-signature': selected.signature, 'x-hsm-run-action-id': action, 'x-hsm-run-tool-name': tool });
  const action = randomUUID(), tool = 'company_os_papercut';
  const body = { summary: `Private refusal evidence ${randomUUID()}`, category: 'other', severity: 'low',
    run_id: grant.claims.run_id, tool_call_id: action };
  const authorized = await request(`${base}/agent-runs/${grant.claims.run_id}/capability-actions/authorize`, {
    method: 'POST', headers: bound(grant, action, tool), body: {
      schema: 'hsm.company_os.run_capability_action.v1', action_id: action,
      grant_payload: grant.payload, grant_signature: grant.signature, kind: 'mcp', tool_name: tool,
      targets: [`company:${companyId}`], command: digest({ company_id: companyId, ...body, confirm: true }), risk_score: 0.6,
    },
  });
  assert.equal(authorized.decision, 'allow');
  const wrongCompanyBefore = new Set((await gov(otherCompanyId)).map(row => row.id));
  async function refuse(name, method, path, selectedTool, code) {
    const before = new Set((await gov()).map(row => row.id));
    const refused = await request(path, { method, ...(method === 'POST' ? { body } : {}),
      headers: bound(grant, action, selectedTool), expected: [403] });
    assert.equal(refused.error, code, `${name}: original refusal must remain unchanged`);
    const expected = correlation(grant, action, method, path, selectedTool, code);
    const rows = (await gov()).filter(row => !before.has(row.id));
    const receipt = rows.find(row => row.origin === 'system' && row.actor === principal
      && row.subject_type === 'agent_run' && row.subject_id === grant.claims.run_id
      && row.payload?.reason === code && row.payload?.http_status === 403 && match(row.payload?.detail, expected));
    results.push({ name, kind: 'governance', status: 403, reason: code, receipt_found: Boolean(receipt),
      receipt_id: receipt?.id ?? null, correlation: expected });
    progress();
    if (receipt) assert(!JSON.stringify(receipt).includes(grant.payload) && !JSON.stringify(receipt).includes(grant.signature), 'receipt leaked grant material');
  }
  await refuse('wrong_method', 'GET', `${base}/papercuts`, tool, 'run_capability_http_scope');
  await refuse('wrong_route', 'POST', `${base}/tools/discover`, tool, 'run_capability_http_scope');
  await refuse('wrong_operation', 'POST', `${base}/papercuts/${randomUUID()}/resolve`, tool, 'run_capability_http_scope');
  await refuse('wrong_tool', 'POST', `${base}/papercuts`, 'company_os_resolve_papercut', 'run_capability_http_action');
  await refuse('wrong_tenant', 'POST', `/api/company/companies/${otherCompanyId}/papercuts`, tool, 'run_capability_http_company');
  assert.deepEqual((await gov(otherCompanyId)).map(row => row.id).sort(), [...wrongCompanyBefore].sort(), 'wrong URI tenant must never receive attributed evidence');
  const captured = await request(`${base}/papercuts`, { method: 'POST', expected: [201], body, headers: bound(grant, action, tool) });
  const settled = await request(`${base}/agent-runs/${grant.claims.run_id}/capability-actions/${action}/settle`, {
    method: 'POST', headers: bound(grant, action, tool), body: {
      schema: 'hsm.company_os.run_capability_action.v1', grant_payload: grant.payload,
      grant_signature: grant.signature, binding_digest: authorized.binding_digest, outcome: 'success', result_digest: digest(captured),
    },
  });
  assert.equal(settled.settled, true);
  await refuse('settled_reuse', 'POST', `${base}/papercuts`, tool, 'run_capability_http_action');

  // Create/checkout/admit through public APIs, not a synthetic claims-only task anchor.
  const task = (await humanRequest('POST', `${base}/world/requests`, {
    intent: `Private bound HTTP refusal task fixture ${randomUUID()}; no provider execution.`,
  }, 201)).task.id;
  await humanRequest('POST', `/api/company/tasks/${task}/checkout`, { agent_ref: principal, ttl_sec: 600 });
  const external = `zeron-desktop:${randomUUID()}`, model = 'openai-codex/gpt-5.6-sol';
  const admitted = await request(`${base}/agent-runs`, { method: 'POST', expected: [201], body: {
    task_id: task, external_run_id: external, external_system: 'zeron-desktop',
    summary: 'Private bound HTTP refusal task; no provider launch', meta: {
      execution_mode: 'worker', execution_backend: 'company_os_provider_broker', runtime_surface: 'zeron_desktop', provider: 'omp', model,
      host_model_binding: { schema: 'hsm.company_os.host_model_binding.v1', provider: 'omp', model, source: 'zeron_selected',
        attestation: { authority: 'zeron', reference: external }, fallback_policy: 'deny', requested_model: model, effective_model: model },
      principal, scope: workerScopes.join(','), requested_workspace_roots: [workspace], request_allow_subagents: false, request_desktop_control: false,
    },
  } });
  const taskGrant = verifyGrant(admitted);
  assert.equal(taskGrant.claims.task_id, task);
  const eventsPath = `${base}/tasks/${task}/events?limit=2000`;
  const beforeTask = new Set((await request(eventsPath)).events.map(row => row.id));
  const taskAction = randomUUID(), taskPath = `${base}/papercuts`;
  const taskRefused = await request(taskPath, { headers: bound(taskGrant, taskAction, tool), expected: [403] });
  assert.equal(taskRefused.error, 'run_capability_http_scope');
  const expected = correlation(taskGrant, taskAction, 'GET', taskPath, tool, taskRefused.error);
  const taskReceipt = (await request(eventsPath)).events.find(row => !beforeTask.has(row.id)
    && row.event_type === 'dispatch_refused' && row.payload?.reason === taskRefused.error
    && row.payload?.http_status === 403 && row.payload?.requested_actor === principal
    && row.payload?.runtime_surface === 'protocol_adapter' && match(row.payload?.detail, expected));
  if (taskReceipt) assert(!JSON.stringify(taskReceipt).includes(taskGrant.payload)
    && !JSON.stringify(taskReceipt).includes(taskGrant.signature), 'task receipt leaked grant material');
  results.push({ name: 'task_anchored', kind: 'task', task_id: task, status: 403, reason: taskRefused.error,
    receipt_found: Boolean(taskReceipt), receipt_id: taskReceipt?.id ?? null, correlation: expected });

  progress();
  const beforeUntrusted = (await gov()).map(row => row.id).sort();
  const beforeUntrustedTask = (await request(eventsPath)).events.map(row => row.id).sort();
  // A real signature without immutable server issuance cannot mint a claimed identity receipt.
  const originalBytes = Buffer.from(taskGrant.payload, 'base64url');
  const originalText = originalBytes.toString('utf8');
  const newGrantId = randomUUID();
  const exactField = `"grant_id":"${taskGrant.claims.grant_id}"`;
  assert.equal(originalText.split(exactField).length, 2, 'expected exactly one canonical grant_id field');
  // Preserve Rust's signed field order and number encoding (including 1.0).
  const bytes = Buffer.from(originalText.replace(exactField, `"grant_id":"${newGrantId}"`));
  const unissuedClaims = JSON.parse(bytes);
  assert.equal(unissuedClaims.task_id, task);
  assert.deepEqual({ ...unissuedClaims, grant_id: taskGrant.claims.grant_id }, JSON.parse(originalBytes));
  const unissued = { claims: unissuedClaims, payload: bytes.toString('base64url'),
    signature: sign(null, Buffer.concat([Buffer.from('hsm.company_os.run_capability_grant.v1\0'), bytes]), signingKey).toString('base64url') };
  const unissuedRefusal = await request(taskPath, { headers: bound(unissued, randomUUID(), tool), expected: [403] });
  assert.equal(unissuedRefusal.error, 'run_capability_http_scope');
  const victimField = `"company_id":"${companyId}"`;
  const forgedText = Buffer.from(grant.payload, 'base64url').toString('utf8');
  assert.equal(forgedText.split(victimField).length, 2);
  const forged = { ...grant, payload: Buffer.from(forgedText.replace(victimField,
    `"company_id":"${otherCompanyId}"`)).toString('base64url') };
  const forgedRefusal = await request(taskPath, { headers: bound(forged, randomUUID(), tool), expected: [401] });
  assert.equal(forgedRefusal.error, 'run_capability_invalid');
  assert.deepEqual((await gov()).map(row => row.id).sort(), beforeUntrusted, 'unissued/forged identity minted a source-company receipt');
  assert.deepEqual((await gov(otherCompanyId)).map(row => row.id).sort(), [...wrongCompanyBefore].sort(), 'forged identity minted a claimed-company receipt');
  assert.deepEqual((await request(eventsPath)).events.map(row => row.id).sort(), beforeUntrustedTask, 'unissued identity minted a claimed task receipt');
  const result = { schema: 'company_os.bound_mcp_public_refusal.v1', cases: results.length,
    matched_receipts: results.filter(row => row.receipt_found).length, missing_receipts: results.filter(row => !row.receipt_found).length,
    forged_and_unissued_no_attribution: true, wrong_uri_tenant_no_attribution: true, outcomes: results };
  writeFileSync(join(evidence, 'refusal-results.json'), `${JSON.stringify(result, null, 2)}\n`, { mode: 0o600 });
  return result;
}
