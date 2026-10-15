/** Live Codex subscription preflight for the selected Codex/OMP composition.
 * No inference, tools, credential export, or cached catalog counts as a reply.
 */
import { constants } from 'node:fs';
import { open, access } from 'node:fs/promises';
import { spawn } from 'node:child_process';
import { homedir } from 'node:os';
import { resolve, delimiter } from 'node:path';
import { activeCompanyAuthHome } from '../services/company-os-mcp-server/src/active-company-binding.ts';

async function privateSelection(path) {
  let file;
  try {
    file = await open(path, constants.O_RDONLY | constants.O_NOFOLLOW);
    const stat = await file.stat();
    if (!stat.isFile() || stat.size > 16384 || (stat.mode & 0o077) || (process.getuid && stat.uid !== process.getuid())) throw new Error('Unsafe selection');
    return JSON.parse(await file.readFile('utf8'));
  } catch (error) {
    if (error.code === 'ENOENT') return null;
    throw error;
  } finally { await file?.close(); }
}
function validSelection(value, companyId) {
  return value?.schema === 'hsm.company_os.provider_selection.v1' && value.company_id === companyId
    && ['codex', 'omp'].includes(value.harness) && value.provider === 'openai-codex'
    && typeof value.expected_account === 'string' && /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(value.expected_account) && value.expected_account.length <= 254
    && (value.model == null || (typeof value.model === 'string' && /^[A-Za-z0-9][A-Za-z0-9./:_-]{0,127}$/.test(value.model)));
}
async function codexExecutable(env) {
  if (env.CODEX_EXECUTABLE) {
    await access(env.CODEX_EXECUTABLE, constants.X_OK);
    return env.CODEX_EXECUTABLE;
  }
  const candidates = [
    ...(env.PATH ?? '').split(delimiter).filter(Boolean).map(dir => resolve(dir, 'codex')),
    resolve(homedir(), '.local/bin/codex'), '/opt/homebrew/bin/codex', '/usr/local/bin/codex',
    '/Applications/Codex.app/Contents/Resources/codex',
    '/Applications/ChatGPT.app/Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex',
  ];
  for (const path of candidates) {
    try { await access(path, constants.X_OK); return path; } catch { /* Try the next installed CLI. */ }
  }
  throw new Error('Codex CLI unavailable');
}
export async function discoverCodex(env = process.env, spawnProvider = spawn, { timeoutMs = 30000 } = {}) {
  if (!Number.isFinite(timeoutMs) || timeoutMs <= 0 || timeoutMs > 30000) throw new Error('Invalid provider preflight deadline');
  const executable = await codexExecutable(env);
  // The provider receives only its own login context, never Company OS tokens.
  const childEnv = { HOME: env.HOME || homedir(), PATH: env.PATH || '/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin' };
  for (const key of ['CODEX_HOME', 'TMPDIR', 'LANG']) if (env[key]) childEnv[key] = env[key];
  const child = spawnProvider(executable, ['app-server'], { env: childEnv, stdio: ['pipe', 'pipe', 'ignore'] });
  const pending = new Map();
  let nextId = 0, buffered = '', ended = false;
  const failed = () => { for (const { reject } of pending.values()) reject(new Error('Codex preflight unavailable')); pending.clear(); };
  const exited = new Promise(resolveExit => {
    child.once('close', () => { ended = true; failed(); resolveExit(); });
  });
  child.on('error', failed);
  child.stdin.on('error', failed);
  child.stdout.on('data', chunk => {
    buffered += chunk.toString('utf8');
    if (buffered.length > 2 * 1024 * 1024) { failed(); child.kill(); return; }
    let newline;
    while ((newline = buffered.indexOf('\n')) >= 0) {
      const line = buffered.slice(0, newline); buffered = buffered.slice(newline + 1);
      let frame;
      try { frame = JSON.parse(line); } catch { continue; }
      const waiter = pending.get(frame.id);
      if (!waiter) continue;
      pending.delete(frame.id);
      if (frame.error) waiter.reject(new Error('Codex rejected preflight'));
      else waiter.resolve(frame.result);
    }
  });
  const request = (method, params) => new Promise((resolveRequest, reject) => {
    if (ended) { reject(new Error('Codex preflight ended')); return; }
    const id = ++nextId;
    pending.set(id, { resolve: resolveRequest, reject });
    child.stdin.write(JSON.stringify({ id, method, params }) + '\n', error => { if (error) failed(); });
  });
  // One deadline owns all pagination and the child lifetime.
  const deadline = setTimeout(() => { failed(); child.kill(); }, timeoutMs);
  try {
    await request('initialize', { clientInfo: { name: 'company-os-readiness', title: 'Company OS readiness', version: '1.0' }, capabilities: { experimentalApi: true } });
    child.stdin.write(JSON.stringify({ method: 'initialized' }) + '\n');
    const identity = await request('account/read', { refreshToken: true });
    const limits = await request('account/rateLimits/read', {}).catch(() => null);
    const models = [], cursors = new Set();
    let cursor;
    for (let page = 0; page < 20; page++) {
      const result = await request('model/list', { limit: 50, includeHidden: false, ...(cursor ? { cursor } : {}) });
      if (!Array.isArray(result?.data)) throw new Error('Invalid live model catalog');
      models.push(...result.data);
      cursor = result.nextCursor;
      if (!cursor) return { identity, models, limits };
      if (typeof cursor !== 'string' || cursors.has(cursor)) throw new Error('Invalid model pagination');
      cursors.add(cursor);
    }
    throw new Error('Model catalog exceeds page limit');
  } finally {
    clearTimeout(deadline);
    child.stdin.end();
    if (!ended) child.kill();
    const forced = setTimeout(() => { if (!ended) child.kill('SIGKILL'); }, 1000);
    await exited;
    clearTimeout(forced);
  }
}

