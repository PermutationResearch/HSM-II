#!/usr/bin/env node
// Exact OMP health-call correlation. No time/latest/session-file fallback.
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { uuid, digest, nativeActionId, privateRead, parseFlags, errorCode, nativeSnapshot, CompanyReadClient } from './native-proof-common.mjs';

export function correlateEvidence({ companyId, chatId, chat, entries, allowed, settled, allowedTruncated = false, settlementTruncated = false }) {
  if (!uuid(companyId) || !uuid(chatId)) throw Error('invalid_correlation_identities');
  const result = {
    schema: 'hsm.company_os.native_run_correlation.v1', company_id: companyId, chat_id: chatId,
    status: 'unproven', correlation: { omp_path_verified: false, completed_health_parts: 0, exact_allowed_action_matches: 0, successful_same_action_settlements: 0, uniquely_one_run: false, pagination_complete: !allowedTruncated && !settlementTruncated },
    matched_run_ids: [], successful_action_ids: [], allow_receipt_ids: [], settlement_receipt_ids: [],
  };
  if (chat?.id !== chatId || chat.config?.harness !== 'omp') return { ...result, reason_code: 'unsupported_or_unverified_harness' };
  result.correlation.omp_path_verified = true;
  const partIds = new Set((entries ?? []).filter(entry => entry.role === 'assistant').flatMap(entry => (entry.parts ?? []).filter(part => part.kind === 'tool' && part.resolved === true && part.isError !== true && part.call?.kind === 'mcp' && part.call?.server === 'company-os' && part.call?.tool === 'company_os_health' && typeof part.id === 'string' && part.id.trim().length > 0 && [...part.id].length <= 256 && !/[\x00-\x1f\x7f]/.test(part.id)).map(part => part.id)));
  result.correlation.completed_health_parts = partIds.size;
  const matches = (allowed ?? []).filter(event => {
    const p = event.payload;
    return event.action === 'run_capability_action_allowed' && uuid(event.id) && p?.schema === 'hsm.company_os.run_capability_action_receipt.v1' && p.decision === 'allow' && p.kind === 'mcp' && p.tool_name === 'company_os_health' && uuid(p.run_id) && uuid(p.action_id) && uuid(p.grant_id) && digest(p.binding_digest) && [...partIds].some(partId => nativeActionId(p.run_id, partId) === p.action_id);
  });
  const runs = new Set(matches.map(event => event.payload.run_id));
  result.matched_run_ids = [...runs];
  result.correlation.exact_allowed_action_matches = new Set(matches.map(event => event.payload.action_id)).size;
  result.correlation.uniquely_one_run = runs.size === 1;
  const successes = [];
  for (const allow of matches) {
    const p = allow.payload;
    const settlement = (settled ?? []).find(event => event.action === 'run_capability_action_settled' && uuid(event.id) && event.payload?.schema === 'hsm.company_os.run_capability_action_settlement.v1' && event.payload.run_id === p.run_id && event.payload.action_id === p.action_id && event.payload.grant_id === p.grant_id && event.payload.binding_digest === p.binding_digest && event.payload.outcome === 'success');
    if (settlement) successes.push({ action: p.action_id, allow: allow.id, settled: settlement.id });
  }
  result.successful_action_ids = [...new Set(successes.map(value => value.action))];
  result.allow_receipt_ids = [...new Set(successes.map(value => value.allow))];
  result.settlement_receipt_ids = [...new Set(successes.map(value => value.settled))];
  result.correlation.successful_same_action_settlements = result.successful_action_ids.length;
  if (!result.correlation.pagination_complete) result.reason_code = 'bounded_read_truncated';
  else if (!partIds.size) result.reason_code = 'completed_health_tool_part_absent';
  else if (!runs.size) result.reason_code = 'exact_action_match_absent';
  else if (runs.size !== 1) result.reason_code = 'ambiguous_exact_run_matches';
  else if (!successes.length) result.reason_code = 'matching_success_settlement_absent';
  else { result.status = 'correlated'; result.run_id = [...runs][0]; }
  return result;
}

