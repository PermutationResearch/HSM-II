#!/usr/bin/env node
// Native results + canonical receipts/ledger; a successful turn is nonterminal.
import { join, resolve } from 'node:path';
import { homedir } from 'node:os';
import { fileURLToPath } from 'node:url';
import { uuid, digest, safeTool, toolName, privateRead, parseFlags, errorCode, outputPapercutIds, trustedCaptureRefs, savePrivateOutput, verifyGrantFile, REQUIRED_TOOLS, nativeSnapshot, CompanyReadClient } from './native-proof-common.mjs';

export function inspectTranscript(entries, chatId) {
  if (!Array.isArray(entries)) throw Error('invalid_transcript_shape');
  const nativeParts = new Set();
  const tools = entries.filter(entry => entry.role === 'assistant').flatMap(entry => (entry.parts ?? []).flatMap(part => {
    const tool = toolName(part);
    if (part.kind !== 'tool' || !REQUIRED_TOOLS.includes(tool)) return [];
    if (tool === 'company_os_papercut' && part.resolved === true && part.isError !== true && uuid(entry.id) && typeof part.id === 'string' && /^[a-zA-Z0-9._:#~-]{1,200}$/.test(part.id)) nativeParts.add(`${entry.id}/${part.id}`);
    return [{ message_id: uuid(entry.id) ? entry.id : null, tool, resolved: part.resolved === true, is_error: part.isError === true, output_sidecar_present: typeof part.outputRef === 'string', output_papercut_ids: typeof part.output === 'string' ? outputPapercutIds(part.output) : [], status: part.resolved === true ? part.isError === true ? 'error' : 'completed' : 'pending' }];
  }));
  return { tools, completedNativeCapturePartCount: nativeParts.size, native_errors: entries.flatMap(entry => (entry.parts ?? []).filter(part => part.kind === 'error').map(() => ({ message_id: uuid(entry.id) ? entry.id : null, status: 'error' }))), sidecar_plan: { trusted_completed_capture_refs: trustedCaptureRefs(entries, chatId).length } };
}
export function successfulActionReceipts(allowed, settled, runId) {
  const eligible = (allowed ?? []).filter(event => event.action === 'run_capability_action_allowed' && uuid(event.id) && event.payload?.schema === 'hsm.company_os.run_capability_action_receipt.v1' && event.payload.run_id === runId && event.payload.decision === 'allow' && event.payload.kind === 'mcp' && REQUIRED_TOOLS.includes(event.payload.tool_name) && uuid(event.payload.action_id) && uuid(event.payload.grant_id) && digest(event.payload.binding_digest));
  const receipts = eligible.map(allow => {
    const p = allow.payload;
    const settlement = (settled ?? []).find(event => event.action === 'run_capability_action_settled' && uuid(event.id) && event.payload?.schema === 'hsm.company_os.run_capability_action_settlement.v1' && event.payload.run_id === runId && event.payload.action_id === p.action_id && event.payload.grant_id === p.grant_id && event.payload.binding_digest === p.binding_digest);
    return { tool: p.tool_name, action_id: p.action_id, allow_event_id: allow.id, settlement_event_id: uuid(settlement?.id) ? settlement.id : null, outcome: settlement ? ['success', 'error', 'cancelled'].includes(settlement.payload.outcome) ? settlement.payload.outcome : 'unknown' : 'unsettled' };
  });
  return { receipts, captureActors: eligible.filter(event => event.payload.tool_name === 'company_os_papercut').map(event => event.actor) };
}
export function applyTwoCaptureChecks(report, nativeCount) {
  const successfulIds = new Set((report.action_receipts ?? []).filter(item => item.tool === 'company_os_papercut' && item.outcome === 'success').map(item => item.action_id).filter(uuid));
  const completedTurns = new Set((report.turn_receipts ?? []).filter(item => item.event_type === 'runtime_turn_completed' && item.receipt_kind === 'turn_nonterminal' && item.outcome === 'completed').map(item => item.event_id).filter(uuid));
  const occurrences = report.papercut?.matching_run_occurrences ?? [], occurrenceIds = new Set(occurrences.map(item => item.id).filter(uuid));
  report.counts = { distinct_completed_native_capture_parts: nativeCount, distinct_successful_capture_action_ids: successfulIds.size, distinct_completed_turn_receipts: completedTurns.size, distinct_target_papercut_run_occurrences: occurrenceIds.size, target_papercut_aggregate_count: report.papercut?.occurrence_count ?? null, target_papercut_history_total: report.papercut?.occurrence_total ?? null };
  report.checks.at_least_two_completed_native_captures = nativeCount >= 2;
  report.checks.at_least_two_distinct_successful_capture_actions = successfulIds.size >= 2;
  report.checks.at_least_two_completed_turn_receipts = completedTurns.size >= 2;
  report.checks.exact_two_target_papercut_run_occurrences = occurrenceIds.size === 2 && occurrences.length === 2;
  report.checks.target_papercut_count_and_history_total_two = report.papercut?.occurrence_count === 2 && report.papercut?.occurrence_total === 2 && report.papercut?.history_truncated === false;
  report.checks.all_matching_run_occurrence_actors_bound = occurrences.length > 0 && occurrences.every(item => item.actor_matches_admitted_principal === true || item.actor_matches_capture_authorization === true);
}
export function buildReadback({ companyId, runId, chatId, chat, entries = [], run, allowed = [], settled = [], turns = [], found, occurrencePage, grantVerification, fullOutputText, fetchedOutputs = [], audit, allowedTruncated = false, settlementTruncated = false, turnsTruncated = false }) {
  if (!uuid(companyId) || !uuid(runId) || !uuid(chatId)) throw Error('invalid_readback_identities');
  if (run && (run.id !== runId || run.company_id !== companyId)) throw Error('run_readback_identity_mismatch');
  const native = inspectTranscript(entries, chatId);
  const actions = successfulActionReceipts(allowed, settled, runId);
  const report = { schema: 'hsm.company_os.native_papercut_readback.v1', company_id: companyId, run_id: runId, chat_id: chatId, status: 'evidence_collected', tools: native.tools, native_errors: native.native_errors, sidecar_plan: native.sidecar_plan, audit: audit ?? { available: false, success_evidence: false }, action_receipts: actions.receipts, action_receipts_search_truncated: allowedTruncated || settlementTruncated, turn_receipts_search_truncated: turnsTruncated, checks: {} };
  report.checks.native_chat_identity_verified = chat?.id === chatId && chat.config?.harness === 'omp';
  if (run) report.run = { id: runId, company_id: companyId, task_id: uuid(run.task_id) ? run.task_id : null, status: ['running', 'success', 'error', 'aborted', 'cancelled', 'paused', 'waiting', 'settlement_pending'].includes(run.status) ? run.status : 'unknown', finished: Boolean(run.finished_at), finished_required_for_turn_proof: false, external_system: run.external_system === 'zeron-desktop' ? 'zeron-desktop' : 'other' };
  const taskLinkMode = uuid(run?.task_id) ? 'required' : run && run.task_id == null ? 'not_applicable' : 'unproven';
  report.task_link_check = { status: taskLinkMode, admitted_task_id: uuid(run?.task_id) ? run.task_id : null, absent_links_required: taskLinkMode === 'not_applicable' };
  report.turn_receipts = turns.filter(event => ['runtime_turn_completed', 'runtime_turn_failed', 'runtime_turn_cancelled'].includes(event.event_type) && event.payload?.schema === 'hsm.company_os.turn_receipt.v1' && event.payload.run_id === runId).map(event => ({ event_id: uuid(event.id) ? event.id : null, event_type: event.event_type, event_seq: Number.isInteger(event.event_seq) ? event.event_seq : null, receipt_kind: event.payload.receipt_kind === 'turn_nonterminal' ? 'turn_nonterminal' : 'other', turn_sequence: Number.isInteger(event.payload.turn_sequence) ? event.payload.turn_sequence : null, outcome: ['completed', 'failed', 'cancelled'].includes(event.payload.outcome) ? event.payload.outcome : 'unknown', tools: (event.payload.receipt?.tool_calls ?? []).map(value => safeTool(value) ?? safeTool(typeof value === 'string' ? value.split(':').at(-1) : undefined)).filter(Boolean) }));
  if (grantVerification) report.grant = grantVerification.report;
  report.checks.default_grant_not_proven = !grantVerification?.report?.signature_verified || grantVerification.report.required_tools_present !== true;
  if (typeof fullOutputText === 'string') { const ids = outputPapercutIds(fullOutputText); report.full_output = { available: true, papercut_ids: ids, expected_papercut_id_present: Boolean(found?.id && ids.includes(found.id)) }; }
  const fetchedIds = [...new Set(fetchedOutputs.flatMap(item => item.available && typeof item.text === 'string' ? outputPapercutIds(item.text) : []))];
  report.fetched_output = { attempted_refs: fetchedOutputs.length, unavailable_count: fetchedOutputs.filter(item => !item.available).length, papercut_ids: fetchedIds, expected_papercut_id_present: Boolean(found?.id && fetchedIds.includes(found.id)) };
  if (found) {
    if (!uuid(found.id) || found.company_id !== companyId) throw Error('papercut_identity_mismatch');
    const rows = occurrencePage?.occurrences ?? [], matching = rows.filter(row => row.run_id === runId);
    if (matching.some(row => !uuid(row.id) || row.company_id !== companyId || row.papercut_id !== found.id)) throw Error('occurrence_identity_mismatch');
    const admitted = grantVerification?.principal ?? (typeof run?.meta?.principal === 'string' ? run.meta.principal : undefined);
    report.papercut = { id: found.id, company_id: companyId, status: ['open', 'promoted', 'resolved'].includes(found.status) ? found.status : 'unknown', occurrence_count: Number.isInteger(found.occurrence_count) ? found.occurrence_count : null, occurrence_total: Number.isInteger(occurrencePage?.total) ? occurrencePage.total : null, history_truncated: !Number.isInteger(occurrencePage?.total) || occurrencePage.total > rows.length, matching_run_occurrences: matching.map(row => ({ id: row.id, company_id: companyId, papercut_id: found.id, run_id: runId, task_id: uuid(row.task_id) ? row.task_id : null, task_matches_admitted_run: uuid(run?.task_id) ? row.task_id === run.task_id : null, task_link_matches_admission: taskLinkMode === 'required' ? row.task_id === run.task_id : taskLinkMode === 'not_applicable' ? row.task_id == null : false, actor_matches_admitted_principal: admitted ? row.authenticated_actor === admitted : null, actor_matches_capture_authorization: actions.captureActors.length ? actions.captureActors.includes(row.authenticated_actor) : null })) };
    report.checks.canonical_run_link_present = matching.length > 0;
    report.checks.canonical_occurrence_actor_match = report.papercut.matching_run_occurrences.some(row => row.actor_matches_admitted_principal === true || row.actor_matches_capture_authorization === true);
    report.checks.all_matching_run_occurrence_task_links_bound = matching.length > 0 && report.papercut.matching_run_occurrences.every(row => row.task_link_matches_admission === true);
  }
  report.checks.native_capture_completed = native.tools.some(item => item.tool === 'company_os_papercut' && item.status === 'completed');
  report.checks.native_history_reads_completed = REQUIRED_TOOLS.slice(1).every(tool => native.tools.some(item => item.tool === tool && item.status === 'completed'));
  report.checks.capture_action_settled_success = actions.receipts.some(item => item.tool === 'company_os_papercut' && item.outcome === 'success');
  report.checks.history_read_actions_settled_success = REQUIRED_TOOLS.slice(1).every(tool => actions.receipts.some(item => item.tool === tool && item.outcome === 'success'));
  report.checks.completed_turn_receipt = report.turn_receipts.some(item => item.event_type === 'runtime_turn_completed' && item.receipt_kind === 'turn_nonterminal' && item.outcome === 'completed');
  report.checks.returned_papercut_id_match = Boolean(found?.id && (report.full_output?.expected_papercut_id_present || report.fetched_output.expected_papercut_id_present || native.tools.some(item => item.tool === 'company_os_papercut' && item.output_papercut_ids.includes(found.id))));
  applyTwoCaptureChecks(report, native.completedNativeCapturePartCount);
  const required = ['native_chat_identity_verified', 'native_history_reads_completed', 'history_read_actions_settled_success', 'returned_papercut_id_match', 'at_least_two_completed_native_captures', 'at_least_two_distinct_successful_capture_actions', 'at_least_two_completed_turn_receipts', 'exact_two_target_papercut_run_occurrences', 'target_papercut_count_and_history_total_two', 'all_matching_run_occurrence_actors_bound', 'all_matching_run_occurrence_task_links_bound'];
  report.two_capture_proof_ready = required.every(key => report.checks[key] === true) && report.checks.default_grant_not_proven === false && !report.action_receipts_search_truncated && !report.turn_receipts_search_truncated;
  // This checks evidence consistency. Authentic live mode and independently
  // established chat→run correlation must still be reported by the caller.
  if (report.two_capture_proof_ready) report.status = 'two_capture_evidence_consistent';
  return report;
}
function readAudit(authHome, runId) {
  try {
    const counts = {};
    for (const line of privateRead(join(authHome, 'company-os/runs', `${runId}.mcp.jsonl`)).trim().split('\n').filter(Boolean)) {
      const value = JSON.parse(line), tool = safeTool(value.tool);
      if (value.schema !== 'hsm.company_os.mcp_call_audit.v1' || value.run_id !== runId || !tool) throw Error('invalid_audit_record');
      counts[tool] = (counts[tool] ?? 0) + 1;
    }
    return { available: true, attempt_counts: counts, success_evidence: false };
  } catch (error) { if (error.code !== 'ENOENT') throw error; return { available: false, success_evidence: false }; }
}
async function liveEvidence(options) {
  const client = new CompanyReadClient(options), authorization = await client.verifyPrincipal();
  const native = await nativeSnapshot(options), value = await client.get(`/agent-runs/${options.runId}`);
  const allowedPage = await client.governance('run_capability_action_allowed', { maxPages: options.maxPages });
  const allowed = allowedPage.rows.filter(event => event.payload?.run_id === options.runId && REQUIRED_TOOLS.includes(event.payload?.tool_name));
  const actionIds = new Set(allowed.map(event => event.payload?.action_id).filter(uuid));
  if (actionIds.size > 100) throw Error('exact_matches_exceed_read_bound');
  const settled = []; let settlementTruncated = false;
  for (const actionId of actionIds) { const page = await client.governance('run_capability_action_settled', { subjectId: actionId, maxPages: options.maxPages }); settled.push(...page.rows); settlementTruncated ||= page.truncated; }
  const turns = []; let after = 0, through, turnsTruncated = true;
  for (let index = 0; index < 10; index++) {
    const query = new URLSearchParams({ after_seq: String(after), limit: '2000', ...(through === undefined ? {} : { through_seq: String(through) }) });
    const page = await client.get(`/agent-runs/${options.runId}/execution-events?${query}`);
    through ??= page.high_water_seq;
    turns.push(...(page.events ?? []));
    if (!(page.events?.length) || !Number.isInteger(page.last_seq) || page.last_seq <= after) { turnsTruncated = false; break; }
    after = page.last_seq;
    if (page.events.length < 2000 || after >= through) { turnsTruncated = false; break; }
  }
  let found, occurrencePage;
  if (options.papercutId) {
    for (let offset = 0; offset < 5000 && !found; offset += 500) {
      const page = await client.get(`/papercuts?limit=500&offset=${offset}`);
      found = page.papercuts?.find(item => item.id === options.papercutId);
      if ((page.papercuts?.length ?? 0) < 500) break;
    }
    if (!found) throw Error('target_papercut_not_found_in_bounded_inbox');
    occurrencePage = await client.get(`/papercuts/${options.papercutId}/occurrences?limit=500&offset=0`);
  }
  return { ...options, ...native, run: value.run, allowed, settled, allowedTruncated: allowedPage.truncated, settlementTruncated, turns, turnsTruncated, found, occurrencePage, fetchedOutputs: native.outputs, authorization };
}
async function main() {
  const flags = parseFlags(process.argv.slice(2), ['--company-id', '--chat-id', '--run-id', '--papercut-id', '--binding-file', '--bearer-file', '--repo-root', '--token-file', '--max-pages', '--fixture-file', '--auth-home', '--grant-file', '--public-key-file', '--transcript-file', '--tool-output-file', '--tool-output-save'], ['--help', '--read-live', '--fetch-tool-output']);
  if (flags.has('--help')) { console.log('Usage: node native-run-readback.mjs --company-id UUID --chat-id UUID --run-id UUID --papercut-id UUID --binding-file /absolute/worker.env --bearer-file /absolute/service.bearer --read-live [--grant-file PATH --public-key-file PATH] [--fetch-tool-output --tool-output-save /absolute/owner-only/new-file]\nOffline: supply --fixture-file /absolute/private-fixture.json or --transcript-file PATH. No live calls without --read-live. Exit 0 means extraction completed; inspect two_capture_proof_ready and evidence_mode. No credentials are refreshed.'); return; }
  const companyId = flags.get('--company-id'), chatId = flags.get('--chat-id'), runId = flags.get('--run-id'), papercutId = flags.get('--papercut-id');
  if (![companyId, chatId, runId].every(uuid) || (papercutId && !uuid(papercutId))) throw Error('invalid_identities');
  const fixtureFile = flags.get('--fixture-file');
  if (fixtureFile && flags.has('--read-live')) throw Error('choose_live_or_offline_fixture');
  if (flags.has('--fetch-tool-output') && !flags.has('--read-live')) throw Error('live_read_required_for_sidecar_fetch');
  if (flags.has('--tool-output-save') && (!flags.has('--fetch-tool-output') || !papercutId)) throw Error('saving_requires_fetched_expected_output');
  const authHome = flags.get('--auth-home') ?? join(homedir(), '.hsmii'), maxPages = Number(flags.get('--max-pages') ?? 50);
  if (!Number.isInteger(maxPages) || maxPages < 1 || maxPages > 100) throw Error('invalid_read_bound');
  const options = { companyId, chatId, runId, papercutId, bindingFile: flags.get('--binding-file'), bearerFile: flags.get('--bearer-file'), repoRoot: flags.get('--repo-root'), tokenFile: flags.get('--token-file'), maxPages, fetchToolOutput: flags.has('--fetch-tool-output') };
  let evidence = { ...options, entries: [] };
  if (fixtureFile) { const value = JSON.parse(privateRead(fixtureFile, 8 * 1024 * 1024)); if (value.schema !== 'hsm.company_os.native_papercut_readback_fixture.v1') throw Error('invalid_fixture_schema'); evidence = { ...value, ...options }; }
  if (flags.has('--transcript-file')) { const value = JSON.parse(privateRead(flags.get('--transcript-file'), 8 * 1024 * 1024)); evidence.entries = Array.isArray(value) ? value : value.reset ?? value.entries; }
  if (flags.has('--read-live')) evidence = await liveEvidence(options);
  // Only actual cryptographic verification can mark a supplied grant verified.
  delete evidence.grantVerification;
  if (flags.has('--grant-file')) evidence.grantVerification = verifyGrantFile(flags.get('--grant-file'), flags.get('--public-key-file') ?? join(authHome, 'company-os-run-capability-signing.pub'), companyId, runId);
  evidence.audit = fixtureFile ? { available: false, success_evidence: false } : readAudit(authHome, runId);
  let outputFileUnavailable = false;
  if (flags.has('--tool-output-file')) { try { evidence.fullOutputText = privateRead(flags.get('--tool-output-file')); } catch { outputFileUnavailable = true; } }
  const report = buildReadback(evidence);
  report.evidence_mode = flags.has('--read-live') ? 'authenticated_native_and_canonical_read' : fixtureFile ? 'offline_fixture' : 'local_evidence_only';
  if (evidence.authorization) report.read_authorization = evidence.authorization;
  if (outputFileUnavailable) report.full_output = { available: false, papercut_ids: [], expected_papercut_id_present: false };
  if (flags.has('--tool-output-save')) {
    const matching = (evidence.fetchedOutputs ?? []).find(item => item.available && outputPapercutIds(item.text).includes(papercutId));
    report.fetched_output.evidence_saved = false;
    if (matching) { try { savePrivateOutput(flags.get('--tool-output-save'), matching.text); report.fetched_output.evidence_saved = true; } catch { report.fetched_output.evidence_save_refused = true; } }
  }
  console.log(JSON.stringify(report, null, 2));
}
if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main().catch(error => { console.error(JSON.stringify({ schema: 'hsm.company_os.native_papercut_readback.v1', status: 'incomplete', reason_code: errorCode(error) })); process.exitCode = 1; });
