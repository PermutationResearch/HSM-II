#!/usr/bin/env node
// Private integration acceptance fixture. Never reads operating auth/configuration.
import assert from 'node:assert/strict';
import { verifyCandidatePapercut } from './candidate-papercut-check.mjs';
import { spawn, spawnSync } from 'node:child_process';
import { createHash, createPrivateKey, createPublicKey, generateKeyPairSync, randomBytes, randomUUID, sign, verify } from 'node:crypto';
import { access, mkdir, mkdtemp, realpath, writeFile } from 'node:fs/promises';
import { accessSync, constants } from 'node:fs';
import { isAbsolute, join } from 'node:path';
import { createConnection } from 'node:net';
import { setTimeout as delay } from 'node:timers/promises';

if (process.argv.includes('--plan')) {
  console.log(JSON.stringify({ schema: 'hsm.private_candidate_api_plan.v1', mutates: 'only supplied generated integration_fresh/integration_upgrade DB', stages: ['reject operating DB/API ports and non-generated lanes', 'migration-owner seed synthetic owner and Ed25519 device', 'own/join candidate binary with private HOME and generated transport/signing keys', 'signed exchange and worker principal session', 'public run admission and same-external-id signed renewal', 'Papercut task-floor positive + method/route/tool/tenant/settled refusal + signed read checks after empty health assertions', 'OpenUI compile/publish/actor draft save/read/idempotent replay', 'operational health empty metrics and coverage', 'revoked device refuses new exchange'], provider_execution: false, native_ui: false }, null, 2));
  process.exit(0);
}
process.umask(0o077);
const supplied = process.env;
const kind = supplied.HSM_INTEGRATION_DATABASE_KIND;
assert.ok(['fresh', 'upgrade'].includes(kind), 'integration framework must supply fresh|upgrade kind');
const database = `integration_${kind}`;
const laneNames = {
  HSM_COMPANY_OS_DATABASE_URL: 'company_runtime_login',
  HSM_COMPANY_OS_MIGRATION_DATABASE_URL: 'company_migration_login',
  HSM_COMPANY_OS_EXECUTOR_DATABASE_URL: 'company_executor_login',
  HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL: 'company_reconciler_login',
  HSM_COMPANY_OS_READ_ONLY_DATABASE_URL: 'company_readonly_login',
};
const urls = Object.fromEntries(Object.keys(laneNames).map(key => {
  assert.ok(supplied[key], `missing supplied lane ${key}`);
  let parsed; try { parsed = new URL(supplied[key]); } catch { throw new Error(`invalid generated lane URL ${key}`); }
  return [key, parsed];
}));
const runtimeUrl = urls.HSM_COMPANY_OS_DATABASE_URL;
for (const [name, url] of Object.entries(urls)) {
  assert.ok(['postgres:', 'postgresql:'].includes(url.protocol), `invalid protocol for ${name}`);
  assert.equal(url.hostname, '127.0.0.1', `non-loopback ${name} refused`);
  assert.ok(Number(url.port) >= 50000 && Number(url.port) < 65000, 'only generated high-port cluster accepted');
  assert.equal(url.port, runtimeUrl.port, 'lanes must share generated cluster');
  assert.equal(url.pathname, `/${database}`, 'only framework generated database accepted');
  assert.equal(decodeURIComponent(url.username), laneNames[name], `unexpected lane login ${name}`);
  assert.ok(url.password.length >= 32, 'expected generated lane password');
  assert.equal(url.search, '', 'database URL options refused');
  assert.equal(url.hash, '', 'database URL fragment refused');
}
assert.ok(supplied.DATABASE_URL === supplied.HSM_COMPANY_OS_DATABASE_URL, 'default URL must be generated runtime lane');
assert.equal(supplied.PGHOST, '127.0.0.1');
assert.equal(supplied.PGPORT, runtimeUrl.port);
assert.equal(supplied.PGDATABASE, database);
assert.equal(supplied.PGUSER, 'company_runtime_login');
assert.ok(supplied.PGPASSWORD === decodeURIComponent(runtimeUrl.password), 'libpq password must match generated runtime lane');
assert.equal(supplied.HSM_COMPANY_OS_IGNORE_ENV_FILES, '1', 'dotenv loading must be disabled');
assert.equal(supplied.HSM_COMPANY_OS_AUTO_MIGRATE, '0', 'schema must be framework-owned');
const apiPort = Number(supplied.HSM_CONSOLE_PORT);
assert.ok(Number.isInteger(apiPort) && apiPort >= 20000 && apiPort < 30000, 'generated candidate API port required');
assert.ok(![3847, 27654].includes(apiPort), 'operating API/native RPC port refused');
const origin = `http://127.0.0.1:${apiPort}`;
assert.equal(supplied.HSM_CONSOLE_URL, origin, 'candidate API URL must exactly match generated port');
const binaryInput = supplied.HSM_INTEGRATION_CONSOLE_BINARY;
assert.ok(binaryInput && isAbsolute(binaryInput), 'explicit absolute HSM_INTEGRATION_CONSOLE_BINARY required');
const binary = await realpath(binaryInput);
assert.ok(binary.startsWith('/private/tmp/') || binary.startsWith('/private/var/folders/'), 'candidate binary must live in private temporary candidate/build directory');
assert.ok(!binary.includes('/.company-os-desktop/') && !binary.includes('/Applications/'), 'operating binary refused');
await access(binary, constants.X_OK);
const fixture = await realpath(await mkdtemp('/private/tmp/zeron-private-api-01a13466-'));
const home = join(fixture, 'home'); const authHome = join(home, '.hsmii'); const workspace = join(fixture, 'workspace');
await Promise.all([mkdir(authHome, { recursive: true, mode: 0o700 }), mkdir(workspace, { mode: 0o700 })]);
const secrets = Object.values(urls).flatMap(url => [decodeURIComponent(url.password), url.href]);
const redact = value => secrets.reduce((text, secret) => text.replaceAll(secret, '<redacted>'), String(value));
const psqlExecutable = ['/opt/homebrew/opt/postgresql@16/bin/psql', '/usr/local/opt/postgresql@16/bin/psql', ...String(supplied.PATH ?? '').split(':').filter(Boolean).map(path => join(path, 'psql'))].find(path => {
  try { accessSync(path, constants.X_OK); return true; } catch { return false; }
});
assert.ok(psqlExecutable, 'PostgreSQL psql must be installed');
function sql(statement, lane = 'HSM_COMPANY_OS_MIGRATION_DATABASE_URL') {
  const url = urls[lane];
  const result = spawnSync(psqlExecutable, ['-XqAt', '-v', 'ON_ERROR_STOP=1'], {
    env: { PATH: '/usr/bin:/bin', HOME: home, PGHOST: url.hostname, PGPORT: url.port, PGDATABASE: database,
      PGUSER: decodeURIComponent(url.username), PGPASSWORD: decodeURIComponent(url.password), PGCONNECT_TIMEOUT: '5' },
    cwd: fixture, input: statement, encoding: 'utf8', timeout: 30000, maxBuffer: 1024 * 1024,
  });
  assert.equal(result.status, 0, `synthetic fixture SQL failed: ${redact(result.stderr || result.error?.message || '')}`);
  return result.stdout.trim();
}
const quote = text => `'${String(text).replaceAll("'", "''")}'`;
const identity = JSON.parse(sql("SELECT json_build_object('database',current_database(),'login',current_user,'server',host(inet_server_addr()),'port',inet_server_port());"));
assert.deepEqual(identity, { database, login: 'company_migration_login', server: '127.0.0.1', port: Number(runtimeUrl.port) });
assert.equal(sql('SET ROLE hsm_company_migration_owner; SELECT current_user;'), 'hsm_company_migration_owner');
const runtimeIdentity = JSON.parse(sql("SELECT json_build_object('database',current_database(),'login',current_user,'server',host(inet_server_addr()),'port',inet_server_port());", 'HSM_COMPANY_OS_DATABASE_URL'));
assert.deepEqual(runtimeIdentity, { ...identity, login: 'company_runtime_login' });
const companyId = randomUUID(), humanId = randomUUID(), deviceId = randomUUID(), membershipId = randomUUID(), authorizationId = randomUUID();
const device = generateKeyPairSync('ed25519');
const publicRaw = device.publicKey.export({ type: 'spki', format: 'der' }).subarray(-32);
const hash = bytes => createHash('sha256').update(bytes).digest('hex');
const approverId = randomUUID();
sql(`SET ROLE hsm_company_migration_owner; BEGIN;
INSERT INTO companies(id,slug,display_name) VALUES(${quote(companyId)},${quote(`private-api-${kind}-${companyId}`)},'Private candidate API');
INSERT INTO human_identities(id,display_name) VALUES(${quote(humanId)},'Synthetic owner');
INSERT INTO human_devices(id,human_identity_id,display_name,public_key_base64,key_thumbprint) VALUES(${quote(deviceId)},${quote(humanId)},'Synthetic device',${quote(publicRaw.toString('base64'))},${quote(hash(publicRaw))});
INSERT INTO company_human_memberships(id,company_id,human_identity_id,role,approved_by_principal_kind,approved_by_principal_id) VALUES(${quote(membershipId)},${quote(companyId)},${quote(humanId)},'owner','company_agent',${quote(approverId)});
INSERT INTO company_device_authorizations(id,company_id,membership_id,device_id,approved_by_principal_kind,approved_by_principal_id,approval_source) VALUES(${quote(authorizationId)},${quote(companyId)},${quote(membershipId)},${quote(deviceId)},'company_agent',${quote(approverId)},'owner_approval');
COMMIT;`);
const bearer = randomBytes(32).toString('hex'); const signingSeed = randomBytes(32);
secrets.push(bearer, signingSeed.toString('base64'));
const signingPrivate = createPrivateKey({ key: Buffer.concat([Buffer.from('302e020100300506032b657004220420', 'hex'), signingSeed]), format: 'der', type: 'pkcs8' });
const verifyingKey = createPublicKey(signingPrivate);
const childEnv = { PATH: '/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin', HOME: home, USER: 'integration-fixture', LOGNAME: 'integration-fixture', TMPDIR: fixture,
  APP_ENV: 'development', RUST_LOG: 'warn', HSMII_HOME: authHome, HSM_COMPANY_OS_AUTH_HOME: authHome,
  HSM_COMPANY_API_BEARER_TOKEN: bearer, HSM_RUN_CAPABILITY_SIGNING_KEY: `base64:${signingSeed.toString('base64')}`,
  HSM_COMPANY_OS_IGNORE_ENV_FILES: '1', HSM_COMPANY_OS_AUTO_MIGRATE: '0', HSM_CONSOLE_PORT: String(apiPort),
  HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS: supplied.HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS ?? '',
  DATABASE_URL: supplied.HSM_COMPANY_OS_DATABASE_URL,
};
for (const name of Object.keys(laneNames)) childEnv[name] = supplied[name];
for (const name of ['HSM_WORK_WAKE','HSM_AUTOMATION_WORKER','HSM_NATIVE_WORKER_RECLAIMER','HSM_WORKER_ENVIRONMENT_LEASE_RECONCILER','HSM_TTSR_WORKER','HSM_OAUTH_REFRESH_WORKER','HSM_DAEMON_SCHEDULER','HSM_REPLANNER','HSM_RETENTION_COLLECTOR','HSM_MEMORY_SOURCE_WATCHER','HSM_GOVERNANCE_CANARY','HSM_WAIT_POLLER','HSM_EXTERNAL_ADAPTER_RECONCILE','HSM_BEAD_CORRELATION_RECONCILE','HSM_OTEL_LEDGER_PROJECTION','HSM_LIVE_SCORING','HSM_TELEMETRY']) childEnv[name] = '0';
await new Promise((resolve, reject) => {
  const socket = createConnection({ host: '127.0.0.1', port: apiPort });
  socket.once('connect', () => { socket.destroy(); reject(new Error('candidate API port already in use; no existing service may be tested')); });
  socket.once('error', error => { socket.destroy(); if (error.code === 'ECONNREFUSED') resolve(); else reject(error); });
  socket.setTimeout(2000, () => { socket.destroy(); reject(new Error('candidate port availability check timed out')); });
});
const child = spawn(binary, ['--host', '127.0.0.1', '--port', String(apiPort), '--config', authHome], { env: childEnv, cwd: fixture, stdio: ['ignore', 'pipe', 'pipe'] });
let output = ''; let exited = false; let exit;
const joined = new Promise(resolve => {
  child.once('error', error => { exited = true; exit = { error: redact(error.message) }; resolve(exit); });
  child.once('exit', (code, signal) => { exited = true; exit = { code, signal }; resolve(exit); });
});
for (const stream of [child.stdout, child.stderr]) stream.on('data', chunk => { output = (output + redact(chunk)).slice(-1024 * 1024); });
let stopping;
async function stop() {
  if (stopping) return stopping;
  stopping = (async () => {
    if (!exited) child.kill('SIGTERM');
    await Promise.race([joined, delay(10000)]);
    if (!exited) { child.kill('SIGKILL'); await joined; }
    await writeFile(join(fixture, 'console.log'), redact(output), { mode: 0o600 });
  })();
  return stopping;
}
const signals = () => { void stop().then(() => process.exit(130)); };
process.once('SIGINT', signals); process.once('SIGTERM', signals);
const companyPath = `/api/company/companies/${companyId}`;
let credential;
async function request(path, { method = 'GET', body, headers = {}, expected = [200], principal = credential } = {}) {
  assert.ok(path.startsWith('/api/') && !path.includes('://'), 'only candidate API relative routes allowed');
  const response = await fetch(`${origin}${path}`, { method, headers: { authorization: `Bearer ${bearer}`, ...(principal ? { 'x-hsm-principal-token': principal, 'x-hsm-principal-company-id': companyId } : {}), ...(body === undefined ? {} : { 'content-type': 'application/json' }), ...headers }, ...(body === undefined ? {} : { body: typeof body === 'string' ? body : JSON.stringify(body) }), signal: AbortSignal.timeout(15000) });
  const raw = await response.text();
  assert.ok(expected.includes(response.status), `${method} ${path}: expected ${expected}, got HTTP ${response.status}: ${redact(raw).slice(0, 1000)}`);
  return raw ? JSON.parse(raw) : {};
}
function deviceHeaders(path, signingDevice = device, signingDeviceId = deviceId) {
  const timestamp = Math.floor(Date.now() / 1000); const nonce = randomUUID();
  const proof = `hsm.company_os.device_request.v1\n${signingDeviceId}\n${timestamp}\n${nonce}\nPOST\n${path}\n${hash(Buffer.alloc(0))}`;
  return { 'x-hsm-device-id': signingDeviceId, 'x-hsm-device-timestamp': String(timestamp), 'x-hsm-device-nonce': nonce, 'x-hsm-device-signature': sign(null, Buffer.from(proof), signingDevice.privateKey).toString('base64') };
}
function checkedGrant(response) {
  const grant = response.run_capability_grant;
  assert.equal(grant?.algorithm, 'ed25519');
  const bytes = Buffer.from(grant.payload, 'base64url');
  assert.ok(verify(null, Buffer.concat([Buffer.from('hsm.company_os.run_capability_grant.v1\0'), bytes]), verifyingKey, Buffer.from(grant.signature, 'base64url')), 'server signed grant must verify with generated fixture key');
  const claims = JSON.parse(bytes.toString()); assert.deepEqual(claims, grant.claims);
  assert.equal(claims.company_id, companyId); assert.equal(claims.role, 'worker');
  assert.equal(claims.delegable, false); assert.equal(claims.allow_subagents, false);
  assert.ok(claims.expires_at_unix > claims.issued_at_unix && claims.expires_at_unix - claims.issued_at_unix <= 3600);
  assert.deepEqual(claims.workspace_roots, [workspace]);
  for (const tool of ['company_os_papercut','company_os_list_papercuts','company_os_list_papercut_occurrences']) assert.ok(claims.mcp_tools.includes(tool), `missing default Papercut grant ${tool}`);
  for (const tool of ['company_os_resolve_papercut','company_os_promote_papercut']) assert.ok(!claims.mcp_tools.includes(tool), `unexpected remediation authority ${tool}`);
  return claims;
}
try {
  let ready = false;
  for (let attempt = 0; attempt < 120; attempt++) {
    if (exited) throw new Error(`candidate exited before readiness: ${JSON.stringify(exit)}: ${redact(output).slice(-3000)}`);
    try { await request('/api/health', { principal: undefined }); ready = true; break; } catch { await delay(500); }
  }
  assert.ok(ready, 'candidate failed to become ready within 60 seconds');
  const exchangePath = `${companyPath}/human-access/desktop-agent-exchange`;
  await request(exchangePath, { method: 'POST', body: '', expected: [401], principal: undefined });
  const exchanged = await request(exchangePath, { method: 'POST', body: '', headers: deviceHeaders(exchangePath), principal: undefined });
  credential = exchanged.credential; assert.ok(typeof credential === 'string' && credential.length >= 16); secrets.push(credential);
  assert.equal(exchanged.company_id, companyId); assert.equal(exchanged.role, 'worker');
  assert.deepEqual([...exchanged.scopes].sort(), ['company_os:assignments','company_os:tasks']);
  const principal = await request(`${companyPath}/work-packages/principal-session`);
  assert.equal(principal.principal_kind, 'company_agent'); assert.equal(principal.principal_id, exchanged.agent_id); assert.equal(principal.principal, exchanged.principal); assert.equal(principal.role, 'worker');
  const externalId = `zeron-desktop:${randomUUID()}`; const model = 'openai-codex/gpt-5.6-sol';
  const binding = { schema: 'hsm.company_os.host_model_binding.v1', provider: 'omp', model, source: 'zeron_selected', attestation: { authority: 'zeron', reference: externalId }, fallback_policy: 'deny', requested_model: model, effective_model: model };
  const admitted = await request(`${companyPath}/agent-runs`, { method: 'POST', expected: [201], body: { external_run_id: externalId, external_system: 'zeron-desktop', summary: 'Synthetic private candidate admission; no provider launch', meta: { execution_mode: 'worker', execution_backend: 'company_os_provider_broker', runtime_surface: 'zeron_desktop', provider: 'omp', model, host_model_binding: binding, principal: principal.principal, scope: exchanged.scopes.join(','), requested_workspace_roots: [workspace], request_allow_subagents: false, request_desktop_control: false } } });
  const first = checkedGrant(admitted); assert.equal(first.run_id, admitted.run.id);
  const renewed = await request(`${companyPath}/agent-runs`, { method: 'POST', body: { external_run_id: externalId, external_system: 'zeron-desktop' } });
  assert.equal(renewed.idempotent, true); assert.equal(renewed.run.id, admitted.run.id);
  const second = checkedGrant(renewed); assert.notEqual(first.grant_id, second.grant_id);
  const stableClaims = claims => Object.fromEntries(Object.entries(claims).filter(([key]) => !['grant_id','issued_at_unix','expires_at_unix'].includes(key)));
  assert.deepEqual(stableClaims(second), stableClaims(first), 'renewal must retain exact admitted authority ceilings');
  const openuiPath = `${companyPath}/openui`;
  const source = 'root = Stack([Text("PRIVATE_CANDIDATE_OPENUI"), Form("contact", "Contact", [{name:"email",label:"Email",type:"text",required:true}], "Review")]);';
  const compiled = await request(openuiPath, { method: 'POST', body: { operation: 'compile', source } });
  assert.equal(compiled.document.root.props.children[0].props.text, 'PRIVATE_CANDIDATE_OPENUI');
  const publishBody = { operation: 'publish', source, state: {}, title: 'Private candidate form', runId: admitted.run.id, idempotencyKey: 'private-openui-publish' };
  const published = await request(openuiPath, { method: 'POST', body: publishBody });
  assert.equal(published.companyId, companyId); assert.equal(published.revision, 1); assert.equal(published.owner, principal.principal);
  const replayPublished = await request(openuiPath, { method: 'POST', body: publishBody }); assert.equal(replayPublished.id, published.id);
  const values = { email: 'fixture@example.invalid' };
  const saveBody = { operation: 'save', surfaceId: published.id, formId: 'contact', values, expectedRevision: 1, idempotencyKey: 'private-openui-save' };
  const saved = await request(openuiPath, { method: 'POST', body: saveBody }); assert.equal(saved.revision, 2);
  const savedAgain = await request(openuiPath, { method: 'POST', body: saveBody }); assert.equal(savedAgain.replayed, true); assert.equal(savedAgain.revision, 2);
  const read = await request(openuiPath, { method: 'POST', body: { operation: 'read', surfaceId: published.id } });
  assert.deepEqual(read.state.contact, values); assert.equal(read.surface.revision, 2);
  const input = await request(`${companyPath}/surfaces/${published.id}/input-state`);
  assert.equal(input.state['form-contact'], JSON.stringify(values)); assert.equal(input.revision, 2);
  const otherDeviceId = randomUUID(); const otherAuthorizationId = randomUUID(); const otherDevice = generateKeyPairSync('ed25519');
  const otherPublicRaw = otherDevice.publicKey.export({ type: 'spki', format: 'der' }).subarray(-32);
  sql(`SET ROLE hsm_company_migration_owner; BEGIN;
INSERT INTO human_devices(id,human_identity_id,display_name,public_key_base64,key_thumbprint) VALUES(${quote(otherDeviceId)},${quote(humanId)},'Second synthetic device',${quote(otherPublicRaw.toString('base64'))},${quote(hash(otherPublicRaw))});
INSERT INTO company_device_authorizations(id,company_id,membership_id,device_id,approved_by_principal_kind,approved_by_principal_id,approval_source) VALUES(${quote(otherAuthorizationId)},${quote(companyId)},${quote(membershipId)},${quote(otherDeviceId)},'company_agent',${quote(approverId)},'owner_approval'); COMMIT;`);
  const other = await request(exchangePath, { method: 'POST', body: '', headers: deviceHeaders(exchangePath, otherDevice, otherDeviceId), principal: undefined });
  assert.ok(other.agent_id !== exchanged.agent_id, 'different authorized device receives separate worker'); secrets.push(other.credential);
  const otherInput = await request(`${companyPath}/surfaces/${published.id}/input-state`, { principal: other.credential });
  assert.deepEqual(otherInput.state, {}, 'another actor must not receive the first actor draft'); assert.equal(otherInput.revision, 2);
  const health = await request(`${companyPath}/operational-health?window=24h`);
  assert.equal(health.schema, 'hsm.company_os.operational_health.v1'); assert.equal(health.company_id, companyId);
  assert.equal(health.tool_search.status, 'insufficient_data'); assert.equal(health.tool_search.coverage, 'code_mode'); assert.equal(health.tool_search.executed_tool_calls, 0); assert.equal(health.tool_search.searches_per_tool_call, null);
  assert.equal(health.added_latency.status, 'insufficient_data'); assert.equal(health.added_latency.samples, 0); assert.equal(health.added_latency.median_ms, null);
  for (const lane of ['third_party','mcp_server']) { assert.equal(health.oauth[lane].status, 'insufficient_data'); assert.equal(health.oauth[lane].success_rate, null); }
  assert.deepEqual(health.oauth.recent_attempts, []); assert.deepEqual(health.tool_search.evidence, []);
  const counts = JSON.parse(sql(`SET ROLE hsm_company_migration_owner; SELECT company_set_tenant_context(${quote(companyId)}); SELECT json_build_object('runs',(SELECT count(*) FROM agent_runs WHERE company_id=${quote(companyId)}),'grants',(SELECT count(*) FROM governance_events WHERE company_id=${quote(companyId)} AND action='run_capability_grant_issued'),'admissions',(SELECT count(*) FROM governance_events WHERE company_id=${quote(companyId)} AND action='agent_run_created'));`).split('\n').at(-1));
  assert.deepEqual(counts, { runs: 1, grants: 2, admissions: 1 });
  // A distinct real tenant is generated only after empty health/count checks.
  // No authority is minted for it; the signed first-company grant must refuse it.
  const otherCompanyId = randomUUID();
  sql(`SET ROLE hsm_company_migration_owner; INSERT INTO companies(id,slug,display_name)
VALUES(${quote(otherCompanyId)},${quote(`private-negative-${kind}-${otherCompanyId}`)},'Private negative tenant');`);
  const papercut = await verifyCandidatePapercut({ request, apiBase: origin, databaseKind: database,
    companyId, otherCompanyId, runId: admitted.run.id, principal: principal.principal, grant: renewed.run_capability_grant });
  sql(`BEGIN; SET LOCAL ROLE hsm_company_migration_owner;
SELECT company_set_tenant_context(${quote(companyId)});
UPDATE company_device_authorizations SET status='revoked',revoked_at=clock_timestamp(),revocation_reason='Synthetic integration refusal' WHERE id=${quote(authorizationId)}; COMMIT;`);
  await request(exchangePath, { method: 'POST', body: '', headers: deviceHeaders(exchangePath), expected: [403], principal: undefined });
  const report = { schema: 'hsm.private_candidate_api_verification.v1', status: 'passed', database_kind: kind, database, company_id: companyId, fixture, passed: ['signed owner-device exchange','exact tasks+assignments worker scopes','company_agent worker discovery','signed public run admission','same-run exact-ceiling grant renewal','default Papercut capture/read grants without remediation','OpenUI compile and durable publish replay','actor input save/read/idempotent replay and second-device isolation','operational health truthful empty metrics and provenance','one admission with two signed grants','signed Papercut capture settlement/readback and method/route/tool/tenant/settled refusals + signed task/Papercut reads','revoked device refused'], provider_execution: false, native_ui: false, production_promoted: false, papercut };
  await writeFile(join(fixture, 'verification.json'), JSON.stringify(report, null, 2) + '\n', { mode: 0o600 });
  console.log(JSON.stringify(report, null, 2));
} catch (error) {
  console.error(redact(error.stack ?? error.message)); process.exitCode = 1;
} finally {
  process.removeListener('SIGINT', signals); process.removeListener('SIGTERM', signals);
  await stop();
  console.error(`private candidate console joined; diagnostics: ${fixture}`);
}
