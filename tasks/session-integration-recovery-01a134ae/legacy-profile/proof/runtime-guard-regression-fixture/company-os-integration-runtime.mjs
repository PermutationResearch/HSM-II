#!/usr/bin/env node
// Private full-stack acceptance: normal operator/device auth, durable tasks and restart.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { createHash, createPrivateKey, createPublicKey, randomBytes, randomUUID, sign, verify } from 'node:crypto';
import { existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join, resolve } from 'node:path';
import { verifyCandidatePapercut } from './company-os-integration-papercut.mjs';
import { verifyBoundRefusals } from './company-os-integration-refusals.mjs';
import { verifyOneShotHttp } from './company-os-integration-one-shot.mjs';
import { verifyAuthoritySql } from './company-os-integration-human-authority.mjs';

const args = new Map();
for (let i = 2; i < process.argv.length; i += 2) {
  const key = process.argv[i];
  assert(['--binary', '--console-dir', '--chrome', '--evidence-dir'].includes(key)
    && process.argv[i + 1] && !args.has(key), 'explicit binary and Console paths are required');
  args.set(key, process.argv[i + 1]);
}
const lanes = {
  HSM_COMPANY_OS_DATABASE_URL: 'company_runtime_login',
  HSM_COMPANY_OS_MIGRATION_DATABASE_URL: 'company_migration_login',
  HSM_COMPANY_OS_EXECUTOR_DATABASE_URL: 'company_executor_login',
  HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL: 'company_reconciler_login',
  HSM_COMPANY_OS_READ_ONLY_DATABASE_URL: 'company_readonly_login',
};
const secrets = [];
const redact = text => secrets.reduce((value, secret) => value.replaceAll(secret, '<redacted>'), String(text));
const children = new Set();
let browser;
let work;
let evidence;
let activePage;
let receipt;
const cleanupFailures = [];
const cleanupOutcomes = [];
let log = '';
const abort = new AbortController();
const interrupt = () => abort.abort(new Error('private acceptance interrupted'));
process.once('SIGINT', interrupt);
process.once('SIGTERM', interrupt);
const delay = ms => new Promise(resolveDelay => setTimeout(resolveDelay, ms));

function workflowEnvironment() {
  assert(process.env.HSM_COMPANY_OS_IGNORE_ENV_FILES === '1'
    && process.env.HSM_COMPANY_OS_AUTO_MIGRATE === '0', 'private workflow flags are required');
  const selectedProfile = process.env.HSM_COMPANY_OS_MIGRATION_PROFILE;
  const legacyFixture = selectedProfile === 'legacy493-v1';
  assert(selectedProfile === undefined || selectedProfile === 'canonical'
    || (legacyFixture && process.env.HSM_LEGACY_REHEARSAL_OWNED === 'generated_cluster'),
  'legacy profile requires the owned generated fixture');
  if (legacyFixture) assert(/^\/private\/tmp\/cos-legacy493-pg-[A-Za-z0-9]+\/socket$/.test(process.env.HSM_INTEGRATION_FIXTURE_PG_SOCKET ?? ''),
    'legacy profile requires its generated fixture socket');
  const kind = process.env.HSM_INTEGRATION_DATABASE_KIND;
  assert(['fresh', 'upgrade'].includes(kind), 'private workflow database kind is required');
  const parsed = {};
  for (const [key, user] of Object.entries(lanes)) {
    let url;
    try { url = new URL(process.env[key]); } catch { throw new Error('private workflow database URLs are required'); }
    assert(['postgres:', 'postgresql:'].includes(url.protocol)
      && url.hostname === '127.0.0.1' && Number(url.port) >= 50000 && Number(url.port) <= 65000
      && url.pathname === `/integration_${kind}` && url.username === user
      && /^[a-f0-9]{48}$/.test(url.password) && !url.search && !url.hash,
    'private workflow database URLs are required');
    parsed[key] = url;
    secrets.push(url.password, url.href);
  }
  const target = parsed.HSM_COMPANY_OS_DATABASE_URL;
  for (const url of Object.values(parsed)) assert(url.host === target.host, 'database lanes must share the private cluster');
  function address(key, low, high) {
    const url = new URL(process.env[key]);
    assert(url.protocol === 'http:' && url.hostname === '127.0.0.1'
      && Number(url.port) >= low && Number(url.port) < high
      && url.pathname === '/' && !url.search && !url.hash && !url.username,
    'private workflow HTTP addresses are required');
    return url.origin;
  }
  return { parsed, kind, legacyFixture, api: address('HSM_CONSOLE_URL', 20000, 30000),
    ui: address('HSM_COMPANY_CONSOLE_URL', 30000, 40000) };
}