async function liveEvidence(options) {
  const client = new CompanyReadClient(options);
  await client.verifyPrincipal();
  const native = await nativeSnapshot(options);
  if (native.chat?.config?.harness !== 'omp') return { ...options, ...native, allowed: [], settled: [] };
  const allowedPage = await client.governance('run_capability_action_allowed', { maxPages: options.maxPages });
  const preliminary = correlateEvidence({ ...options, ...native, allowed: allowedPage.rows, settled: [], allowedTruncated: allowedPage.truncated });
  const settled = []; let settlementTruncated = false;
  const partIds = new Set(native.entries.filter(entry => entry.role === 'assistant').flatMap(entry => (entry.parts ?? []).filter(part => part.kind === 'tool' && part.resolved === true && part.isError !== true && part.call?.kind === 'mcp' && part.call?.server === 'company-os' && part.call?.tool === 'company_os_health').map(part => part.id)).filter(id => typeof id === 'string'));
  const actionIds = new Set(allowedPage.rows.filter(event => event.payload?.tool_name === 'company_os_health' && uuid(event.payload?.run_id) && uuid(event.payload?.action_id) && preliminary.matched_run_ids.includes(event.payload.run_id) && [...partIds].some(id => nativeActionId(event.payload.run_id, id) === event.payload.action_id)).map(event => event.payload.action_id));
  if (actionIds.size > 100) throw Error('exact_matches_exceed_read_bound');
  for (const actionId of actionIds) {
    const page = await client.governance('run_capability_action_settled', { subjectId: actionId, maxPages: options.maxPages });
    settled.push(...page.rows); settlementTruncated ||= page.truncated;
  }
  return { ...options, ...native, allowed: allowedPage.rows, settled, allowedTruncated: allowedPage.truncated, settlementTruncated };
}
async function main() {
  const flags = parseFlags(process.argv.slice(2), ['--company-id', '--chat-id', '--binding-file', '--bearer-file', '--repo-root', '--token-file', '--max-pages', '--fixture-file']);
  if (flags.has('--help')) {
    console.log('Usage: node native-run-correlate.mjs --company-id UUID --chat-id UUID --binding-file /absolute/worker.env --bearer-file /absolute/service.bearer --read-live [--repo-root PATH] [--token-file PATH] [--max-pages 1..100]\nOffline: --company-id UUID --chat-id UUID --fixture-file /absolute/private-fixture.json. No latest/time fallback. Unproven correlation exits 1; offline results are explicitly labeled.');
    return;
  }
  const companyId = flags.get('--company-id'), chatId = flags.get('--chat-id');
  if (!uuid(companyId) || !uuid(chatId)) throw Error('invalid_identities');
  const fixture = flags.get('--fixture-file');
  if (flags.has('--read-live') === Boolean(fixture)) throw Error('choose_live_or_offline_fixture');
  const maxPages = Number(flags.get('--max-pages') ?? 50);
  if (!Number.isInteger(maxPages) || maxPages < 1 || maxPages > 100) throw Error('invalid_read_bound');
  let evidence;
  if (fixture) {
    const value = JSON.parse(privateRead(fixture, 8 * 1024 * 1024));
    if (value.schema !== 'hsm.company_os.native_run_correlation_fixture.v1') throw Error('invalid_fixture_schema');
    evidence = { ...value, companyId, chatId };
  } else evidence = await liveEvidence({ companyId, chatId, bindingFile: flags.get('--binding-file'), bearerFile: flags.get('--bearer-file'), maxPages, repoRoot: flags.get('--repo-root'), tokenFile: flags.get('--token-file') });
  const result = correlateEvidence(evidence);
  result.evidence_mode = fixture ? 'offline_fixture' : 'authenticated_native_and_governance_read';
  console.log(JSON.stringify(result, null, 2));
  if (result.status !== 'correlated') process.exitCode = 1;
}
if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main().catch(error => { console.error(JSON.stringify({ schema: 'hsm.company_os.native_run_correlation.v1', status: 'unproven', reason_code: errorCode(error) })); process.exitCode = 1; });
