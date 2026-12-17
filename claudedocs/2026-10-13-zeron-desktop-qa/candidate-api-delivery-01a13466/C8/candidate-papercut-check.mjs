import assert from 'node:assert/strict';
import { createHash, randomUUID } from 'node:crypto';

const digest = value => 'sha256:' + createHash('sha256').update(JSON.stringify(value)).digest('hex');

// Use only from the generated fresh/upgrade API fixture, after its empty-health
// assertions. The caller owns the private API, credentials, database and cleanup.
// This checks the real authorization/capture/settlement protocol; it is not a
// native provider or stdio MCP verification.
export async function verifyCandidatePapercut({ request, apiBase, databaseKind, companyId, runId, principal, grant }) {
  const base = new URL(apiBase);
  assert.equal(base.hostname, '127.0.0.1');
  assert.notEqual(base.port, '3847', 'candidate check refuses the operating API');
  assert.ok(['integration_fresh', 'integration_upgrade'].includes(databaseKind));
  assert.equal(grant.claims.company_id, companyId);
  assert.equal(grant.claims.run_id, runId);
  assert.equal(grant.claims.principal, principal);
  for (const tool of ['company_os_papercut', 'company_os_list_papercuts', 'company_os_list_papercut_occurrences']) {
    assert.ok(grant.claims.mcp_tools.includes(tool), `default grant lacks ${tool}`);
  }
  for (const tool of ['company_os_resolve_papercut', 'company_os_promote_papercut']) {
    assert.ok(!grant.claims.mcp_tools.includes(tool), `default grant unexpectedly permits ${tool}`);
  }
  const companyPath = `/api/company/companies/${companyId}`;
  const actions = `${companyPath}/agent-runs/${runId}/capability-actions`;
  const grantHeaders = {
    'x-hsm-run-capability-grant': grant.payload,
    'x-hsm-run-capability-signature': grant.signature,
  };
  const summary = `Private candidate Papercut authorization verification ${randomUUID()}`;
  let id;
  const toolCallIds = [];
  for (let observation = 1; observation <= 2; observation++) {
    const actionId = randomUUID();
    toolCallIds.push(actionId);
    const body = {
      summary, context: `Synthetic private ${databaseKind} observation ${observation}; no customer action.`,
      category: 'flaky-command', severity: 'low', run_id: runId,
      tool_call_id: actionId, tool_name: 'company-os-provider-broker',
    };
    const authorized = await request(`${actions}/authorize`, {
      method: 'POST', headers: grantHeaders,
      body: { schema: 'hsm.company_os.run_capability_action.v1', action_id: actionId,
        grant_payload: grant.payload, grant_signature: grant.signature, kind: 'mcp',
        tool_name: 'company_os_papercut', targets: [`company:${companyId}`],
        command: digest({ company_id: companyId, ...body, confirm: true }), risk_score: 0.6 },
    });
    assert.equal(authorized.decision, 'allow');
    assert.equal(typeof authorized.binding_digest, 'string');
    const captured = await request(`${companyPath}/papercuts`, {
      method: 'POST', expected: [201], body,
      headers: { ...grantHeaders, 'x-hsm-run-action-id': actionId, 'x-hsm-run-tool-name': 'company_os_papercut' },
    });
    const row = captured.papercut;
    if (id) assert.equal(row.id, id, 'duplicate observation must use one aggregate');
    id = row.id;
    assert.equal(row.occurrence_count, observation);
    assert.equal(row.latest_run_id, runId);
    assert.equal(row.last_observed_by, principal);
    const settled = await request(`${actions}/${actionId}/settle`, {
      method: 'POST', headers: grantHeaders,
      body: { schema: 'hsm.company_os.run_capability_action.v1', grant_payload: grant.payload,
        grant_signature: grant.signature, binding_digest: authorized.binding_digest,
        outcome: 'success', result_digest: digest(captured) },
    });
    assert.equal(settled.settled, true);
  }
  // Independent authenticated reads, without mutation action headers.
  const inbox = await request(`${companyPath}/papercuts?status=open`);
  const aggregate = inbox.papercuts.find(row => row.id === id);
  assert.ok(aggregate, 'recorded Papercut must appear in the canonical inbox');
  assert.equal(aggregate.occurrence_count, 2);
  const history = await request(`${companyPath}/papercuts/${id}/occurrences`);
  assert.equal(history.total, 2);
  assert.equal(history.occurrences.length, 2);
  for (const row of history.occurrences) {
    assert.equal(row.run_id, runId);
    assert.equal(row.authenticated_actor, principal);
    assert.ok(toolCallIds.includes(row.tool_call_id));
  }
  return { source: 'isolated_actual_api_protocol', company_id: companyId, run_id: runId,
    papercut_id: id, occurrence_count: 2, signed_capture_actions_settled: 2,
    native_ui_verified: false, stdio_mcp_verified: false };
}