function command(executable, argv, env, input) {
  const result = spawnSync(executable, argv, { env, input, encoding: 'utf8', timeout: 30000, maxBuffer: 2 * 1024 * 1024 });
  if (result.error || result.status !== 0) throw new Error(`owned command failed (${result.status}): ${redact(result.stderr ?? result.error?.message)}`);
  return result.stdout;
}

function start(executable, argv, cwd, env) {
  const child = spawn(executable, argv, { cwd, env, stdio: ['ignore', 'pipe', 'pipe'] });
  child.done = new Promise(resolveDone => {
    child.once('error', error => { child.startError = error.message; resolveDone({ error: error.message }); });
    child.once('close', (code, signal) => resolveDone({ code, signal }));
  });
  child.stdout.on('data', chunk => { log = (log + redact(chunk)).slice(-256000); });
  child.stderr.on('data', chunk => { log = (log + redact(chunk)).slice(-256000); });
  children.add(child);
  return child;
}

async function stop(child) {
  if (!children.has(child)) return;
  const requestedTermination = child.exitCode === null && child.signalCode === null && child.kill('SIGTERM');
  let outcome = await Promise.race([child.done, delay(15000).then(() => null)]);
  if (!outcome) { child.kill('SIGKILL'); outcome = await child.done; }
  children.delete(child);
  cleanupOutcomes.push({ service: child.spawnfile, pid: child.pid, requested_termination: Boolean(requestedTermination), ...outcome });
  assert(!outcome.error && (outcome.code === 0 || (requestedTermination && (outcome.signal === 'SIGTERM' || outcome.code === 143))), `owned service failed to stop cleanly: ${JSON.stringify(outcome)}`);
}

async function ready(url, child, verify) {
  const deadline = Date.now() + 120000;
  while (Date.now() < deadline) {
    abort.signal.throwIfAborted();
    assert(!child.startError && child.exitCode === null && child.signalCode === null, 'owned service exited before readiness');
    try {
      const response = await fetch(url, { signal: AbortSignal.any([abort.signal, AbortSignal.timeout(2000)]) });
      if (response.ok && await verify(response)) return;
    } catch { abort.signal.throwIfAborted(); }
    await delay(200);
  }
  throw new Error('owned service did not become ready');
}

function deviceHeaders(identity, path, bearer) {
  const timestamp = String(Math.floor(Date.now() / 1000));
  const nonce = randomUUID();
  const canonical = ['hsm.company_os.device_request.v1', identity.deviceId, timestamp, nonce,
    'POST', path, createHash('sha256').update('').digest('hex')].join('\n');
  const signature = sign(null, Buffer.from(canonical), {
    key: Buffer.from(identity.privateKeyPkcs8Base64, 'base64'), format: 'der', type: 'pkcs8',
  }).toString('base64');
  return { authorization: `Bearer ${bearer}`, 'x-hsm-device-id': identity.deviceId,
    'x-hsm-device-timestamp': timestamp, 'x-hsm-device-nonce': nonce, 'x-hsm-device-signature': signature };
}

