#!/usr/bin/env node
/** Bounded, read-only local observations. Never emits credentials or raw logs. */
import { readFile, lstat, open } from 'node:fs/promises';
import { constants } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { pathToFileURL, fileURLToPath } from 'node:url';
import { projectWorkspaceReadiness } from '../web/company-console/app/lib/workspace-readiness.ts';
import { readActiveCompanyBinding, activeCompanyAuthHome } from '../services/company-os-mcp-server/src/active-company-binding.ts';
import { collectProviderReadiness } from './company-os-provider-readiness.mjs';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
function loopbackBase(value) {
  const url = new URL(value);
  if (!['http:', 'https:'].includes(url.protocol) || !['localhost', '127.0.0.1', '[::1]'].includes(url.hostname) || url.username || url.password) throw new Error('Readiness probes require a local HTTP host');
  return url;
}
async function probe(url, token, companyHeaders = {}) {
  try {
    const response = await fetch(url, { redirect: 'error', signal: AbortSignal.timeout(url.pathname.endsWith('/setup-readiness') ? 10000 : 3000), headers: { ...companyHeaders, ...(token ? { Authorization: `Bearer ${token}` } : {}) } });
    const body = await response.json().catch(() => null);
    return { ok: response.ok, status: response.status, body };
  } catch { return { ok: false, status: 0, body: null }; }
}
async function savedBearer(path) {
  let file;
  try {
    file = await open(path, constants.O_RDONLY | constants.O_NOFOLLOW);
    const stat = await file.stat();
    if (!stat.isFile() || (stat.mode & 0o077) !== 0 || stat.size > 65536 || (process.getuid && stat.uid !== process.getuid())) throw new Error('Unsafe credential file');
    return (await file.readFile('utf8')).split('\n')[0].trim();
  } catch (error) {
    if (error.code === 'ENOENT') return undefined;
    throw error;
  } finally { await file?.close(); }
}
function alive(pid) {
  try { process.kill(pid, 0); return true; }
  catch (error) { return error.code === 'ESRCH' ? false : undefined; }
}
export async function inspectLauncherLock(path) {
  const base = { kind: 'launcher_lock', path, affectedServices: ['API', 'Console', 'workers'], permittedAction: 'inspect' };
  let stat;
  try { stat = await lstat(path); } catch (error) {
    return { ...base, status: error.code === 'ENOENT' ? 'verified' : 'unknown', message: error.code === 'ENOENT' ? 'No launcher lock present' : 'Launcher lock could not be inspected' };
  }
  if (stat.isSymbolicLink() || !stat.isDirectory()) return { ...base, status: 'failed', message: 'Launcher lock is not a regular directory; inspect before recovery' };
  try {
    const ownerPath = resolve(path, 'owner.pid');
    const ownerStat = await lstat(ownerPath);
    if (!ownerStat.isFile() || ownerStat.isSymbolicLink() || ownerStat.size > 100) throw new Error('Unverifiable owner');
    const text = (await readFile(ownerPath, 'utf8')).trim();
    if (!/^[1-9]\d{0,8}$/.test(text)) throw new Error('Invalid owner');
    const ownerPid = Number(text), ownerAlive = alive(ownerPid);
    return { ...base, ownerPid, ...(ownerAlive !== undefined ? { ownerAlive } : {}), status: ownerAlive === false ? 'failed' : ownerAlive === true ? 'verified' : 'unknown', message: ownerAlive === false ? 'Stale launcher lock: owning process no longer exists' : ownerAlive === true ? 'Launcher lock records a live PID; run ownership is unverified, so inspect before restarting the supervisor tree' : 'Process ownership could not be verified' };
  } catch { return { ...base, status: 'unknown', message: 'Launcher lock has no verifiable owner; inspect before recovery' }; }
}
export async function inspectStartupLog(logPath, repoRoot = root) {
  const base = { kind: 'migration_sources', path: logPath, traceRef: logPath, affectedServices: ['API'], permittedAction: 'inspect' };
  try {
    const stat = await lstat(logPath);
    if (!stat.isFile() || stat.isSymbolicLink()) return { ...base, status: 'unknown', message: 'Startup log is not a regular file' };
    // Bound reads; do not copy log text into the public response.
    if (stat.size > 2_000_000) return { ...base, status: 'unknown', message: 'Startup log exceeds inspection limit' };
    const text = await readFile(logPath, 'utf8');
    const names = [...new Set(text.match(/\b\d{14}__[A-Za-z0-9_-]+\.sql\b/g) ?? [])];
    const missing = [];
    for (const name of names) {
      try { await lstat(resolve(repoRoot, 'migrations', name)); } catch (error) { if (error.code === 'ENOENT') missing.push(name); }
    }
    return { ...base, status: missing.length ? 'failed' : 'unknown', message: missing.length ? `Startup references missing migration sources: ${missing.join(', ')}` : 'No missing migration source established by this log; log is historical evidence' };
  } catch { return { ...base, status: 'unknown', message: 'No readable startup log available' }; }
}
export async function collectWorkspaceReadiness({ env = process.env, repoRoot = root, fetchProbe = probe, providerProbe = collectProviderReadiness, checkedAt = new Date().toISOString() } = {}) {
  const apiBase = loopbackBase(env.HSM_COMPANY_API_BASE ?? env.HSM_CONSOLE_URL ?? `http://127.0.0.1:${env.HSM_CONSOLE_PORT ?? '3847'}`);
  const consoleBase = loopbackBase(env.HSM_COMPANY_CONSOLE_URL ?? env.HSM_AGENTCHAT_URL ?? `http://127.0.0.1:${env.HSM_COMPANY_CONSOLE_PORT ?? '3050'}`);
  const evidence = (source) => ({ source, observedAt: checkedAt });
  const [api, rendererApi, rendererPage] = await Promise.all([
    fetchProbe(new URL('/api/company/health', apiBase)),
    fetchProbe(new URL('/api/agent-chat-runtime', consoleBase)),
    fetchProbe(new URL('/workspace/start', consoleBase)),
  ]);
  const renderer = { ok: rendererApi.ok && rendererPage.ok };
  const healthOk = api.ok && api.body?.probe_ok === true && api.body?.postgres_ok === true && renderer.ok;
  const observations = { service_health: { status: healthOk ? 'verified' : 'failed', message: healthOk ? 'API, database and console responded' : `API/database ${api.ok && api.body?.probe_ok === true && api.body?.postgres_ok === true ? 'healthy' : 'unavailable'}; console ${renderer.ok ? 'responded' : 'unavailable'}`, evidence: evidence('live_local_http_probes') } };
  for (const [id, message] of [
    ['company_login', 'No saved company session is available; connect this device to a company'],
    ['selected_company', 'No accessible company has been verified; select a company and refresh'],
    ['provider_account', 'The active provider identity has not been checked; open provider settings and verify the selected account'],
    ['model_access', 'No live reply from the selected model has been verified; run a model check'],
    ['worker_credentials', 'No current worker credential has been verified; run a governed worker check'],
  ]) observations[id] = { status: 'unknown', message, evidence: evidence('readiness_check_pending') };
  // A scoped authenticated read proves login/company access without refreshing,
  // clearing, or exporting any credential. Absence stays unknown.
  const authHome = activeCompanyAuthHome(env);
  let token, company, principal;
  try {
    // Match the native surface resolver: the selected protected binding takes
    // precedence over launch-time credentials, including after owner renewal.
    const binding = readActiveCompanyBinding(env);
    company = binding?.companyId ?? env.HSM_COMPANY_ID ?? env.COMPANY_OS_COMPANY_ID;
    principal = binding?.principalToken ?? env.HSM_COMPANY_PRINCIPAL_TOKEN ?? env.HSM_PRINCIPAL_TOKEN;
    token = env.HSM_COMPANY_API_BEARER_TOKEN ?? env.HSM_COMPANY_API_BEARER ?? env.HSM_COMPANY_API_TOKEN ?? env.COMPANY_OS_API_TOKEN
      ?? await savedBearer(env.HSM_COMPANY_API_BEARER_FILE ?? resolve(authHome, 'company-os-api.bearer'));
  } catch {
    observations.company_login = { status: 'failed', message: 'Saved company credentials could not be safely read; reconnect this device', evidence: evidence('protected_company_binding_read') };
  }
  if (token && company && /^[0-9a-f-]{36}$/i.test(company)) {
    const headers = principal ? { 'x-hsm-principal-token': principal, 'x-hsm-principal-company-id': company } : {};
    const setup = await fetchProbe(new URL(`/api/company/companies/${company}/setup-readiness?live_credentials=true`, apiBase), token, headers);
    const authorized = setup.ok && setup.body?.schema === 'company_os.setup_readiness.v1' && setup.body?.company_id === company;
    const rejected = setup.status === 401 || setup.status === 403;
    observations.company_login = { status: authorized ? 'verified' : rejected ? 'failed' : 'unknown', message: authorized ? 'Company-bound authenticated read succeeded' : rejected ? 'Company credential was rejected' : 'Company session could not be verified', evidence: evidence('company_setup_readiness_authenticated_read') };
    observations.selected_company = { status: authorized ? 'verified' : 'unknown', message: authorized ? `Selected company ${company} is accessible` : 'Selected company access is unverified', evidence: evidence('company_setup_readiness_authenticated_read') };
    // Historical model/worker evidence is displayed as context, never proof of
    // the current selected account/model or current worker credential.
    for (const [id, sourceId] of [['model_access', 'model'], ['worker_credentials', 'worker']]) {
      const check = authorized && setup.body?.checks?.find?.((item) => item.id === sourceId);
      if (check && ['ready', 'failed', 'stale', 'not_observed', 'not_configured'].includes(check.status)) observations[id] = { status: 'unknown', message: `Last recorded ${sourceId} status: ${check.status}; current ${id === 'model_access' ? 'selected model access' : 'worker credential'} still requires a live check`, evidence: evidence('company_setup_readiness_historical_evidence') };
    }
    if (authorized) {
      Object.assign(observations, await providerProbe({ env, companyId: company, checkedAt }));
      const worker = setup.body.worker_credentials;
      if (worker && ['verified', 'failed', 'unknown'].includes(worker.status)
        && worker.source === 'live_worker_provider_credential' && typeof worker.observed_at === 'string' && typeof worker.message === 'string') {
        observations.worker_credentials = { status: worker.status, message: worker.message, evidence: { source: worker.source, observedAt: worker.observed_at } };
      }
    }
  }
  const lockPath = env.HSM_COMPANY_OS_LAUNCHER_LOCK_DIR_OVERRIDE ?? resolve(authHome, `company-os-${apiBase.port || '3847'}.launcher.lock`);
  const recovery = [await inspectLauncherLock(lockPath), { kind: 'renderer', status: renderer.ok ? 'verified' : 'failed', message: renderer.ok ? 'Console renderer responded; this does not prove a successful chat reply' : 'Console renderer is unavailable; refresh after the supervisor recovers it', affectedServices: ['Console views'], permittedAction: 'reconnect' }];
  recovery.push(await inspectStartupLog(env.HSM_AGENTCHAT_STACK_LOG ?? '/tmp/hsm-company-os-agentchat.log', repoRoot));
  return projectWorkspaceReadiness({ checkedAt, observations, recovery });
}
if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  try {
    if (process.argv.slice(2).some((arg) => arg !== '--json')) throw new Error('Usage: node scripts/company-os-readiness.mjs [--json]');
    console.log(JSON.stringify(await collectWorkspaceReadiness(), null, 2));
  } catch (error) { console.error(error.message); process.exitCode = 1; }
}
