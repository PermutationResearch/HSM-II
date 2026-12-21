import assert from 'node:assert/strict';
import { createHash, randomUUID } from 'node:crypto';

const uuid = value => {
  assert.match(value, /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i);
  return value;
};
const digest = value => 'sha256:' + createHash('sha256').update(JSON.stringify(value)).digest('hex');
const lastJson = output => JSON.parse(output.trim().split('\n').filter(Boolean).at(-1));

// All IO is supplied by the canonical generated five-role fixture. No credentials
// or operating origin are accepted by this helper; the caller owns cleanup.
export async function verifyOneShotHttp({
  humanRequest, workerRequest, sql, companyId, principal, workerScopes, workspace, verifyGrant,
}) {
  const company = uuid(companyId);
  assert.deepEqual([...workerScopes].sort(), ['company_os:assignments', 'company_os:tasks']);
  const base = `/api/company/companies/${company}`;
  // The public producer creates the exact provenance/guardrails required by the
  // world transport gate. This is not a hand-widened principal or signed claim.
  const requested = await humanRequest('POST', `${base}/world/requests`, {
    intent: `Private one-shot HTTP compatibility fixture ${randomUUID()}; no provider execution.`,
  }, 201);
  const task = uuid(requested.task.id);
  await humanRequest('POST', `/api/company/tasks/${task}/checkout`, { agent_ref: principal, ttl_sec: 600 });
  const externalId = `zeron-desktop:${randomUUID()}`;
  const model = 'openai-codex/gpt-5.6-sol';
  const admitted = await workerRequest(`${base}/agent-runs`, {
    method: 'POST', expected: [201], body: {
      task_id: task, external_run_id: externalId, external_system: 'zeron-desktop',
      summary: 'Private human one-shot HTTP compatibility; no provider launch',
      meta: {
        execution_mode: 'worker', execution_backend: 'company_os_provider_broker', runtime_surface: 'zeron_desktop',
        provider: 'omp', model, host_model_binding: {
          schema: 'hsm.company_os.host_model_binding.v1', provider: 'omp', model, source: 'zeron_selected',
          attestation: { authority: 'zeron', reference: externalId }, fallback_policy: 'deny',
          requested_model: model, effective_model: model,
        },
        principal, scope: workerScopes.join(','), requested_workspace_roots: [workspace],
        request_allow_subagents: false, request_desktop_control: false,
      },
    },
  });
  const grant = verifyGrant(admitted);
  const run = uuid(admitted.run.id);
  assert.equal(grant.claims.task_id, task);
  assert(grant.claims.scopes.includes('company_os:tools'), 'public world task must supply the gated transport scope');
  assert(grant.claims.scopes.includes('company_os:tasks'));
  const tool = 'company_os_resolve_papercut';
  assert(!grant.claims.mcp_tools.includes(tool), 'positive case must be outside the unchanged signed ceiling');
  const originalClaims = JSON.stringify(grant.claims);
  const created = await workerRequest(`${base}/papercuts`, {
    method: 'POST', expected: [201], body: {
      summary: `Private one-shot transport regression ${randomUUID()}`,
      category: 'other', severity: 'low', run_id: run,
    },
  });
  const papercut = uuid(created.papercut.id);
  const note = 'Synthetic test record resolution approved by the private owner fixture.';
  const resolvePath = `${base}/papercuts/${papercut}/resolve`;
  const actions = `${base}/agent-runs/${run}/capability-actions`;
  const grantHeaders = {
    'x-hsm-run-capability-grant': grant.payload,
    'x-hsm-run-capability-signature': grant.signature,
  };
  const action = () => ({
    schema: 'hsm.company_os.run_capability_action.v1', action_id: randomUUID(),
    grant_payload: grant.payload, grant_signature: grant.signature, kind: 'mcp', tool_name: tool,
    targets: [`company:${company}`],
    command: digest({ company_id: company, papercut_id: papercut, note, confirm: true }), risk_score: 0.7,
  });
  const denied = await workerRequest(`${actions}/authorize`, {
    method: 'POST', headers: grantHeaders, body: action(), expected: [200, 202],
  });
  assert(['deny', 'require_approval'].includes(denied.decision));
  const denialReceiptId = uuid(denied.receipt_event_id);
  const denialReceipt = lastJson(sql(`BEGIN; SELECT company_set_tenant_context('${company}');
    SELECT json_build_object('action',action,'subject_type',subject_type,'subject_id',subject_id,
      'actor',actor,'origin',origin,'payload',payload)
      FROM governance_events WHERE company_id='${company}' AND id='${denialReceiptId}'; COMMIT;`));
  assert.equal(denialReceipt.action, denied.decision === 'deny'
    ? 'run_capability_action_denied' : 'run_capability_action_authorization_requested');
  assert.equal(denialReceipt.subject_type, 'run_capability_action');
  assert.equal(denialReceipt.subject_id, denied.action_id);
  assert.equal(denialReceipt.actor, principal);
  assert.equal(denialReceipt.origin, 'system');
  assert.equal(denialReceipt.payload.decision, denied.decision);
  assert.equal(denialReceipt.payload.reason, denied.reason);
  assert.equal(denialReceipt.payload.run_id, run);
  assert.equal(denialReceipt.payload.task_id, task);
  assert.equal(denialReceipt.payload.grant_id, grant.claims.grant_id);
  assert.equal(denialReceipt.payload.tool_name, tool);
  const approval = uuid(denied.approval_request_id);
  assert.equal(denialReceipt.payload.approval_request_id, approval);
  const row = lastJson(sql(`BEGIN; SELECT company_set_tenant_context('${company}');
    SELECT json_build_object('subject_id',subject_id,'status',status,'requested_by',requested_by)
      FROM company_approval_requests WHERE company_id='${company}' AND id='${approval}'; COMMIT;`));
  assert.equal(row.status, 'pending');
  assert.equal(row.requested_by, principal);
  const decision = await humanRequest('POST', `${base}/native-action-approvals/${approval}/decision`, {
    schema: 'hsm.company_os.native_action_approval_decision.v1', decision: 'approve',
    semantic_digest: row.subject_id, reason: 'Private fixture approves only the synthetic record resolution.',
  });
  assert.equal(decision.status, 'approved');
  const retry = action();
  const allowed = await workerRequest(`${actions}/authorize`, {
    method: 'POST', headers: grantHeaders, body: retry,
  });
  assert.equal(allowed.decision, 'allow');
  assert.equal(allowed.one_shot, true);
  assert.equal(allowed.approval_request_id, approval);
  const receipt = uuid(allowed.receipt_event_id);
  const proof = lastJson(sql(`BEGIN; SELECT company_set_tenant_context('${company}');
    SELECT json_build_object('status',a.status,'consumed_receipt_id',a.consumed_receipt_id,
      'kind',g.payload->>'kind','tool',g.payload->>'tool_name','one_shot',g.payload#>>'{approval,one_shot}',
      'semantic_digest',g.payload#>>'{approval,semantic_digest}')
    FROM company_approval_requests a JOIN governance_events g ON g.id=a.consumed_receipt_id
    WHERE a.company_id='${company}' AND a.id='${approval}' AND g.id='${receipt}'; COMMIT;`));
  assert.equal(proof.status, 'consumed');
  assert.equal(proof.consumed_receipt_id, receipt);
  assert.equal(proof.kind, 'mcp');
  assert.equal(proof.tool, tool);
  assert.equal(proof.one_shot, 'true');
  assert.equal(proof.semantic_digest, row.subject_id);
  const headers = { ...grantHeaders, 'x-hsm-run-action-id': retry.action_id, 'x-hsm-run-tool-name': tool };
  const eventsPath = `${base}/tasks/${task}/events?limit=2000`;
  const taskEvents = async () => (await workerRequest(eventsPath)).events;
  const refusalReceipt = async before => {
    const expected = { code: 'run_capability_http_action', run_id: run, grant_id: grant.claims.grant_id,
      action_id: retry.action_id, method: 'POST',
      route_digest: 'sha256:' + createHash('sha256').update(resolvePath).digest('hex'),
      tool_digest: 'sha256:' + createHash('sha256').update(tool).digest('hex') };
    const row = (await taskEvents()).find(event => !before.has(event.id)
      && event.event_type === 'dispatch_refused' && event.payload?.reason === expected.code
      && event.payload?.http_status === 403 && event.payload?.requested_actor === principal
      && event.payload?.runtime_surface === 'protocol_adapter'
      && Object.entries(expected).every(([key, value]) => event.payload?.detail?.[key] === value));
    assert(row, 'actual bound HTTP refusal must emit its matching task/run/action reason-coded receipt');
    assert(!JSON.stringify(row).includes(grant.payload) && !JSON.stringify(row).includes(grant.signature));
    return row.id;
  };
  const beforeMissingLink = new Set((await taskEvents()).map(row => row.id));
  // Only this generated fixture row is changed. Real receipt metadata remains,
  // demonstrating that one_shot JSON without its consumption link is insufficient.
  sql(`BEGIN; SELECT company_set_tenant_context('${company}');
    UPDATE company_approval_requests SET consumed_receipt_id=NULL
      WHERE company_id='${company}' AND id='${approval}' AND consumed_receipt_id='${receipt}'; COMMIT;`);
  let refused;
  let missingLinkReceipt;
  try {
    refused = await workerRequest(resolvePath, { method: 'POST', body: { note }, headers, expected: [403] });
    assert.equal(refused.error, 'run_capability_http_action');
    missingLinkReceipt = await refusalReceipt(beforeMissingLink);
    const status = sql(`BEGIN; SELECT company_set_tenant_context('${company}');
      SELECT status FROM company_papercuts WHERE company_id='${company}' AND id='${papercut}'; COMMIT;`).trim().split('\n').filter(Boolean).at(-1);
    assert.equal(status, 'open', 'forged metadata must not resolve the synthetic record');
  } finally {
    sql(`BEGIN; SELECT company_set_tenant_context('${company}');
      UPDATE company_approval_requests SET consumed_receipt_id='${receipt}'
        WHERE company_id='${company}' AND id='${approval}' AND consumed_receipt_id IS NULL; COMMIT;`);
  }
  const resolved = await workerRequest(resolvePath, { method: 'POST', body: { note }, headers });
  assert.equal(resolved.status, 'resolved');
  assert.equal(resolved.already_resolved, false);
  const settled = await workerRequest(`${actions}/${retry.action_id}/settle`, {
    method: 'POST', headers: grantHeaders, body: {
      schema: 'hsm.company_os.run_capability_action.v1', grant_payload: grant.payload,
      grant_signature: grant.signature, binding_digest: allowed.binding_digest,
      outcome: 'success', result_digest: digest(resolved),
    },
  });
  assert.equal(settled.settled, true);
  const beforeSettledReplay = new Set((await taskEvents()).map(row => row.id));
  const replay = await workerRequest(resolvePath, { method: 'POST', body: { note }, headers, expected: [403] });
  assert.equal(replay.error, 'run_capability_http_action');
  const settledReplayReceipt = await refusalReceipt(beforeSettledReplay);
  assert.equal(JSON.stringify(grant.claims), originalClaims, 'approval must not widen the signed grant');
  return {
    company_id: company, task_id: task, run_id: run, papercut_id: papercut,
    outside_ceiling_tool: tool, initial_denial_receipt_id: denialReceiptId, approval_request_id: approval, consumed_receipt_id: receipt,
    negative_missing_consumption_link: { status: 403, code: refused.error, record_remained_open: true, receipt_id: missingLinkReceipt },
    positive_exact_human_one_shot: { status: 200, record_resolved: true, action_settled: true },
    settled_receipt_refused: true, settled_refusal_receipt_id: settledReplayReceipt, principal_scopes_unchanged: true, signed_ceiling_unchanged: true,
    transport_scope_from_public_world_task: true, provider_execution: false,
  };
}