async function main() {
  const workflow = workflowEnvironment();
  const binary = resolve(args.get('--binary') ?? 'missing-binary');
  const consoleDir = resolve(args.get('--console-dir') ?? 'missing-console');
  assert(existsSync(binary) && existsSync(join(consoleDir, '.next', 'BUILD_ID')), 'built binary and production Console are required');
  for (const name of ['.env', '.env.local', '.env.production', '.env.production.local'])
    assert(!existsSync(join(consoleDir, name)), 'production Console dotenv files must be absent from the private candidate');
  assert(process.platform === 'darwin', 'this production device acceptance requires an isolated macOS Keychain');
  const require = createRequire(join(consoleDir, 'package.json'));
  const { chromium } = require('playwright');
  const next = require.resolve('next/dist/bin/next');
  const chrome = args.get('--chrome') ?? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
  assert(existsSync(chrome), 'an explicit installed browser is required for rendered acceptance');
  work = mkdtempSync('/private/tmp/cos-integration-runtime-');
  evidence = resolve(args.get('--evidence-dir') ?? join(process.cwd(), '.git', 'integration-runtime-evidence', workflow.kind));
  mkdirSync(evidence, { recursive: true, mode: 0o700 });
  const secret = (encoding = 'hex') => { const value = randomBytes(32).toString(encoding); secrets.push(value); return value; };
  const bearer = secret();
  const operator = secret();
  const keychainPassword = secret();
  const runSigningSeed = randomBytes(32);
  secrets.push(runSigningSeed.toString('base64'));
  const runSigningKey = createPrivateKey({ key: Buffer.concat([
    Buffer.from('302e020100300506032b657004220420', 'hex'), runSigningSeed,
  ]), format: 'der', type: 'pkcs8' });
  const runVerifyingKey = createPublicKey(runSigningKey);
  const keychain = join(work, 'device.keychain-db');
  const env = { PATH: process.env.PATH, HOME: join(work, 'home'), TMPDIR: work,
    LANG: 'en_US.UTF-8', APP_ENV: 'development', NODE_ENV: 'production', NEXT_TELEMETRY_DISABLED: '1',
    HSMII_HOME: join(work, 'hsmii'), HSM_COMPANY_OS_AUTH_HOME: join(work, 'auth'),
    HSM_DEVICE_KEYCHAIN_PATH: keychain, HSM_DEVICE_KEYCHAIN_REQUIRED: '1',
    HSM_COMPANY_API_BEARER_TOKEN: bearer, OPERATOR_SECRET: operator,
    HSM_RUN_CAPABILITY_SIGNING_KEY: `base64:${runSigningSeed.toString('base64')}`,
    HSM_COMPANY_CREDENTIALS_KEY: `base64:${secret('base64')}`, HSM_COMPANY_CREDENTIALS_KEY_ID: 'private-integration',
    HSM_COMPANY_OS_COMPANION: '1', HSM_COMPANY_OS_IGNORE_ENV_FILES: '1', HSM_COMPANY_OS_AUTO_MIGRATE: '0',
    HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS: process.env.HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS,
    HSM_CONSOLE_URL: workflow.api, HSM_COMPANY_CONSOLE_URL: workflow.ui, RUST_LOG: 'warn' };
  if (workflow.legacyFixture) env.HSM_COMPANY_OS_MIGRATION_PROFILE = 'legacy493-v1';
  for (const key of Object.keys(lanes)) env[key] = process.env[key];
  for (const path of [env.HOME, env.HSMII_HOME, env.HSM_COMPANY_OS_AUTH_HOME]) mkdirSync(path, { mode: 0o700 });
  // These commands name only the owned keychain; never change default/search-list settings.
  command('/usr/bin/security', ['create-keychain', '-p', keychainPassword, keychain], env);
  command('/usr/bin/security', ['unlock-keychain', '-p', keychainPassword, keychain], env);
  const pg = workflow.parsed.HSM_COMPANY_OS_MIGRATION_DATABASE_URL;
  const pgEnv = { ...env, PGHOST: pg.hostname, PGPORT: pg.port, PGUSER: pg.username,
    PGDATABASE: pg.pathname.slice(1), PGPASSWORD: pg.password, PGCONNECT_TIMEOUT: '5' };
  const sql = input => command('psql', ['-X', '-qAt', '-v', 'ON_ERROR_STOP=1'], pgEnv, `SET ROLE hsm_company_migration_owner;\n${input}`).trim();
  // This socket is supplied only to acceptance checks by the cluster runner.
  // The app env above is an explicit whitelist and never receives this seam.
  const fixtureSocket = process.env.HSM_INTEGRATION_FIXTURE_PG_SOCKET;
  const socketPattern = workflow.legacyFixture
    ? /^\/private\/tmp\/cos-legacy493-pg-[A-Za-z0-9]+\/socket$/
    : /^\/private\/tmp\/cos-integration-pg-[A-Za-z0-9]+\/socket$/;
  assert(typeof fixtureSocket === 'string' && socketPattern.test(fixtureSocket),
    'generated fixture socket is required');
  const fixtureRoot = dirname(fixtureSocket);
  const fixtureData = join(fixtureRoot, 'data');
  for (const path of [fixtureRoot, fixtureSocket, fixtureData]) {
    const info = lstatSync(path);
    assert(info.isDirectory() && !info.isSymbolicLink() && info.uid === process.getuid()
      && (info.mode & 0o777) === 0o700 && realpathSync(path) === path,
    'generated fixture directories must be direct, private and owned');
  }
  const pidPath = join(fixtureData, 'postmaster.pid');
  const pidInfo = lstatSync(pidPath);
  assert(pidInfo.isFile() && !pidInfo.isSymbolicLink() && pidInfo.uid === process.getuid()
    && (pidInfo.mode & 0o077) === 0, 'generated postmaster receipt must be private and owned');
  const postmaster = readFileSync(pidPath, 'utf8').trimEnd().split('\n');
  assert(/^\d+$/.test(postmaster[0]) && Number(postmaster[0]) > 1 && postmaster[1] === fixtureData
    && postmaster[3] === pg.port && postmaster[4] === fixtureSocket
    && postmaster[5] === '127.0.0.1' && postmaster[7]?.trim() === 'ready',
  'generated postmaster must match the already validated private target');
  const socketInfo = lstatSync(join(fixtureSocket, `.s.PGSQL.${pg.port}`));
  assert(socketInfo.isSocket() && !socketInfo.isSymbolicLink() && socketInfo.uid === process.getuid(),
    'generated Unix listener must be owned');
  const sqlTransaction = input => {
    const fixtureEnv = { ...env, PGHOST: fixtureSocket, PGPORT: pg.port, PGUSER: 'integration_admin',
      PGDATABASE: pg.pathname.slice(1), PGCONNECT_TIMEOUT: '5' };
    // Refuse a misbound server before executing any fixture mutation.
    const guard = `DO $fixture$ BEGIN
      IF session_user <> 'integration_admin' OR current_user <> 'integration_admin'
        OR current_database() <> '${pg.pathname.slice(1)}'
        OR current_setting('port') <> '${pg.port}'
        OR current_setting('data_directory') <> '${fixtureData}'
      THEN RAISE EXCEPTION 'generated fixture database mismatch' USING ERRCODE='42501';
      END IF; END $fixture$;`;
    return command('psql', ['-X', '-qAt', '-v', 'ON_ERROR_STOP=1'], fixtureEnv, `${guard}\n${input}`).trim();
  };
  const sqlLane = (lane, input) => {
    assert(Object.hasOwn(lanes, lane), 'SQL probe must name a canonical private role lane');
    const url = workflow.parsed[lane];
    const laneEnv = { ...env, PGHOST: url.hostname, PGPORT: url.port, PGUSER: url.username,
      PGDATABASE: url.pathname.slice(1), PGPASSWORD: url.password, PGCONNECT_TIMEOUT: '5' };
    const capabilityRole = {
      HSM_COMPANY_OS_DATABASE_URL: 'hsm_company_runtime',
      HSM_COMPANY_OS_MIGRATION_DATABASE_URL: 'hsm_company_migration_owner',
      HSM_COMPANY_OS_EXECUTOR_DATABASE_URL: 'hsm_company_executor',
      HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL: 'hsm_company_reconciler',
      HSM_COMPANY_OS_READ_ONLY_DATABASE_URL: 'hsm_company_readonly',
    }[lane];
    const result = spawnSync('psql', ['-X', '-qAt', '-v', 'ON_ERROR_STOP=1', '-v', 'VERBOSITY=verbose'], {
      env: laneEnv, input: `SET ROLE ${capabilityRole};\n${input}`, encoding: 'utf8', timeout: 30000, maxBuffer: 2 * 1024 * 1024,
    });
    assert(!result.error && !result.signal, 'owned SQL role probe must complete');
    return { status: result.status, output: redact(`${result.stdout ?? ''}${result.stderr ?? ''}`) };
  };
  // An enabled diagnostic must see only its explicit environment, including cwd dotenv isolation.
  writeFileSync(join(work, '.env'), `HSM_BEADS_OUTBOX_EXECUTOR_TOKEN=${secret()}\n`, { mode: 0o600 });
  const diagnostic = spawnSync(binary, ['--config-check'], { cwd: work, env, encoding: 'utf8', timeout: 30000 });
  assert(!diagnostic.error && [0, 1].includes(diagnostic.status)
    && /HSM_BEADS_OUTBOX_EXECUTOR_TOKEN\s+UNSET/.test(diagnostic.stdout), 'binary ignored-dotenv public regression failed');
  let backend = start(binary, ['--host', '127.0.0.1', '--port', new URL(workflow.api).port, '--config', env.HSMII_HOME], work, env);
  await ready(`${workflow.api}/api/company/health`, backend, async response => {
    const health = await response.json(); return health.postgres_configured === true && health.postgres_ok === true;
  });
  const frontend = start(process.execPath, [next, 'start', consoleDir, '--hostname', '127.0.0.1', '--port', new URL(workflow.ui).port], consoleDir, env);
  await ready(`${workflow.ui}/operator-login`, frontend, async response => (await response.text()).includes('Operator sign-in'));
  browser = await chromium.launch({ headless: true, executablePath: chrome, env });
  const context = await browser.newContext({ baseURL: workflow.ui, viewport: { width: 1440, height: 1000 } });
  await context.route('**/*', route => {
    const url = new URL(route.request().url());
    return ['data:', 'blob:'].includes(url.protocol) || [workflow.api, workflow.ui].includes(url.origin) ? route.continue() : route.abort();
  });
  const request = async (method, path, data, expected = 200) => {
    abort.signal.throwIfAborted();
    const response = await context.request.fetch(path, { method, data, timeout: 30000 });
    if (response.status() !== expected) throw new Error(`${method} ${path}: HTTP ${response.status()}; ${redact((await response.text()).slice(0, 4000))}`);
    return response.json();
  };
  assert.equal((await context.request.get('/api/human-session')).status(), 401, 'anonymous Console access must refuse');
  const direct = async (path, headers, expected = 200) => {
    const response = await fetch(`${workflow.api}${path}`, { method: 'POST', headers,
      signal: AbortSignal.any([abort.signal, AbortSignal.timeout(30000)]) });
    if (response.status !== expected) throw new Error(`public device exchange HTTP ${response.status}: ${redact((await response.text()).slice(0, 4000))}`);
    const value = await response.json(); if (value.credential) secrets.push(value.credential); return value;
  };
  const anonymous = await fetch(`${workflow.api}/api/company/companies`, { signal: AbortSignal.timeout(5000) });
  assert.equal(anonymous.status, 401, 'anonymous Rust access must refuse');
  const page = await context.newPage();
  activePage = page;
  const pageErrors = [];
  page.on('pageerror', error => pageErrors.push(redact(error.message)));
  await page.goto(`${workflow.ui}/operator-login`, { waitUntil: 'load' });
  await page.getByLabel('Operator key', { exact: true }).fill(operator);
  const signIn = page.getByRole('button', { name: 'Open Company OS', exact: true });
  await signIn.click({ trial: true, timeout: 60000 });
  const [registered] = await Promise.all([
    page.waitForResponse(response => new URL(response.url()).pathname === '/api/human-session' && response.request().method() === 'POST', { timeout: 60000 }),
    signIn.click({ timeout: 60000 }),
  ]);
  assert.equal(registered.status(), 200, 'real operator form must establish the signed human session');
  // Sign-in navigates the page; confirm the cookie through the public session
  // endpoint instead of reading a CDP response body from the discarded page.
  const human = await request('GET', '/api/human-session');
  const uuid = value => { assert.match(value, /^[a-f0-9-]{36}$/); return value; };
  const humanId = uuid(human.identity.id); const deviceId = uuid(human.device.id);
  const company = randomUUID(); const otherCompany = randomUUID(); const membership = randomUUID();
  sql(`BEGIN; INSERT INTO companies(id,slug,display_name,issue_key_prefix) VALUES
    ('${company}','integration-${company}','Private integration ${workflow.kind}','INT'),
    ('${otherCompany}','integration-${otherCompany}','Other integration company','OTH');
    INSERT INTO company_human_memberships(id,company_id,human_identity_id,role,approved_by_principal_kind,approved_by_principal_id)
      VALUES('${membership}','${company}','${humanId}','owner','human_membership','${membership}');
    INSERT INTO company_device_authorizations(company_id,membership_id,device_id,approved_by_principal_kind,approved_by_principal_id,approval_source)
      VALUES('${company}','${membership}','${deviceId}','human_membership','${membership}','owner_approval'); COMMIT;`);
  const selected = await request('POST', '/api/company-session', { companyId: company });
  assert.equal(selected.company_id, company); assert.equal(selected.role, 'owner');
  const identity = JSON.parse(command('/usr/bin/security', ['find-generic-password', '-s', 'com.hsmii.company-os.device-identity', '-a', 'primary', '-w', keychain], env));
  secrets.push(identity.privateKeyPkcs8Base64);
  assert.equal(identity.deviceId, deviceId);
  const desktopPath = `/api/company/companies/${company}/human-access/desktop-agent-exchange`;
  const desktop = await direct(desktopPath, deviceHeaders(identity, desktopPath, bearer));
  assert.deepEqual([...desktop.scopes].sort(), ['company_os:assignments', 'company_os:tasks']);
  const workerRequest = async (path, { method = 'GET', body, headers = {}, expected = [200] } = {}) => {
    assert((path.startsWith(`/api/company/companies/${company}/`)
      || path.startsWith(`/api/company/companies/${otherCompany}/`) || path === '/api/company/health')
      && !path.includes('://'), 'worker fixture must stay in its generated private companies');
    const response = await fetch(`${workflow.api}${path}`, { method,
      headers: { authorization: `Bearer ${bearer}`, 'x-hsm-principal-token': desktop.credential,
        'x-hsm-principal-company-id': company, ...(body === undefined ? {} : { 'content-type': 'application/json' }), ...headers },
      ...(body === undefined ? {} : { body: JSON.stringify(body) }),
      signal: AbortSignal.any([abort.signal, AbortSignal.timeout(30000)]) });
    const raw = await response.text();
    assert(expected.includes(response.status), `${method} ${path}: HTTP ${response.status}; ${redact(raw).slice(0, 2000)}`);
    return raw ? JSON.parse(raw) : {};
  };
  const companyPath = `/api/company/companies/${company}`;
  const principal = await workerRequest(`${companyPath}/work-packages/principal-session`);
  assert.equal(principal.principal, desktop.principal);
  assert.equal(principal.principal_id, desktop.agent_id);
  assert.equal(principal.role, 'worker');
  const workspace = join(work, 'worker-workspace');
  mkdirSync(workspace, { mode: 0o700 });
  const externalId = `zeron-desktop:${randomUUID()}`;
  const model = 'openai-codex/gpt-5.6-sol';
  const admitted = await workerRequest(`${companyPath}/agent-runs`, { method: 'POST', expected: [201], body: {
    external_run_id: externalId, external_system: 'zeron-desktop', summary: 'Private integration admission; no provider launch',
    meta: { execution_mode: 'worker', execution_backend: 'company_os_provider_broker', runtime_surface: 'zeron_desktop',
      provider: 'omp', model, host_model_binding: { schema: 'hsm.company_os.host_model_binding.v1', provider: 'omp', model,
        source: 'zeron_selected', attestation: { authority: 'zeron', reference: externalId }, fallback_policy: 'deny',
        requested_model: model, effective_model: model }, principal: principal.principal,
      scope: desktop.scopes.join(','), requested_workspace_roots: [workspace], request_allow_subagents: false, request_desktop_control: false },
  } });
  const checkedGrant = response => {
    const grant = response.run_capability_grant;
    assert.equal(grant?.algorithm, 'ed25519');
    const payload = Buffer.from(grant.payload, 'base64url');
    assert(verify(null, Buffer.concat([Buffer.from('hsm.company_os.run_capability_grant.v1\0'), payload]), runVerifyingKey,
      Buffer.from(grant.signature, 'base64url')), 'server grant must verify against the generated private key');
    const claims = JSON.parse(payload);
    assert.deepEqual(claims, grant.claims);
    assert.equal(claims.company_id, company); assert.equal(claims.run_id, admitted.run.id);
    assert.equal(claims.principal, principal.principal); assert.equal(claims.role, 'worker');
    assert.equal(claims.delegable, false); assert.equal(claims.allow_subagents, false);
    assert.deepEqual(claims.workspace_roots, [workspace]);
    return grant;
  };
  const firstGrant = checkedGrant(admitted);
  const renewed = await workerRequest(`${companyPath}/agent-runs`, { method: 'POST', body: {
    external_run_id: externalId, external_system: 'zeron-desktop',
  } });
  assert.equal(renewed.idempotent, true); assert.equal(renewed.run.id, admitted.run.id);
  const grant = checkedGrant(renewed);
  writeFileSync(join(evidence, 'run-grant-claims.json'), `${JSON.stringify(grant.claims, null, 2)}\n`, { mode: 0o600 });
  const stableClaims = claims => Object.fromEntries(Object.entries(claims).filter(([key]) => !['grant_id', 'issued_at_unix', 'expires_at_unix'].includes(key)));
  assert.notEqual(grant.claims.grant_id, firstGrant.claims.grant_id);
  assert.deepEqual(stableClaims(grant.claims), stableClaims(firstGrant.claims), 'public renewal must retain admitted authority');
  const refusalEvidence = await verifyBoundRefusals({ request: workerRequest, humanRequest: request,
    receiptRead: async path => {
      assert([company, otherCompany].some(id => path.startsWith(`/api/company/companies/${id}/governance/events?`)));
      const response = await fetch(`${workflow.api}${path}`, { headers: { authorization: `Bearer ${bearer}` },
        signal: AbortSignal.any([abort.signal, AbortSignal.timeout(30000)]) });
      assert.equal(response.status, 200, `private public receipt read ${response.status}`);
      return response.json();
    }, companyId: company, otherCompanyId: otherCompany, principal: principal.principal,
    workerScopes: desktop.scopes, workspace, grant, signingKey: runSigningKey, evidence,
    verifyGrant: response => {
      const signed = response.run_capability_grant;
      assert(signed?.algorithm === 'ed25519');
      const bytes = Buffer.from(signed.payload, 'base64url');
      assert(verify(null, Buffer.concat([Buffer.from('hsm.company_os.run_capability_grant.v1\0'), bytes]),
        runVerifyingKey, Buffer.from(signed.signature, 'base64url')), 'task grant must verify');
      assert.deepEqual(JSON.parse(bytes), signed.claims);
      assert.equal(signed.claims.company_id, company); assert.equal(signed.claims.run_id, response.run.id);
      assert.equal(signed.claims.principal, principal.principal);
      return signed;
    },
  });
  assert.equal(refusalEvidence.missing_receipts, 0, 'each bound HTTP refusal must have a matching receipt');
  writeFileSync(join(evidence, 'bound-refusal-acceptance.json'), `${JSON.stringify(refusalEvidence, null, 2)}\n`, { mode: 0o600 });
  const oneShot = await verifyOneShotHttp({
    humanRequest: request, workerRequest, sql, companyId: company,
    principal: principal.principal, workerScopes: desktop.scopes, workspace,
    verifyGrant: response => {
      const signed = response.run_capability_grant;
      assert(signed && signed.algorithm === 'ed25519', 'public admission must issue a signed grant');
      const bytes = Buffer.from(signed.payload, 'base64url');
      assert(verify(null, Buffer.concat([Buffer.from('hsm.company_os.run_capability_grant.v1\0'), bytes]),
        runVerifyingKey, Buffer.from(signed.signature, 'base64url')), 'one-shot fixture grant must verify');
      assert.deepEqual(JSON.parse(bytes), signed.claims);
      assert.equal(signed.claims.company_id, company);
      assert.equal(signed.claims.run_id, response.run.id);
      assert.equal(signed.claims.principal, principal.principal);
      assert.equal(signed.claims.role, 'worker');
      return signed;
    },
  });
  writeFileSync(join(evidence, 'one-shot-acceptance.json'), `${JSON.stringify(oneShot, null, 2)}\n`, { mode: 0o600 });
  const authoritySql = verifyAuthoritySql({ sql, sqlLane, sqlTransaction, companyId: company, otherCompanyId: otherCompany, oneShot,
    record: progress => writeFileSync(join(evidence, 'human-authority-liveness.json'), `${JSON.stringify(progress, null, 2)}\n`, { mode: 0o600 }),
  });
  writeFileSync(join(evidence, 'human-approval-acceptance.json'), `${JSON.stringify({ oneShot, authoritySql }, null, 2)}\n`, { mode: 0o600 });
  const papercutEvidence = await verifyCandidatePapercut({ request: workerRequest, apiBase: workflow.api,
    databaseKind: `integration_${workflow.kind}`, companyId: company, otherCompanyId: otherCompany,
    runId: admitted.run.id, principal: principal.principal, grant });
  writeFileSync(join(evidence, 'papercut-acceptance.json'), `${JSON.stringify(papercutEvidence, null, 2)}\n`, { mode: 0o600 });
  const openuiPath = `${companyPath}/openui`;
  const source = 'root = Stack([Text("PRIVATE_CANDIDATE_OPENUI"), Form("contact", "Contact", [{name:"email",label:"Email",type:"text",required:true}], "Review")]);';
  const compiled = await workerRequest(openuiPath, { method: 'POST', body: { operation: 'compile', source } });
  assert.equal(compiled.document.root.props.children[0].props.text, 'PRIVATE_CANDIDATE_OPENUI');
  const publishBody = { operation: 'publish', source, state: {}, title: 'Private integration form',
    runId: admitted.run.id, idempotencyKey: 'private-integration-publish' };
  const published = await workerRequest(openuiPath, { method: 'POST', body: publishBody });
  assert.equal(published.companyId, company); assert.equal(published.owner, principal.principal);
  assert.equal(published.revision, 1);
  assert.equal((await workerRequest(openuiPath, { method: 'POST', body: publishBody })).id, published.id);
  const values = { email: 'fixture@example.invalid' };
  const saveBody = { operation: 'save', surfaceId: published.id, formId: 'contact', values,
    expectedRevision: 1, idempotencyKey: 'private-integration-save' };
  assert.equal((await workerRequest(openuiPath, { method: 'POST', body: saveBody })).revision, 2);
  const replayedSave = await workerRequest(openuiPath, { method: 'POST', body: saveBody });
  assert.equal(replayedSave.replayed, true); assert.equal(replayedSave.revision, 2);
  const verifyWorkerData = async () => {
    const read = await workerRequest(openuiPath, { method: 'POST', body: { operation: 'read', surfaceId: published.id } });
    assert.deepEqual(read.state.contact, values); assert.equal(read.surface.revision, 2);
    const history = await workerRequest(`${companyPath}/papercuts/${papercutEvidence.papercut_id}/occurrences`);
    assert.equal(history.total, 2);
    assert(history.occurrences.every(row => row.authenticated_actor === principal.principal && row.run_id === admitted.run.id));
  };
  await verifyWorkerData();
  const crmPath = `/api/company/companies/${company}/human-access/crm-capture-agent-exchange`;
  const crm = await direct(crmPath, deviceHeaders(identity, crmPath, bearer));
  assert(crm.ok && crm.principal.startsWith('crm-email-capture-') && crm.credential.startsWith('hsmp_'), 'CRM capture authority survived the forward migration');
  assert.deepEqual(crm.scopes, ['company_os:tasks']);
  await request('GET', `/api/company/companies/${otherCompany}/tasks`, undefined, 403);
  const title = `Integrated task ${workflow.kind} ${randomUUID()}`;
  const created = await request('POST', `/api/company/companies/${company}/tasks`, {
    title, specification: 'Private production Console acceptance', owner_persona: crm.principal,
  }, 201);
  const taskId = uuid(created.task.id);
  assert.equal(created.task.owner_persona, crm.principal,
    'desktop assignment authority must reach the separate CRM worker through the live human root');
  const verifyTask = async () => {
    const listed = await request('GET', `/api/company/companies/${company}/tasks`);
    assert(listed.tasks.some(task => task.id === taskId && task.title === title), 'public task read must return the created row');
  };
  await verifyTask();
  await page.goto(`${workflow.ui}/workspace/task-workspaces?task=${taskId}`, { waitUntil: 'domcontentloaded' });
  const region = page.getByRole('region', { name: 'Resumable task workspace' });
  await region.waitFor({ timeout: 30000 });
  await region.getByRole('combobox', { name: /^Task/ }).selectOption(taskId, { timeout: 30000 });
  await page.getByRole('button', { name: 'Inspect task', exact: true }).waitFor();
  assert((await region.innerText()).includes(title), 'real rendered Workspace must include the persisted task');
  assert.deepEqual(pageErrors, [], 'production UI must render without uncaught errors');
  await page.screenshot({ path: join(evidence, `workspace-${workflow.kind}.png`), fullPage: true });
  await stop(backend);
  backend = start(binary, ['--host', '127.0.0.1', '--port', new URL(workflow.api).port, '--config', env.HSMII_HOME], work, env);
  await ready(`${workflow.api}/api/company/health`, backend, async response => (await response.json()).postgres_ok === true);
  await verifyTask();
  await verifyWorkerData();
  await page.reload({ waitUntil: 'domcontentloaded' });
  await page.getByRole('button', { name: 'Inspect task', exact: true }).waitFor({ timeout: 30000 });
  assert((await region.innerText()).includes(title), 'backend restart must preserve the rendered task');
  assert.equal(sql(`SELECT count(*) FROM tasks WHERE id='${taskId}' AND company_id='${company}';`), '1');
  receipt = { schema: 'company_os.private_runtime_acceptance.v1', passed: true, database: workflow.kind,
    operator_form: true, device_signed_session: true, desktop_tasks_and_assignments: true, crm_capture_exchange: true,
    anonymous_refusal: true, cross_company_refusal: true, rendered_workspace: true, backend_restart_persistence: true,
    worker_run_admission_and_signed_renewal: true, papercut: papercutEvidence,
    openui_compile_publish_save_replay_and_restart: true,
    bound_refusal_receipts: refusalEvidence, one_shot_http: oneShot, protected_human_authority: authoritySql };
}

