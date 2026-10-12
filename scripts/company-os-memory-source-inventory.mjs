#!/usr/bin/env node
// Operator-private, bounded read-only inventory. No source labels grant adapter proof.
import { createHash } from 'node:crypto';
import { readFile, open } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { resolve } from 'node:path';
import { parseArgs } from 'node:util';

const MAX_BYTES = 2 * 1024 * 1024;
const ROW_LIMIT = 500;
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const STATES = new Set(['queued', 'extracting', 'chunked', 'summarized', 'indexed', 'retry_waiting', 'failed', 'dead_letter']);
const sha = value => createHash('sha256').update(value).digest('hex');
const ROOT = resolve(fileURLToPath(new URL('..', import.meta.url)));

function id(value) {
  if (typeof value !== 'string' || !UUID.test(value) || /^0{8}-0{4}-0{4}-0{4}-0{12}$/.test(value)) throw new Error('invalid_record_identity');
  return value.toLowerCase();
}
function optionalId(value) { return value == null ? null : id(value); }
function timestamp(value) {
  return typeof value === 'string' && Number.isFinite(Date.parse(value)) ? new Date(value).toISOString() : null;
}
function boundRows(rows) {
  if (!Array.isArray(rows) || rows.length > ROW_LIMIT) throw new Error('invalid_or_unbounded_record_list');
  return rows;
}
function tenant(row, company) {
  if (id(row?.company_id) !== company) throw new Error('tenant_binding_refused');
}
function provenance(row) {
  return {
    source_label_sha256: typeof row.source === 'string' ? sha(row.source) : null,
    source_uri_sha256: typeof row.source_uri === 'string' ? sha(row.source_uri) : null,
    actor_sha256: typeof row.written_by === 'string' ? sha(row.written_by) : null,
    policy_version_sha256: typeof row.policy_version === 'string' ? sha(row.policy_version) : null,
    run_id: optionalId(row.run_id),
    scope: ['shared', 'agent', 'project', 'broadcast'].includes(row.scope) ? row.scope : null,
    created_at: timestamp(row.created_at),
    updated_at: timestamp(row.updated_at),
  };
}

const ADAPTERS = [
  { family: 'documents', availability: 'implemented_manual_capture', runtime_state: 'not_observed', authority: 'governed ingest; generated claims still require review', sources: ['src/company_os/memory_engine.rs'], anchors: ['enum IngestSourceKind', 'post_ingest_file', 'post_ingest_web', 'post_ingest_audio', 'post_ingest_image'], routes: ['memory/ingest/file', 'memory/ingest/web', 'memory/ingest/audio', 'memory/ingest/image'] },
  { family: 'connector_artifacts', availability: 'unavailable', runtime_state: 'no_verified_capture_adapter', authority: 'connector accounts or caller source labels do not establish memory capture', sources: ['src/company_os/connectors.rs'], anchors: [], routes: [] },
  { family: 'tasks', availability: 'conditional_generated_candidate', runtime_state: 'feature_flag_and_successful_run_required', authority: 'task_memory_auto_promote_enabled gates task completion candidate capture; not automatic verified publication', sources: ['src/company_os/http_worker.rs', 'src/company_os/memory_arbitrator.rs'], anchors: ['task_memory_auto_promote_enabled', 'MemoryWriteRequest::shared_task_completion'], routes: [] },
  { family: 'decisions', availability: 'unavailable', runtime_state: 'no_verified_capture_adapter', authority: 'decision ledger records are not automatically Company memory', sources: ['src/company_os/memory_arbitrator.rs'], anchors: [], routes: [] },
  { family: 'playbooks', availability: 'partial_reviewed_store_promotion', runtime_state: 'general_playbook_capture_unavailable', authority: 'roodb/ladybug store promotion exists; arbitrary playbook labels do not prove that adapter ran', sources: ['src/company_os/store_promotion.rs'], anchors: ['MemoryWriteRequest::store_promotion_roodb', 'MemoryWriteRequest::store_promotion_ladybug'], routes: [] },
  { family: 'explicit_saves', availability: 'implemented_governed_save', runtime_state: 'not_observed', authority: 'host-attested human assertion or retained candidate; only reviewed revision is verified evidence', sources: ['src/company_os/company_memory.rs'], anchors: ['MemoryWriteRequest::http_create', 'attested_human_assertion'], routes: ['memory'] },
];

async function adapterInventory(root) {
  const result = [];
  for (const declaration of ADAPTERS) {
    const sourceDigests = [];
    let combined = '';
    for (const path of declaration.sources) {
      try {
        const bytes = await readFile(resolve(root, path));
        sourceDigests.push({ path, sha256: sha(bytes) });
        combined += bytes.toString('utf8');
      } catch { sourceDigests.push({ path, status: 'unavailable' }); }
    }
    const anchorsPresent = declaration.anchors.every(anchor => combined.includes(anchor));
    result.push({ ...declaration, source_digests: sourceDigests, availability: anchorsPresent ? declaration.availability : 'unavailable_source_wiring', source_wiring_observed: anchorsPresent && declaration.anchors.length > 0 });
  }
  return result;
}