export async function collectProviderReadiness({ env = process.env, companyId, checkedAt = new Date().toISOString(), discover = discoverCodex } = {}) {
  const observation = (status, message, source) => ({ status, message, evidence: { source, observedAt: checkedAt } });
  let selection;
  try {
    selection = await privateSelection(resolve(activeCompanyAuthHome(env), 'company-os-tenants', `${companyId}.provider.json`));
    if (!selection) return { provider_account: observation('unknown', 'No provider account is selected for this company; choose an account in provider settings', 'provider_selection_absent') };
    if (!validSelection(selection, companyId)) throw new Error('Invalid provider selection');
  } catch {
    return { provider_account: observation('failed', 'The saved provider selection is invalid or unsafe; select the provider account again', 'protected_provider_selection') };
  }
  let live;
  try { live = await discover(env); } catch {
    return {
      provider_account: observation('unknown', 'The selected Codex account could not be checked; reconnect Codex and refresh', 'live_codex_preflight_unavailable'),
      model_access: observation('unknown', 'The live Codex catalog did not respond; refresh after reconnecting Codex', 'live_codex_preflight_unavailable'),
    };
  }
  const account = live.identity?.account;
  const actual = account?.type === 'chatgpt' && typeof account.email === 'string' ? account.email.trim().toLowerCase() : null;
  const matched = actual === selection.expected_account.trim().toLowerCase();
  const provider_account = observation(matched ? 'verified' : 'failed', matched
    ? `${selection.harness === 'omp' ? 'OMP uses' : 'Codex is connected to'} the selected account ${selection.expected_account}`
    : actual ? 'Codex is connected to a different account; reconnect the selected account' : 'The selected ChatGPT subscription is not connected; sign in to Codex', 'live_codex_account_read');
  if (!matched) return { provider_account, model_access: observation('failed', 'Model access was not verified because the selected provider account is not connected', 'live_codex_account_read') };
  const selected = selection.model?.replace(/^openai-codex\//, '');
  const model = selected ? live.models.find(item => item.id === selected || item.model === selected)
    : live.models.find(item => item.isDefault === true);
  const id = model?.model ?? model?.id;
  const validModel = typeof id === 'string' && /^[A-Za-z0-9][A-Za-z0-9./:_-]{0,127}$/.test(id) && model.hidden !== true;
  if (!validModel) return { provider_account, model_access: observation('failed', 'The selected model is absent from the live account catalog; choose an available model', 'live_codex_model_catalog') };
  const limit = live.limits?.rateLimitsByLimitId?.codex ?? live.limits?.rateLimits;
  const windows = [limit?.primary, limit?.secondary].filter(window => window && Number.isFinite(window.usedPercent) && window.usedPercent >= 0 && window.usedPercent <= 100);
  const exhausted = windows.some(window => window.usedPercent >= 100)
    || live.limits?.ordinaryUsageAllowed === false || limit?.spendControlReached === true;
  return { provider_account, model_access: observation(exhausted ? 'failed' : windows.length ? 'verified' : 'unknown', exhausted
    ? 'The selected Codex account has exhausted its current quota; wait for the provider reset'
    : windows.length ? `${selection.harness === 'omp' ? 'openai-codex/' : ''}${id}: live catalog and quota checks passed; a successful reply remains unverified`
    : `${selection.harness === 'omp' ? 'openai-codex/' : ''}${id} is available, but current account quota could not be checked; retry the provider check`, 'live_codex_catalog_and_quota') };
}