try { await main(); } catch (error) {
  process.exitCode = 1;
  console.error(redact(error.message));
  if (activePage && evidence) {
    try {
      writeFileSync(join(evidence, 'failure-page.txt'), redact(await activePage.locator('body').innerText()), { mode: 0o600 });
      await activePage.screenshot({ path: join(evidence, 'failure-page.png'), fullPage: true, timeout: 10000 });
    } catch { /* original failure and owned cleanup remain authoritative */ }
  }
  if (log) console.error(redact(log.slice(-12000)));
} finally {
  if (browser) await browser.close().catch(error => { process.exitCode = 1; cleanupFailures.push({ step: 'browser close', error: redact(error.message) }); });
  for (const child of [...children].reverse()) await stop(child).catch(error => { process.exitCode = 1; cleanupFailures.push({ step: 'service stop', service: child.spawnfile, pid: child.pid, error: redact(error.message) }); });
  if (work) {
    const keychain = join(work, 'device.keychain-db');
    if (existsSync(keychain)) {
      const removed = spawnSync('/usr/bin/security', ['delete-keychain', keychain], {
        env: { PATH: process.env.PATH, HOME: join(work, 'home') }, timeout: 10000, encoding: 'utf8',
      });
      cleanupOutcomes.push({ step: 'explicit private keychain delete', exit_code: removed.status, error: redact(removed.error?.message ?? removed.stderr ?? '') });
      if (removed.error || removed.status !== 0) { process.exitCode = 1; cleanupFailures.push(cleanupOutcomes.at(-1)); }
    }
    rmSync(work, { recursive: true, force: true });
  }
  process.removeListener('SIGINT', interrupt); process.removeListener('SIGTERM', interrupt);
}
if (evidence) {
  writeFileSync(join(evidence, 'cleanup.json'), `${JSON.stringify({ main_assertions_passed: Boolean(receipt), failures: cleanupFailures, outcomes: cleanupOutcomes }, null, 2)}\n`, { mode: 0o600 });
  if (receipt) writeFileSync(join(evidence, 'app-assertions.json'), `${JSON.stringify(receipt, null, 2)}\n`, { mode: 0o600 });
  if (cleanupFailures.length) console.error(JSON.stringify({ cleanup_failures: cleanupFailures }));
  const result = receipt && process.exitCode !== 1 ? receipt : {
    schema: 'company_os.private_runtime_acceptance.v1', passed: false,
    database: process.env.HSM_INTEGRATION_DATABASE_KIND,
  };
  writeFileSync(join(evidence, 'acceptance.json'), `${JSON.stringify(result, null, 2)}\n`, { mode: 0o600 });
  writeFileSync(join(evidence, 'services.log'), redact(log), { mode: 0o600 });
  console.log(JSON.stringify(result));
}
