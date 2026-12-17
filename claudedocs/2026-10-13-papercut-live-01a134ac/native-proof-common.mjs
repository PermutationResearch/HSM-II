// Shared read-only mechanics. Imported offline without loading credentials or WS.
import { constants, openSync, fstatSync, readFileSync, closeSync, lstatSync, writeFileSync } from 'node:fs';
import { createHash, createPublicKey, verify } from 'node:crypto';
import { createRequire } from 'node:module';
import { join, dirname, isAbsolute, resolve } from 'node:path';
import { homedir } from 'node:os';
import { fileURLToPath } from 'node:url';

export const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
export const REQUIRED_TOOLS = ['company_os_papercut', 'company_os_list_papercuts', 'company_os_list_papercut_occurrences'];
export const uuid = value => typeof value === 'string' && /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i.test(value);
export const digest = value => typeof value === 'string' && /^sha256:[a-f0-9]{64}$/.test(value);
export const safeTool = value => typeof value === 'string' && /^company_os_[a-z0-9_-]{1,128}$/.test(value) ? value : undefined;
export function privateRead(path, maxBytes = 1024 * 1024) {
  if (!isAbsolute(path)) throw Error('private_path_must_be_absolute');
  const fd = openSync(path, constants.O_RDONLY | constants.O_NOFOLLOW);
  try {
    const stat = fstatSync(fd);
    if (!stat.isFile() || stat.uid !== process.geteuid() || (stat.mode & 0o777) !== 0o600 || stat.size > maxBytes) throw Error('unsafe_private_file');
    return readFileSync(fd, 'utf8');
  } finally { closeSync(fd); }
}
export function parseFlags(argv, values, booleans = ['--help', '--read-live']) {
  const flags = new Map();
  for (let index = 0; index < argv.length; index++) {
    const name = argv[index];
    if (flags.has(name)) throw Error('duplicate_option');
    if (booleans.includes(name)) flags.set(name, true);
    else if (values.includes(name) && argv[index + 1] && !argv[index + 1].startsWith('--')) flags.set(name, argv[++index]);
    else throw Error('invalid_option');
  }
  return flags;
}
export function errorCode(error) {
  if (error?.code === 'ENOENT') return 'evidence_file_missing';
  return /^(?:canonical_GET_HTTP_\d{3}|[a-z_]{3,80})$/.test(error?.message ?? '') ? error.message : 'evidence_read_failed';
}
export function nativeActionId(runId, toolCallId) {
  if (!uuid(runId) || typeof toolCallId !== 'string') throw Error('invalid_native_action_identity');
  const namespace = Buffer.from(runId.replaceAll('-', ''), 'hex');
  // Python call_id trims and keeps 256 Unicode codepoints, not UTF-16 units.
  const id = [...toolCallId.trim()].slice(0, 256).join('');
  const bytes = createHash('sha1').update(namespace).update('hsm.native-action.v1\0' + id, 'utf8').digest().subarray(0, 16);
  bytes[6] = (bytes[6] & 15) | 80; bytes[8] = (bytes[8] & 63) | 128;
  const hex = bytes.toString('hex');
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}
export function toolName(part) {
  if (part?.call?.kind !== 'mcp' || part.call.server !== 'company-os') return undefined;
  const name = part?.call?.tool ?? part?.call?.name;
  return safeTool(name) ?? safeTool(typeof name === 'string' ? name.split('__').at(-1) : undefined);
}
export function outputPapercutIds(text) {
  const ids = new Set();
  function visit(value, depth = 0) {
    if (depth > 8 || value === null) return;
    if (typeof value === 'string') {
      if (value.length > 1024 * 1024) return;
      try { visit(JSON.parse(value.trim()), depth + 1); } catch {
        if (!value.includes('### Canonical data')) return;
        const section = value.slice(value.indexOf('### Canonical data'));
        for (const match of section.matchAll(/```json\r?\n([\s\S]*?)\r?\n```/g)) {
          try { visit(JSON.parse(match[1]), depth + 1); } catch { /* Truncation stays unproven. */ }
        }
      }
    } else if (Array.isArray(value)) value.slice(0, 500).forEach(item => visit(item, depth + 1));
    else if (typeof value === 'object') {
      if (value.isError === true || (value.schema === 'hsm.company_os.result.v1' && (value.outcome?.state !== 'succeeded' || value.bounds?.truncated === true))) return;
      if (uuid(value.papercut_id)) ids.add(value.papercut_id);
      if (uuid(value.papercut?.id)) ids.add(value.papercut.id);
      for (const key of ['papercut', 'data', 'value', 'result', 'structuredContent', 'content', 'text']) if (key in value) visit(value[key], depth + 1);
    }
  }
  visit(text);
  return [...ids];
}
export function trustedCaptureRefs(entries, chatId) {
  if (!uuid(chatId)) return [];
  return [...new Set((entries ?? []).filter(entry => entry.role === 'assistant').flatMap(entry => (entry.parts ?? []).filter(part => part.kind === 'tool' && toolName(part) === 'company_os_papercut' && part.resolved === true && part.isError !== true && typeof part.id === 'string' && /^[a-zA-Z0-9._:#~-]{1,200}$/.test(part.id) && part.outputRef === `${chatId}/${part.id}`).map(part => part.outputRef)))].slice(-3);
}
export function savePrivateOutput(path, text) {
  if (!isAbsolute(path)) throw Error('output_path_must_be_absolute');
  const parent = lstatSync(dirname(path));
  if (!parent.isDirectory() || parent.isSymbolicLink() || parent.uid !== process.geteuid() || (parent.mode & 0o777) !== 0o700) throw Error('unsafe_output_directory');
  const fd = openSync(path, constants.O_WRONLY | constants.O_CREAT | constants.O_EXCL | constants.O_NOFOLLOW, 0o600);
  try { writeFileSync(fd, text, 'utf8'); } finally { closeSync(fd); }
}
export function verifyGrantFile(path, publicKeyFile, companyId, runId) {
  const parent = lstatSync(dirname(path));
  if (!parent.isDirectory() || parent.isSymbolicLink() || parent.uid !== process.geteuid() || (parent.mode & 0o777) !== 0o700) throw Error('unsafe_grant_directory');
  const grant = JSON.parse(privateRead(path, 16 * 1024));
  if (grant.schema !== 'hsm.company_os.run_grant_file.v1' || grant.company_id !== companyId || grant.run_id !== runId) throw Error('grant_identity_mismatch');
  const payload = Buffer.from(grant.payload, 'base64url'), claims = JSON.parse(payload.toString('utf8'));
  const encodedKey = privateRead(publicKeyFile).trim();
  if (!encodedKey.startsWith('base64:')) throw Error('unsupported_verifying_key_format');
  const rawKey = Buffer.from(encodedKey.slice(7), 'base64');
  if (rawKey.length !== 32) throw Error('invalid_verifying_key_size');
  const key = createPublicKey({ key: Buffer.concat([Buffer.from('302a300506032b6570032100', 'hex'), rawKey]), type: 'spki', format: 'der' });
  const signed = Buffer.concat([Buffer.from('hsm.company_os.run_capability_grant.v1\0'), payload]);
  if (!verify(null, signed, key, Buffer.from(grant.signature, 'base64url'))) throw Error('invalid_grant_signature');
  if (claims.schema !== 'hsm.company_os.run_capability_grant.v1' || claims.company_id !== companyId || claims.run_id !== runId || !uuid(claims.grant_id) || claims.delegable !== false || !Number.isInteger(claims.issued_at_unix) || !Number.isInteger(claims.expires_at_unix) || claims.expires_at_unix <= claims.issued_at_unix || claims.expires_at_unix - claims.issued_at_unix > 3600) throw Error('signed_claims_invalid');
  const tools = (claims.mcp_tools ?? []).map(safeTool).filter(Boolean);
  // Principal remains internal for actor comparison; never serialize claims.
  return { principal: claims.principal, report: { signature_verified: true, grant_id: claims.grant_id, company_id: companyId, run_id: runId, task_id: uuid(claims.task_id) ? claims.task_id : null, tools, required_tools_present: REQUIRED_TOOLS.every(tool => tools.includes(tool)), delegable: false, currently_unexpired: claims.expires_at_unix > Date.now() / 1000 } };
}
async function boundedJson(response, maxBytes = 4 * 1024 * 1024) {
  const chunks = []; let length = 0;
  for await (const chunk of response.body ?? []) {
    length += chunk.length;
    if (length > maxBytes) throw Error('canonical_response_too_large');
    chunks.push(chunk);
  }
  return JSON.parse(Buffer.concat(chunks).toString('utf8'));
}
export class CompanyReadClient {
  constructor({ companyId, bindingFile, bearerFile }) {
    if (!uuid(companyId) || !bindingFile || !bearerFile) throw Error('exact_protected_auth_files_required');
    const fields = Object.fromEntries(privateRead(bindingFile).split('\n').filter(line => line.includes('=')).map(line => { const i = line.indexOf('='); return [line.slice(0, i), line.slice(i + 1).trim()]; }));
    if (fields.HSM_COMPANY_ID !== companyId || !fields.HSM_PRINCIPAL_TOKEN || !fields.HSM_PRINCIPAL) throw Error('exact_worker_binding_required');
    this.companyId = companyId; this.principal = fields.HSM_PRINCIPAL;
    this.headers = { authorization: `Bearer ${privateRead(bearerFile).split('\n')[0].trim()}`, 'x-hsm-principal-token': fields.HSM_PRINCIPAL_TOKEN, 'x-hsm-principal-company-id': companyId };
  }
  async get(suffix) {
    if (!suffix.startsWith('/') || suffix.startsWith('//')) throw Error('invalid_canonical_read_path');
    const response = await fetch(`http://127.0.0.1:3847/api/company/companies/${this.companyId}${suffix}`, { headers: this.headers, redirect: 'error', signal: AbortSignal.timeout(10000) });
    if (!response.ok) throw Error(`canonical_GET_HTTP_${response.status}`);
    return boundedJson(response);
  }
  async verifyPrincipal() {
    const session = await this.get('/work-packages/principal-session');
    if (session.company_id !== this.companyId || session.principal_kind !== 'company_agent' || session.principal !== this.principal) throw Error('exact_worker_identity_refused');
    return { source: 'exact_explicit_worker_binding', principal_session_verified: true, worker_identity_verified: true, expiry: Number.isNaN(Date.parse(session.expires_at ?? '')) ? null : new Date(session.expires_at).toISOString() };
  }
  async governance(action, { subjectId, maxPages = 50 } = {}) {
    if (!/^[a-z_]+$/.test(action) || (subjectId && !uuid(subjectId)) || !Number.isInteger(maxPages) || maxPages < 1 || maxPages > 100) throw Error('invalid_governance_read_bound');
    const rows = []; let before;
    for (let index = 0; index < maxPages; index++) {
      const query = new URLSearchParams({ action, limit: '200', ...(subjectId ? { subject_id: subjectId } : {}), ...(before ? { before } : {}) });
      const page = await this.get(`/governance/events?${query}`);
      rows.push(...(page.events ?? [])); before = page.next_before;
      if (!before) return { rows, truncated: false };
    }
    return { rows, truncated: true };
  }
}
export async function nativeSnapshot({ chatId, repoRoot = REPO_ROOT, tokenFile = join(homedir(), '.company-os-desktop/rpc-token'), fetchToolOutput = false }) {
  if (!uuid(chatId)) throw Error('invalid_chat_identity');
  const require = createRequire(import.meta.url), WS = require(join(repoRoot, 'external/company-os-desktop/edge/node_modules/ws'));
  const token = privateRead(tokenFile).trim();
  return new Promise((resolveSnapshot, reject) => {
    const ws = new WS('ws://127.0.0.1:27654', { headers: { 'x-company-os-rpc-token': token }, handshakeTimeout: 5000 });
    const snapshot = { outputs: [] }; let finishing = false, fetching = false;
    const pending = new Map(), timer = setTimeout(() => finish(Error('native_read_timeout')), 20000);
    function finish(error) {
      if (finishing) return; finishing = true; clearTimeout(timer);
      const deadline = setTimeout(() => ws.terminate(), 1000);
      ws.once('close', () => { clearTimeout(deadline); error ? reject(error) : resolveSnapshot(snapshot); });
      ws.close();
    }
    ws.on('error', () => finish(Error('native_rpc_unavailable')));
    ws.on('open', () => {
      ws.send(JSON.stringify({ id: 1, method: 'WatchChats', params: {} }));
      ws.send(JSON.stringify({ id: 2, method: 'WatchDocMessages', params: { chatId } }));
      ws.send(JSON.stringify({ id: 3, method: 'WatchSessions', params: {} }));
    });
    ws.on('message', raw => {
      if (raw.length > 8 * 1024 * 1024) return finish(Error('native_response_too_large'));
      let value; try { value = JSON.parse(raw); } catch { return finish(Error('native_response_invalid')); }
      if (pending.has(value.id)) {
        const ref = pending.get(value.id); pending.delete(value.id);
        snapshot.outputs.push({ ref, available: !('err' in value) && typeof value.ok?.text === 'string' && Buffer.byteLength(value.ok.text) <= 1024 * 1024, text: typeof value.ok?.text === 'string' && Buffer.byteLength(value.ok.text) <= 1024 * 1024 ? value.ok.text : undefined });
        if (!pending.size) finish(); return;
      }
      if ('err' in value) return finish(Error('native_rpc_refused'));
      if (value.id === 1 && value.item) {
        snapshot.chat = (Array.isArray(value.item) ? value.item : Object.values(value.item)).find(row => row.id === chatId) ?? null;
        snapshot.chatReceived = true;
      }
      if (value.id === 2 && Array.isArray(value.item?.reset)) snapshot.entries = value.item.reset;
      if (value.id === 3 && value.item) snapshot.sessions = (Array.isArray(value.item) ? value.item : Object.values(value.item)).filter(row => row.chatId === chatId);
      if (snapshot.chatReceived && snapshot.entries && snapshot.sessions && !fetching) {
        fetching = true;
        if (!fetchToolOutput) return finish();
        const refs = trustedCaptureRefs(snapshot.entries, chatId);
        if (!refs.length) return finish();
        refs.forEach((blobRef, index) => { const id = 100 + index; pending.set(id, blobRef); ws.send(JSON.stringify({ id, method: 'FetchToolBlob', params: { blobRef } })); });
      }
    });
  });
}
