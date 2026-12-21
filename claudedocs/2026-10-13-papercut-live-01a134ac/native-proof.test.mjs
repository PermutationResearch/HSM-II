import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, writeFileSync, readFileSync, rmSync, mkdirSync, symlinkSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { spawnSync } from 'node:child_process';
import { generateKeyPairSync, sign } from 'node:crypto';
import { fileURLToPath } from 'node:url';
import { nativeActionId, outputPapercutIds, trustedCaptureRefs, verifyGrantFile, privateRead, savePrivateOutput, CompanyReadClient, nativeSnapshot, REQUIRED_TOOLS } from './native-proof-common.mjs';
import { correlateEvidence } from './native-run-correlate.mjs';
import { buildReadback } from './native-run-readback.mjs';

const companyId = '11111111-1111-4111-8111-111111111111';
const chatId = '22222222-2222-4222-8222-222222222222';
const runId = '33333333-3333-4333-8333-333333333333';
const otherRunId = '44444444-4444-4444-8444-444444444444';
const grantId = '55555555-5555-4555-8555-555555555555';
const taskId = '66666666-6666-4666-8666-666666666666';
const papercutId = '77777777-7777-4777-8777-777777777777';
const actor = 'zeron-desktop-device-fixture';
const hash = 'sha256:' + 'a'.repeat(64);
const id = n => `88888888-8888-4888-8888-${String(n).padStart(12, '0')}`;
const healthCall = 'health-fixture-call';
const part = (tool, partId, error = false) => ({ kind: 'tool', id: partId, resolved: true, isError: error, call: { kind: 'mcp', server: 'company-os', tool } });
function allow(tool, actionId, selectedRun = runId) {
  return { id: id(1), actor, action: 'run_capability_action_allowed', payload: { schema: 'hsm.company_os.run_capability_action_receipt.v1', run_id: selectedRun, action_id: actionId, grant_id: grantId, decision: 'allow', kind: 'mcp', tool_name: tool, binding_digest: hash } };
}
function settle(actionId, selectedRun = runId, outcome = 'success') {
  return { id: id(2), action: 'run_capability_action_settled', payload: { schema: 'hsm.company_os.run_capability_action_settlement.v1', run_id: selectedRun, action_id: actionId, grant_id: grantId, binding_digest: hash, outcome } };
}
function correlation() {
  const actionId = nativeActionId(runId, healthCall);
  return { companyId, chatId, chat: { id: chatId, config: { harness: 'omp' } }, entries: [{ role: 'assistant', parts: [part('company_os_health', healthCall)] }], allowed: [allow('company_os_health', actionId)], settled: [settle(actionId)] };
}
function readback() {
  const tools = [...REQUIRED_TOOLS, 'company_os_papercut'];
  const parts = tools.map((tool, index) => ({ ...part(tool, `part-${index}`), output: tool === 'company_os_papercut' ? JSON.stringify({ papercut: { id: papercutId } }) : undefined }));
  const allowed = tools.map((tool, index) => ({ ...allow(tool, id(20 + index)), id: id(30 + index) }));
  return { companyId, chatId, runId, chat: { id: chatId, config: { harness: 'omp' } }, entries: [{ id: id(40), role: 'assistant', parts }], run: { id: runId, company_id: companyId, task_id: taskId, status: 'running', finished_at: null, external_system: 'zeron-desktop', meta: { principal: actor } }, allowed, settled: tools.map((_, index) => ({ ...settle(id(20 + index)), id: id(50 + index) })), turns: [1, 2].map(n => ({ id: id(60 + n), event_type: 'runtime_turn_completed', event_seq: n, payload: { schema: 'hsm.company_os.turn_receipt.v1', run_id: runId, receipt_kind: 'turn_nonterminal', turn_sequence: n, outcome: 'completed', receipt: { tool_calls: ['company-os:company_os_papercut'] } } })), found: { id: papercutId, company_id: companyId, status: 'open', occurrence_count: 2 }, occurrencePage: { total: 2, occurrences: [1, 2].map(n => ({ id: id(70 + n), company_id: companyId, papercut_id: papercutId, run_id: runId, task_id: taskId, authenticated_actor: actor })) }, grantVerification: { principal: actor, report: { signature_verified: true, required_tools_present: true } } };
}
function withDirectory(work) {
  const directory = mkdtempSync(join(tmpdir(), 'native-proof-offline-'));
  try { return work(directory); } finally { rmSync(directory, { recursive: true, force: true }); }
}

