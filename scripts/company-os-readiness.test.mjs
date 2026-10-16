import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, mkdir, writeFile, rm, chmod } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { resolve } from 'node:path';
import { collectWorkspaceReadiness } from './company-os-readiness.mjs';

const company = '083b7e62-ff0b-47aa-9c89-bf9e09ffd883';
async function fixture(work) {
  const home = await mkdtemp(resolve(tmpdir(), 'readiness-session-'));
  try {
    await mkdir(resolve(home, 'company-os-tenants'));
    await writeFile(resolve(home, 'company-os-active-company.env'), `HSM_ACTIVE_COMPANY_SCHEMA=hsm.company_os.active_company.v1\nHSM_COMPANY_ID=${company}\n`, { mode: 0o600 });
    await writeFile(resolve(home, 'company-os-tenants', `${company}.env`), `HSM_COMPANY_ID=${company}\nHSM_PRINCIPAL_TOKEN=private-owner\n`, { mode: 0o600 });
    await writeFile(resolve(home, 'company-os-api.bearer'), 'private-transport\n', { mode: 0o600 });
    await work(home);
  } finally { await rm(home, { recursive: true, force: true }); }
}
test('desktop refresh authenticates the saved company with transport and owner credentials', async () => fixture(async home => {
  let companyRead = false;
  const snapshot = await collectWorkspaceReadiness({
    env: { HSM_COMPANY_OS_AUTH_HOME: home, HSMII_HOME: '/repository-is-not-auth-home', HSM_PRINCIPAL_TOKEN: 'old-launch-credential', HSM_COMPANY_ID: '00000000-0000-0000-0000-000000000001' },
    fetchProbe: async (url, token, headers) => {
      if (url.pathname.endsWith('/setup-readiness')) {
        companyRead = true;
        assert.equal(token, 'private-transport');
        assert.equal(headers['x-hsm-principal-token'], 'private-owner');
        assert.equal(headers['x-hsm-principal-company-id'], company);
        return { ok: true, status: 200, body: { schema: 'company_os.setup_readiness.v1', company_id: company, checks: [{ id: 'model', status: 'not_observed' }] } };
      }
      return { ok: true, status: 200, body: { probe_ok: true, postgres_ok: true } };
    },
  });
  assert.equal(companyRead, true, 'Saved desktop identity must be checked, even without shell credentials');
  for (const id of ['company_login', 'selected_company']) assert.equal(snapshot.checks.find(check => check.id === id).status, 'verified');
  assert.equal(snapshot.checks.find(check => check.id === 'model_access').status, 'unknown');
  assert.doesNotMatch(JSON.stringify(snapshot), /private-owner|private-transport|Not observed in this context/);
  assert.equal(snapshot.recovery[0].path, resolve(home, 'company-os-3847.launcher.lock'));
}));
test('rejected saved owner credentials report a failed login without leaking server content', async () => fixture(async home => {
  const snapshot = await collectWorkspaceReadiness({ env: { HSM_COMPANY_OS_AUTH_HOME: home }, fetchProbe: async url => url.pathname.endsWith('/setup-readiness')
    ? { ok: false, status: 403, body: { error: 'private-owner', checks: [{ id: 'model', status: 'ready' }] } }
    : { ok: true, status: 200, body: { probe_ok: true, postgres_ok: true } } });
  assert.equal(snapshot.checks.find(check => check.id === 'company_login').status, 'failed');
  assert.equal(snapshot.checks.find(check => check.id === 'selected_company').status, 'unknown');
  assert.doesNotMatch(JSON.stringify(snapshot), /private-owner|Last recorded model status: ready/);
}));
test('unsafe saved credentials fail visibly without sending them or falling back to another identity', async () => fixture(async home => {
  await chmod(resolve(home, 'company-os-tenants', `${company}.env`), 0o644);
  let protectedReads = 0;
  const snapshot = await collectWorkspaceReadiness({ env: { HSM_COMPANY_OS_AUTH_HOME: home }, fetchProbe: async url => {
    if (url.pathname.endsWith('/setup-readiness')) protectedReads++;
    return { ok: true, status: 200, body: { probe_ok: true, postgres_ok: true } };
  } });
  assert.equal(protectedReads, 0);
  assert.equal(snapshot.checks.find(check => check.id === 'company_login').status, 'failed');
  assert.doesNotMatch(JSON.stringify(snapshot), /private-owner|private-transport/);
}));
test('refresh projects current provider/model checks and current worker credential acceptance', async () => fixture(async home => {
  const snapshot = await collectWorkspaceReadiness({
    env: { HSM_COMPANY_OS_AUTH_HOME: home },
    providerProbe: async ({ checkedAt }) => ({
      provider_account: { status: 'verified', message: 'Selected provider identity matches', evidence: { source: 'live_provider_account', observedAt: checkedAt } },
      model_access: { status: 'verified', message: 'Selected model is available; reply remains unverified', evidence: { source: 'live_model_catalog', observedAt: checkedAt } },
    }),
    fetchProbe: async url => url.pathname.endsWith('/setup-readiness')
      ? { ok: true, status: 200, body: { schema: 'company_os.setup_readiness.v1', company_id: company, checks: [{ id: 'worker', status: 'stale' }], worker_credentials: { status: 'verified', source: 'live_worker_provider_credential', observed_at: new Date().toISOString(), message: 'Worker provider accepted its current credential' } } }
      : { ok: true, status: 200, body: { probe_ok: true, postgres_ok: true } },
  });
  for (const id of ['provider_account', 'model_access', 'worker_credentials']) assert.equal(snapshot.checks.find(check => check.id === id).status, 'verified', `${id} must use the current probe`);
  assert.match(snapshot.checks.find(check => check.id === 'model_access').message, /reply remains unverified/);
}));
