#!/usr/bin/env node
// Default is read-only status. --execute requires an explicit host lane/model;
// these identify admission authority, never a claim that a model produced input.
import { constants } from 'node:fs';
import { open, lstat, mkdtemp, writeFile } from 'node:fs/promises';
import { homedir, tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { randomUUID } from 'node:crypto';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const origin = 'http://127.0.0.1:3847';
const target = 'com.apple.TextEdit';
const args = process.argv.slice(2);
const execute = args.includes('--execute');
const receiptOnly = args.includes('--receipt-only');
const uuid = value => typeof value === 'string' && /^[\da-f]{8}-[\da-f]{4}-[\da-f]{4}-[\da-f]{4}-[\da-f]{12}$/i.test(value);
function requireThat(condition, message) { if (!condition) throw new Error(message); }
function option(name) {
  const index = args.indexOf(name);
  return index < 0 ? undefined : args[index + 1];
}
function envFields(text) {
  return Object.fromEntries(text.split('\n').filter(line => line.includes('=')).map(line => {
    const index = line.indexOf('=');
    return [line.slice(0, index), line.slice(index + 1)];
  }));
}
async function privateText(path) {
  const file = await open(path, constants.O_RDONLY | constants.O_NOFOLLOW);
  try {
    const stat = await file.stat();
    requireThat(stat.isFile() && (stat.mode & 0o777) === 0o600 && stat.uid === process.geteuid(),
      'Credential must be a regular, owner-held mode-600 file');
    requireThat(stat.size < 65536, 'Credential file exceeds expected size');
    return await file.readFile('utf8');
  } finally { await file.close(); }
}
async function credentials() {
  const authRoot = process.env.HSM_COMPANY_OS_AUTH_HOME || join(homedir(), '.hsmii');
  let path = process.env.HSM_COMPANY_OS_BINDING_FILE;
  if (!path) {
    const activePath = join(authRoot, 'company-os-active-company.env');
    const exists = await lstat(activePath).then(() => true, error => {
      if (error.code === 'ENOENT') return false;
      throw error;
    });
    if (exists) {
      const active = envFields(await privateText(activePath));
      requireThat(active.HSM_ACTIVE_COMPANY_SCHEMA === 'hsm.company_os.active_company.v1'
        && uuid(active.HSM_COMPANY_ID), 'Active company selection is invalid');
      path = join(authRoot, 'company-os-tenants', `${active.HSM_COMPANY_ID}.env`);
    } else path = process.env.HSM_BR_BV_BINDING_FILE || join(root, '.env.br-bv.local');
  }
  const binding = envFields(await privateText(path));
  const bearerRoot = process.env.HSM_COMPANY_OS_AUTH_HOME || process.env.HSMII_HOME || join(homedir(), '.hsmii');
  const bearer = (await privateText(process.env.HSM_COMPANY_API_BEARER_FILE || join(bearerRoot, 'company-os-api.bearer'))).split('\n')[0];
  requireThat(uuid(binding.HSM_COMPANY_ID) && binding.HSM_PRINCIPAL_TOKEN && bearer,
    'Company credentials are incomplete');
  return { companyId: binding.HSM_COMPANY_ID, headers: {
    authorization: `Bearer ${bearer}`,
    'x-hsm-principal-token': binding.HSM_PRINCIPAL_TOKEN,
    'x-hsm-principal-company-id': binding.HSM_COMPANY_ID,
  } };
}
async function request(path, headers, method = 'GET', body) {
  const response = await fetch(origin + path, {
    method, headers: { ...headers, accept: 'application/json', 'content-type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
    redirect: 'error', signal: AbortSignal.timeout(30000),
  });
  const chunks = []; let size = 0;
  for await (const chunk of response.body || []) {
    size += chunk.length;
    requireThat(size <= 1024 * 1024, 'API response exceeds 1 MiB');
    chunks.push(chunk);
  }
  const value = JSON.parse(Buffer.concat(chunks).toString('utf8') || '{}');
  // Avoid copying server bodies, credentials, or document contents to logs.
  requireThat(response.ok, `API ${method} ${path} returned HTTP ${response.status}`);
  return value;
}
function textArea(observation, expected, focused = false) {
  const content = observation?.display?.content;
  requireThat(content?.target_bundle_id === target && Number.isInteger(content.window_id),
    'Observation is not a bound TextEdit window');
  requireThat(Array.isArray(content.tree) && content.tree.length < 200, 'AX tree is missing or truncated');
  const areas = content.tree.filter(node => node.role === 'AXTextArea');
  requireThat(areas.length === 1 && areas[0].enabled === true && areas[0].value === expected,
    'TextEdit must have exactly one enabled text area with the expected exact content');
  requireThat(!focused || areas[0].focused === true, 'TextEdit text area is not focused');
  requireThat(!content.tree.some(node => ['AXSheet', 'AXDialog'].includes(node.role)),
    'A TextEdit dialog is present');
  return content;
}

async function main() {
  if (args.includes('--help')) {
    console.log('Usage: node scripts/company-os-desktop-live-smoke.mjs [--status | --receipt-only --provider <selected-lane> --model <selected-model> | --execute --provider <selected-lane> --model <selected-model>]\nReceipt-only mode verifies authenticated desktop admission and durable run settlement. Open a new empty TextEdit document for --execute. No model is invoked.');
    return;
  }
  requireThat(!(execute && receiptOnly), 'Choose either --execute or --receipt-only');
  const accepted = new Set(['--execute', '--receipt-only', '--status', '--provider', '--model']);
  for (let index = 0; index < args.length; index++) {
    requireThat(accepted.has(args[index]), 'Unknown smoke option');
    if (['--provider', '--model'].includes(args[index])) {
      requireThat(args[index + 1] && !args[index + 1].startsWith('--'), 'Option requires a value');
      index++;
    }
  }
  const { companyId, headers } = await credentials();
  const base = `/api/company/companies/${companyId}`;
  const session = await request(`${base}/work-packages/principal-session`, headers);
  requireThat(session.company_id === companyId && session.principal && session.role, 'Principal session is invalid');
  const status = await request(`${base}/desktop/local-status`, headers);
  requireThat(status.schema === 'hsm.company_os.desktop_local_status.v1' && status.company_id === companyId,
    'Local desktop status identity mismatch');
  const ready = status.configured === true && status.authorized_for_principal === true
    && status.adapter?.status === 'healthy' && status.stopped === false
    && status.native?.permissions?.accessibility === true && status.native?.permissions?.screen_recording === true
    && status.allowed_bundle_ids?.includes(target);
  console.log(JSON.stringify({ configured: status.configured, authorized: status.authorized_for_principal,
    permissions: status.native?.permissions, stopped: status.stopped, ready,
    mode: execute ? 'execute' : receiptOnly ? 'receipt-only' : 'status' }));
  if (!execute && !receiptOnly) return;
  if (execute) {
    requireThat(ready, 'Desktop not ready; no task or run created. Grant macOS permissions and check local operator configuration');
    requireThat(status.native.apps?.filter(app => app.bundle_id === target).length === 1,
      'Open TextEdit with a new empty document before execution');
  }
  const provider = option('--provider'); const model = option('--model');
  requireThat(['claude-code', 'codex', 'pi', 'omp', 'openrouter'].includes(provider)
    && typeof model === 'string' && /^[\w./:@+-]{1,256}$/.test(model),
    'Execution requires the actual selected host --provider and --model');
  const proofId = randomUUID();
  const proofPath = join(await mkdtemp(join(tmpdir(), 'company-os-desktop-proof-')), 'proof.json');
  const proof = { schema: 'hsm.company_os.desktop_live_smoke.v1', proof_id: proofId,
    product: 'Company OS Desktop', harness: 'company_os', governance_authority: 'company_os',
    evidence_kind: 'governed_http_api_smoke', model_invoked: false, target_bundle_id: target,
    started_at: new Date().toISOString(), actions: [] };
  const save = () => writeFile(proofPath, JSON.stringify(proof, null, 2) + '\n', { mode: 0o600 });
  await save();
  console.log(`Proof artifact: ${proofPath}`);
  let run; let failure;
  const externalRunId = `zeron-desktop:api-smoke:${proofId}`;
  const binding = { schema: 'hsm.company_os.host_model_binding.v1', provider, model,
    source: 'zeron_selected', attestation: { authority: 'zeron', reference: externalRunId },
    fallback_policy: 'deny', requested_model: model, effective_model: model };
  try {
    const created = await request(`${base}/tasks`, headers, 'POST', {
      title: receiptOnly ? 'Company OS Desktop governed receipt smoke' : 'Governed TextEdit computer-control API smoke', actor: session.principal,
      specification: receiptOnly
        ? 'Verify Company OS Desktop authenticated admission, immutable host-model binding, durable lifecycle settlement, and replay verification without invoking a model.'
        : 'Attended API smoke only; no model invocation. Verify one unique sentence in a new empty TextEdit document and durable action receipts.',
      source: 'desktop-api-smoke', source_ref: proofId, tags: ['desktop-api-smoke'],
    });
    requireThat(uuid(created.task?.id), 'Task API did not return a server-owned task ID');
    proof.task_id = created.task.id; await save();
    const admission = await request(`${base}/agent-runs`, headers, 'POST', {
      external_run_id: externalRunId, external_system: 'zeron-desktop', task_id: proof.task_id,
      summary: 'Direct governed API smoke; no provider output or model invocation',
      meta: { execution_mode: 'worker', execution_backend: 'governed_http_api_smoke', runtime_surface: 'zeron_desktop',
        provider, model, harness: 'company_os', governance_authority: 'company_os',
        host_model_binding: binding, principal: session.principal, scope: 'company_os:tasks',
        requested_workspace_roots: [root], request_allow_subagents: false, request_desktop_control: execute,
        evidence_kind: 'governed_http_api_smoke', model_invoked: false },
    });
    run = admission.run;
    requireThat(uuid(run?.id), 'Admission did not return a server-owned run ID');
    proof.run_id = run.id; await save();
    requireThat(run.meta?.task_lifecycle_authority === 'none'
      && run.meta?.result_classification === 'observational_nonterminal', 'Run is not safely settleable through observational PATCH');
    const signed = admission.run_capability_grant;
    if (receiptOnly) {
      requireThat(signed?.payload && signed?.signature, 'Receipt-only admission did not return its signed desktop grant');
      const claims = JSON.parse(Buffer.from(signed.payload, 'base64url').toString('utf8'));
      requireThat(claims.company_id === companyId && claims.principal === session.principal
        && claims.run_id === run.id && claims.task_id === proof.task_id && claims.provider === provider
        && claims.model === model, 'Receipt-only signed grant does not match the admitted run');
      proof.capability_grant_verified = true;
      const health = await request('/api/company/health', headers);
      requireThat(health.service === 'company-os' && health.postgres_ok === true
        && health.worker_supervision?.healthy === true, 'Company OS health evidence is incomplete');
      proof.actions.push({ operation: 'company_os_health', service: health.service,
        postgres_ok: health.postgres_ok, worker_supervision: health.worker_supervision.status });
      await save();
    } else {
      requireThat(signed?.payload && signed?.signature, 'Admission did not return a signed grant');
    }
    if (!receiptOnly) {
    const claims = JSON.parse(Buffer.from(signed.payload, 'base64url').toString('utf8'));
    requireThat(claims.company_id === companyId && claims.principal === session.principal
      && claims.run_id === run.id && claims.task_id === proof.task_id && claims.provider === provider && claims.model === model
      && claims.allow_subagents === false && claims.native_tools?.includes('desktop_control')
      && ['company_os_desktop_observe', 'company_os_desktop_computer'].every(tool => claims.mcp_tools?.includes(tool)),
      'Signed grant does not match the requested desktop authority');
    // Every desktop endpoint verifies the original signature server-side. Never reconstruct claims.
    const desktopHeaders = { ...headers, 'x-hsm-run-capability-grant': signed.payload,
      'x-hsm-run-capability-signature': signed.signature, 'x-hsm-desktop-adapter-id': status.adapter.adapter_id,
      'x-hsm-desktop-adapter-generation': String(status.adapter.generation) };
    const desktopPath = `${base}/agent-runs/${run.id}/desktop-control`;
    const observe = () => request(`${desktopPath}/observe`, desktopHeaders, 'POST', {
      schema: 'hsm.company_os.desktop_observe.v1', idempotency_key: `smoke:${randomUUID()}`, target_bundle_id: target });
    const computer = async (observation, operation, fields) => {
      const result = await request(`${desktopPath}/computer`, desktopHeaders, 'POST', {
        schema: 'hsm.company_os.desktop_computer.v1', idempotency_key: `smoke:${randomUUID()}`,
        operation, frame_id: observation.frame_id, snapshot_id: observation.snapshot_id, ...fields });
      proof.actions.push({ operation, action_id: result.action_id, receipt_id: result.receipt_id,
        state: result.state, settlement: result.settlement });
      await save();
      requireThat(result.state === 'settled' && uuid(result.receipt_id), 'Action did not settle with a receipt; never automatically retry');
      return result;
    };
    let observation = await observe();
    const initial = textArea(observation, '');
    proof.window_id = initial.window_id;
    await computer(observation, 'focus_node', { node_ref: 'root' });
    observation = await observe();
    const focused = textArea(observation, '', true);
    requireThat(focused.window_id === initial.window_id && focused.pid === initial.pid, 'TextEdit target changed');
    const sentence = `Company OS governed desktop proof ${proofId}.`;
    const result = await computer(observation, 'type_text', { text: sentence });
    const final = textArea(result, sentence, true);
    requireThat(final.window_id === initial.window_id && final.pid === initial.pid, 'Post-input target changed');
    proof.text_verified = true;
    proof.proof_sentence = sentence;
    }
  } catch (error) {
    failure = error;
    proof.failure = error.message;
  } finally {
    if (run?.id && run.meta?.task_lifecycle_authority === 'none'
      && run.meta?.result_classification === 'observational_nonterminal') {
      try {
        const terminal = failure ? 'error' : 'success';
        const settled = await request(`${base}/agent-runs/${run.id}`, headers, 'PATCH', {
          status: terminal, expected_status: 'running', finished_at: true,
          summary: failure ? 'API smoke did not complete; inspect proof artifact, do not retry input automatically'
            : receiptOnly ? 'Company OS Desktop admission and health were verified and durably settled; no model invoked'
              : 'Governed API smoke verified TextEdit content and desktop receipts; no model invoked',
          meta: { evidence_kind: 'governed_http_api_smoke', model_invoked: false, proof_id: proofId },
        });
        requireThat(settled.run?.status === terminal, 'Terminal API did not confirm requested run status');
        proof.run_status = terminal;
      } catch (error) { proof.settlement_failure = error.message; failure ||= error; }
    }
    proof.finished_at = new Date().toISOString();
    await save();
  }
  if (failure) throw failure;
  console.log(`${receiptOnly ? 'Verified Company OS Desktop admission and settled run' : 'Verified TextEdit input and settled run'}. Evidence: ${proofPath}`);
}
main().catch(error => { console.error(error.message); process.exitCode = 1; });