async function getJson(fetchImpl, url, bearer, principal) {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 15_000);
  try {
    const headers = { 'x-hsm-principal-token': principal, accept: 'application/json' };
    if (bearer) headers.authorization = `Bearer ${bearer}`;
    const response = await fetchImpl(url, { headers, redirect: 'manual', signal: controller.signal });
    if (response.status !== 200) throw new Error(`canonical_http_${response.status}`);
    const length = Number(response.headers.get('content-length'));
    if (length > MAX_BYTES) throw new Error('response_size_refused');
    const chunks = [];
    let total = 0;
    for await (const chunk of response.body) {
      total += chunk.byteLength;
      if (total > MAX_BYTES) { controller.abort(); throw new Error('response_size_refused'); }
      chunks.push(Buffer.from(chunk));
    }
    try { return JSON.parse(Buffer.concat(chunks).toString('utf8')); } catch { throw new Error('invalid_canonical_json'); }
  } catch (error) {
    if (/^(canonical_http_\d+|response_size_refused|invalid_canonical_json)$/.test(error.message)) throw error;
    throw new Error('canonical_read_unavailable');
  } finally { clearTimeout(timer); }
}

export async function collectSourceInventory({ apiUrl, companyId, principalToken, bearerToken = '', root = ROOT, fetchImpl = fetch }) {
  const company = id(companyId);
  if (typeof principalToken !== 'string' || !principalToken.trim()) throw new Error('selected_company_principal_required');
  const api = new URL(apiUrl);
  if (!['http:', 'https:'].includes(api.protocol) || api.username || api.password || api.search || api.hash || !['', '/'].includes(api.pathname)) throw new Error('invalid_api_origin');
  if (api.protocol === 'http:' && !['127.0.0.1', 'localhost', '[::1]'].includes(api.hostname)) throw new Error('plaintext_remote_api_refused');
  const families = await adapterInventory(root);
  const reads = [];
  const records = { artifacts: [], pending_candidates: [], current_entries: [] };
  const routes = [
    ['artifacts', `memory/artifacts?limit=${ROW_LIMIT}`, 'artifacts'],
    ['pending_candidates', 'memory-candidates', 'candidates'],
    ['current_entries', 'memory?scope=all&latest_only=true', 'entries'],
  ];
  for (const [kind, route, key] of routes) {
    const started = performance.now();
    try {
      const value = await getJson(fetchImpl, `${api.origin}/api/company/companies/${company}/${route}`, bearerToken, principalToken);
      const rows = boundRows(value[key]);
      const projected = rows.map(wrapper => {
        const row = kind === 'pending_candidates' ? wrapper.candidate : wrapper;
        tenant(row, company);
        if (kind === 'artifacts') return { artifact_id: id(row.id), memory_id: optionalId(row.memory_id), parent_artifact_id: optionalId(row.parent_artifact_id), state: STATES.has(row.extraction_status) ? row.extraction_status : 'unrecognized', source_type_label_sha256: typeof row.source_type === 'string' ? sha(row.source_type) : null, checksum: typeof row.checksum === 'string' && /^[a-f0-9]{64}$/i.test(row.checksum) ? row.checksum.toLowerCase() : null, ...provenance(row) };
        if (kind === 'pending_candidates') return { candidate_id: id(row.candidate_id), state: 'pending_review', ...provenance(row) };
        return { memory_id: id(row.id), state: row.evidence_state === 'verified' ? 'verified_revision' : 'asserted', revision_id: optionalId(row.revision_id), ...provenance(row) };
      });
      records[kind] = projected;
      const cap = kind === 'artifacts' ? 500 : kind === 'pending_candidates' ? 100 : 200;
      reads.push({ kind, status: 'observed', http_status: 200, latency_ms: performance.now() - started, observed_rows: rows.length, at_response_cap: rows.length >= cap, complete_population: false });
    } catch (error) {
      // Never return raw API errors, missing/foreign source names, tokens or URLs.
      reads.push({ kind, status: 'unavailable', reason_code: /^(tenant_binding_refused|invalid_record_identity|invalid_or_unbounded_record_list|canonical_http_\d+|response_size_refused|invalid_canonical_json|canonical_read_unavailable)$/.test(error.message) ? error.message : 'invalid_canonical_record', latency_ms: performance.now() - started });
    }
  }
  return {
    schema: 'hsm.company_os.memory_source_inventory.v1',
    audience: 'operator_private',
    company_id: company,
    observed_at: new Date().toISOString(),
    api_origin_sha256: sha(api.origin),
    authorization: 'existing canonical API principal checks; no additional source-metadata permission granted by this collector',
    limitations: ['bounded current-entry and pending-candidate samples; omissions are not evidence that a source does not exist', 'source labels and actor hashes are recorded provenance, not proof that a source-family adapter ran', 'source-metadata permission separation and representative ingestion coverage require independent evidence'],
    source_families: families,
    canonical_reads: reads,
    records,
    all_reads_observed: reads.every(read => read.status === 'observed'),
    maturity_gate_passed: false,
  };
}

async function main() {
  const { values } = parseArgs({ options: { 'api-url': { type: 'string' }, 'company-id': { type: 'string' }, output: { type: 'string' } }, strict: true });
  if (!values['api-url'] || !values['company-id'] || !values.output || !values.output.startsWith('/')) throw new Error('requires_api_origin_company_uuid_and_fresh_absolute_output');
  const report = await collectSourceInventory({ apiUrl: values['api-url'], companyId: values['company-id'], principalToken: process.env.HSM_COMPANY_PRINCIPAL_TOKEN, bearerToken: process.env.HSM_COMPANY_API_BEARER_TOKEN });
  const file = await open(values.output, 'wx', 0o600);
  try { await file.writeFile(`${JSON.stringify(report, null, 2)}\n`); } finally { await file.close(); }
  process.stdout.write(`Memory source inventory: ${report.all_reads_observed ? 'observed' : 'incomplete'}; private report saved.\n`);
  if (!report.all_reads_observed) process.exitCode = 1;
}
if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main().catch(() => { process.stderr.write('Memory source inventory refused or unavailable; no credentials or API diagnostics were printed.\n'); process.exitCode = 1; });