test('UUIDv5 identity matches the production Python namespace convention', () => {
  const result = spawnSync('python3', ['-c', "import uuid,sys; print(uuid.uuid5(uuid.UUID(sys.argv[1]), 'hsm.native-action.v1'+chr(0)+sys.argv[2]))", runId, healthCall], { encoding: 'utf8' });
  assert.equal(result.status, 0, 'Python reference calculation must complete');
  assert.equal(nativeActionId(runId, healthCall), result.stdout.trim());
});
test('completed OMP health part correlates to exactly one successful action/run', () => {
  const report = correlateEvidence(correlation());
  assert.equal(report.status, 'correlated'); assert.equal(report.run_id, runId);
});
test('wrong native call ID cannot correlate', () => {
  const fixture = correlation(); fixture.entries[0].parts[0].id = 'another-call';
  assert.equal(correlateEvidence(fixture).reason_code, 'exact_action_match_absent');
});
test('a receipt with another run namespace cannot correlate', () => {
  const fixture = correlation(); fixture.allowed[0].payload.run_id = otherRunId;
  assert.equal(correlateEvidence(fixture).status, 'unproven');
});
test('an unsettled health action remains unproven', () => {
  const fixture = correlation(); fixture.settled = [];
  assert.equal(correlateEvidence(fixture).reason_code, 'matching_success_settlement_absent');
});
test('a failed settlement is not successful correlation evidence', () => {
  const fixture = correlation(); fixture.settled[0].payload.outcome = 'error';
  assert.equal(correlateEvidence(fixture).status, 'unproven');
});
test('ambiguous exact run matches remain unproven', () => {
  const fixture = correlation(), action = nativeActionId(otherRunId, healthCall);
  fixture.allowed.push(allow('company_os_health', action, otherRunId)); fixture.settled.push(settle(action, otherRunId));
  assert.equal(correlateEvidence(fixture).reason_code, 'ambiguous_exact_run_matches');
});
test('unsupported native harness cannot borrow the OMP correlation contract', () => {
  const fixture = correlation(); fixture.chat.config.harness = 'codex';
  assert.equal(correlateEvidence(fixture).reason_code, 'unsupported_or_unverified_harness');
});
test('incomplete governance pagination cannot establish uniqueness', () => {
  assert.equal(correlateEvidence({ ...correlation(), allowedTruncated: true }).reason_code, 'bounded_read_truncated');
});
test('refused native health part cannot establish correlation', () => {
  const fixture = correlation(); fixture.entries[0].parts[0].isError = true;
  assert.equal(correlateEvidence(fixture).reason_code, 'completed_health_tool_part_absent');
});
test('two capture proof can complete while the server run remains running', () => {
  const report = buildReadback(readback());
  assert.equal(report.two_capture_proof_ready, true); assert.equal(report.run.finished_required_for_turn_proof, false); assert.equal(report.run.status, 'running');
});
test('a single completed native capture does not satisfy two-capture evidence', () => {
  const fixture = readback(); fixture.entries[0].parts.pop();
  const report = buildReadback(fixture);
  assert.equal(report.counts.distinct_completed_native_capture_parts, 1); assert.equal(report.two_capture_proof_ready, false);
});
test('a refused second capture does not satisfy two-capture evidence', () => {
  const fixture = readback(); fixture.entries[0].parts.at(-1).isError = true;
  assert.equal(buildReadback(fixture).checks.at_least_two_completed_native_captures, false);
});
test('duplicate native capture parts are counted once', () => {
  const fixture = readback(); fixture.entries[0].parts.at(-1).id = fixture.entries[0].parts[0].id;
  assert.equal(buildReadback(fixture).counts.distinct_completed_native_capture_parts, 1);
});
test('duplicate successful action IDs cannot masquerade as two captures', () => {
  const fixture = readback(); fixture.allowed.at(-1).payload.action_id = fixture.allowed[0].payload.action_id;
  assert.equal(buildReadback(fixture).counts.distinct_successful_capture_action_ids, 1);
});
test('a failed capture action settlement is excluded from success counts', () => {
  const fixture = readback(); fixture.settled.at(-1).payload.outcome = 'error';
  assert.equal(buildReadback(fixture).checks.at_least_two_distinct_successful_capture_actions, false);
});
test('all matching occurrence actors must be bound', () => {
  const fixture = readback(); fixture.occurrencePage.occurrences[1].authenticated_actor = 'another-worker';
  const report = buildReadback(fixture);
  assert.equal(report.checks.canonical_occurrence_actor_match, true, 'old some-based diagnostic remains separate');
  assert.equal(report.checks.all_matching_run_occurrence_actors_bound, false); assert.equal(report.two_capture_proof_ready, false);
});
test('a terminal receipt cannot satisfy completed native turn evidence', () => {
  const fixture = readback(); fixture.turns[1].payload.receipt_kind = 'run_terminal';
  assert.equal(buildReadback(fixture).counts.distinct_completed_turn_receipts, 1);
  assert.equal(buildReadback(fixture).two_capture_proof_ready, false);
});
test('an unrelated MCP server cannot supply native Company OS captures', () => {
  const fixture = readback(); fixture.entries[0].parts.at(-1).call.server = 'another-server';
  assert.equal(buildReadback(fixture).counts.distinct_completed_native_capture_parts, 1);
});
test('all matching occurrence task IDs must bind the admitted run task', () => {
  const fixture = readback(); fixture.occurrencePage.occurrences[1].task_id = otherRunId;
  assert.equal(buildReadback(fixture).checks.all_matching_run_occurrence_task_links_bound, false);
});
test('an admitted run without a task accepts only absent occurrence task links', () => {
  const fixture = readback(); fixture.run.task_id = null;
  fixture.occurrencePage.occurrences[0].task_id = null;
  delete fixture.occurrencePage.occurrences[1].task_id;
  const report = buildReadback(fixture);
  assert.equal(report.two_capture_proof_ready, true);
  assert.equal(report.task_link_check.status, 'not_applicable');
  assert.equal(report.checks.all_matching_run_occurrence_task_links_bound, true);
});
test('an invented task link fails proof when the admitted run has no task', () => {
  const fixture = readback(); fixture.run.task_id = null;
  fixture.occurrencePage.occurrences[0].task_id = null;
  const report = buildReadback(fixture);
  assert.equal(report.two_capture_proof_ready, false);
  assert.equal(report.checks.all_matching_run_occurrence_task_links_bound, false);
});
test('a missing occurrence task link fails proof when the run has an admitted task', () => {
  const fixture = readback(); fixture.occurrencePage.occurrences[1].task_id = null;
  assert.equal(buildReadback(fixture).two_capture_proof_ready, false);
  assert.equal(buildReadback(fixture).checks.all_matching_run_occurrence_task_links_bound, false);
});
test('aggregate and history count must both be exactly two', () => {
  const fixture = readback(); fixture.found.occurrence_count = 3; fixture.occurrencePage.total = 3;
  assert.equal(buildReadback(fixture).checks.target_papercut_count_and_history_total_two, false);
});
test('summaries without a parseable returned Papercut ID remain unproven', () => {
  const fixture = readback(); fixture.entries[0].parts.forEach(item => { item.output = '# Papercut'; });
  assert.equal(buildReadback(fixture).checks.returned_papercut_id_match, false);
});
test('operator brief parses only its complete canonical JSON fence', () => {
  const brief = '# Papercut\nSummary {} credential_SENTINEL\n### Canonical data\n\n```json\n' + JSON.stringify({ papercut: { id: papercutId } }, null, 2) + '\n```';
  assert.deepEqual(outputPapercutIds(brief), [papercutId]);
  assert.deepEqual(outputPapercutIds('A related task UUID ' + papercutId), []);
  assert.deepEqual(outputPapercutIds('Unstructured prose ' + JSON.stringify({ papercut: { id: papercutId } })), []);
  assert.deepEqual(outputPapercutIds('```json\n' + JSON.stringify({ papercut: { id: papercutId } }) + '\n```'), []);
});
test('refused or truncated MCP envelopes do not yield successful returned IDs', () => {
  const envelope = { schema: 'hsm.company_os.result.v1', outcome: { state: 'succeeded' }, bounds: { truncated: false }, data: { papercut: { id: papercutId } } };
  assert.deepEqual(outputPapercutIds(JSON.stringify({ structuredContent: envelope })), [papercutId]);
  assert.deepEqual(outputPapercutIds(JSON.stringify({ ...envelope, outcome: { state: 'failed' } })), []);
  assert.deepEqual(outputPapercutIds(JSON.stringify({ ...envelope, bounds: { truncated: true } })), []);
});
test('only exact refs stamped on completed capture parts are fetchable', () => {
  const capture = { ...part('company_os_papercut', 'capture-part'), outputRef: `${chatId}/capture-part` };
  assert.deepEqual(trustedCaptureRefs([{ role: 'assistant', parts: [capture] }], chatId), [capture.outputRef]);
  assert.deepEqual(trustedCaptureRefs([{ role: 'assistant', parts: [{ ...capture, outputRef: `${companyId}/capture-part` }] }], chatId), []);
});
test('unsafe or symlinked private files refuse without reading their content', () => withDirectory(directory => {
  const unsafe = join(directory, 'unsafe'); writeFileSync(unsafe, 'credential_SENTINEL', { mode: 0o644 });
  assert.throws(() => privateRead(unsafe), /unsafe_private_file/);
  const link = join(directory, 'link'); symlinkSync(unsafe, link);
  assert.throws(() => privateRead(link));
}));
test('private full-output saving never replaces an existing evidence file', () => withDirectory(directory => {
  const output = join(directory, 'output'); savePrivateOutput(output, 'first');
  assert.equal(statSync(output).mode & 0o777, 0o600); assert.throws(() => savePrivateOutput(output, 'replacement')); assert.equal(readFileSync(output, 'utf8'), 'first');
}));
test('signed grant verification rejects altered payload/signature and wrong run', () => withDirectory(directory => {
  const { privateKey, publicKey } = generateKeyPairSync('ed25519');
  const claims = { schema: 'hsm.company_os.run_capability_grant.v1', company_id: companyId, run_id: runId, grant_id: grantId, task_id: taskId, principal: actor, issued_at_unix: 100, expires_at_unix: 200, delegable: false, mcp_tools: REQUIRED_TOOLS };
  const payload = Buffer.from(JSON.stringify(claims));
  const signature = sign(null, Buffer.concat([Buffer.from('hsm.company_os.run_capability_grant.v1\0'), payload]), privateKey).toString('base64url');
  const keyFile = join(directory, 'verify.pub'), grantFile = join(directory, 'grant.json');
  writeFileSync(keyFile, 'base64:' + publicKey.export({ format: 'der', type: 'spki' }).subarray(-32).toString('base64'), { mode: 0o600 });
  const envelope = { schema: 'hsm.company_os.run_grant_file.v1', company_id: companyId, run_id: runId, payload: payload.toString('base64url'), signature };
  writeFileSync(grantFile, JSON.stringify(envelope), { mode: 0o600 });
  assert.equal(verifyGrantFile(grantFile, keyFile, companyId, runId).report.signature_verified, true);
  assert.throws(() => verifyGrantFile(grantFile, keyFile, companyId, otherRunId), /grant_identity_mismatch/);
  writeFileSync(grantFile, JSON.stringify({ ...envelope, payload: Buffer.from(JSON.stringify({ ...claims, mcp_tools: [] })).toString('base64url') }));
  assert.throws(() => verifyGrantFile(grantFile, keyFile, companyId, runId), /invalid_grant_signature/);
}));
test('exact worker principal verification refuses human fallback and uses only GET', async () => {
  const directory = mkdtempSync(join(tmpdir(), 'native-proof-auth-')), prior = globalThis.fetch;
  try {
    const bindingFile = join(directory, 'worker.env'), bearerFile = join(directory, 'service.bearer');
    writeFileSync(bindingFile, `HSM_COMPANY_ID=${companyId}\nHSM_PRINCIPAL_TOKEN=fixture_TOKEN\nHSM_PRINCIPAL=${actor}\n`, { mode: 0o600 });
    writeFileSync(bearerFile, 'fixture_BEARER', { mode: 0o600 });
    globalThis.fetch = async (url, options) => { assert.equal(new URL(url).pathname.endsWith('/work-packages/principal-session'), true); assert.equal(options.method, undefined); return new Response(JSON.stringify({ company_id: companyId, principal: actor, principal_kind: 'human_membership' })); };
    await assert.rejects(new CompanyReadClient({ companyId, bindingFile, bearerFile }).verifyPrincipal(), /exact_worker_identity_refused/);
  } finally { globalThis.fetch = prior; rmSync(directory, { recursive: true, force: true }); }
});
test('native sidecar snapshot joins the external connection before resolving', async () => {
  const directory = mkdtempSync(join(tmpdir(), 'native-proof-wire-'));
  try {
    const tokenFile = join(directory, 'rpc-token'); writeFileSync(tokenFile, 'fixture_RPC_TOKEN', { mode: 0o600 });
    const moduleDirectory = join(directory, 'external/company-os-desktop/edge/node_modules/ws'); mkdirSync(moduleDirectory, { recursive: true });
    const entries = [{ role: 'assistant', parts: [{ ...part('company_os_papercut', 'capture-part'), outputRef: `${chatId}/capture-part` }] }];
    // A genuinely external seam: offline wire fixture, never a TCP connection.
    writeFileSync(join(moduleDirectory, 'index.js'), `const {EventEmitter}=require('node:events'); module.exports=class extends EventEmitter { constructor(){super();globalThis.__proofWireClosed=false;queueMicrotask(()=>this.emit('open'));} send(raw){const x=JSON.parse(raw);let item;if(x.method==='WatchChats')item=[{id:'${chatId}',config:{harness:'omp'}}];if(x.method==='WatchDocMessages')item={reset:${JSON.stringify(entries)}};if(x.method==='WatchSessions')item=[];if(x.method==='FetchToolBlob'){if(x.params.blobRef!=='${chatId}/capture-part')throw Error('forged_ref');queueMicrotask(()=>this.emit('message',Buffer.from(JSON.stringify({id:x.id,ok:{text:JSON.stringify({papercut:{id:'${papercutId}'}})}}))));return;}queueMicrotask(()=>this.emit('message',Buffer.from(JSON.stringify({id:x.id,item}))));} close(){queueMicrotask(()=>{globalThis.__proofWireClosed=true;this.emit('close');});} terminate(){this.close();}};`);
    const result = await nativeSnapshot({ chatId, repoRoot: directory, tokenFile, fetchToolOutput: true });
    assert.equal(globalThis.__proofWireClosed, true, 'snapshot must own and join its connection');
    assert.deepEqual(outputPapercutIds(result.outputs[0].text), [papercutId]);
  } finally { delete globalThis.__proofWireClosed; rmSync(directory, { recursive: true, force: true }); }
});
test('CLI fixtures are explicitly offline and cannot leak raw text or authority', () => withDirectory(directory => {
  const fixture = correlation(); fixture.schema = 'hsm.company_os.native_run_correlation_fixture.v1'; fixture.entries[0].parts[0].output = 'credential_SENTINEL';
  const file = join(directory, 'fixture.json'); writeFileSync(file, JSON.stringify(fixture), { mode: 0o600 });
  const helper = fileURLToPath(new URL('./native-run-correlate.mjs', import.meta.url));
  const result = spawnSync(process.execPath, [helper, '--company-id', companyId, '--chat-id', chatId, '--fixture-file', file], { encoding: 'utf8' });
  assert.equal(result.status, 0); assert.equal(result.stdout.includes('credential_SENTINEL'), false); assert.equal(JSON.parse(result.stdout).evidence_mode, 'offline_fixture');
  fixture.entries[0].parts[0].id = 'wrong-call'; writeFileSync(file, JSON.stringify(fixture));
  const refused = spawnSync(process.execPath, [helper, '--company-id', companyId, '--chat-id', chatId, '--fixture-file', file], { encoding: 'utf8' });
  assert.equal(refused.status, 1, 'CLI exit must be red for wrong identity');
}));
test('offline readback cannot assert a forged signature-verification flag', () => withDirectory(directory => {
  const fixture = { ...readback(), schema: 'hsm.company_os.native_papercut_readback_fixture.v1' };
  const file = join(directory, 'fixture.json'); writeFileSync(file, JSON.stringify(fixture), { mode: 0o600 });
  const helper = fileURLToPath(new URL('./native-run-readback.mjs', import.meta.url));
  const result = spawnSync(process.execPath, [helper, '--company-id', companyId, '--chat-id', chatId, '--run-id', runId, '--papercut-id', papercutId, '--fixture-file', file], { encoding: 'utf8' });
  assert.equal(result.status, 0, 'extraction completion alone is not proof');
  const report = JSON.parse(result.stdout); assert.equal(report.evidence_mode, 'offline_fixture'); assert.equal(report.checks.default_grant_not_proven, true); assert.equal(report.two_capture_proof_ready, false);
}));
