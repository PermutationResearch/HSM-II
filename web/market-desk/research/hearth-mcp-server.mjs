// MCP endpoint for Hearth threads: the research run tools, and nothing else.
//
// A Hearth control plane calls these over Streamable HTTP (stateless JSON,
// see ../agent-mcp.mjs). It is a separate process from the local workspace
// server and shares only the run store ($MARKET_DESK_HOME/research-runs.sqlite),
// so a run Hearth starts reopens in the workspace and the other way round.
//
// Two tools, both read-only toward the outside world:
//   compare_venue_prices  one bounded batch -> pinned snapshots -> decimal
//                         calculation -> committed receipt. The reply carries
//                         the model envelope and the receipt body, and says
//                         "saved" only when the store acknowledged the commit.
//   verify_research_run   reopen a run from its pinned snapshots and report
//                         whether the calculation and receipt reproduce.
//
// Access: every request needs `Authorization: Bearer <token>`, where the
// token lives in $MARKET_DESK_HOME/hearth-mcp.token (0600, created on first
// start). Requests that carry an Origin header are refused, so a browser page
// cannot reach it. No brokerage data, no orders, no chat history.

import { createServer } from 'node:http';
import { AsyncLocalStorage } from 'node:async_hooks';
import { randomBytes, timingSafeEqual } from 'node:crypto';
import { chmodSync, existsSync, mkdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { createMcpHttpHandler } from '../agent-mcp.mjs';
import { deskHome } from '../desk-home.mjs';
import { createVenueCompare, modelEnvelope } from '../../research/core/venue-compare.mjs';
import { createProviders, API_PROVIDERS } from '../../research/models/providers.mjs';
import { codexStreamingModelCall, claudeStreamingModelCall } from '../../research/models/streaming-models.mjs';
import { createModelComparisonService, sentinelFromEnv, sentinelReputationFromEnv } from './model-comparison-service.mjs';

export const HEARTH_MCP_PATH = '/mcp';
export const TOKEN_FILE = 'hearth-mcp.token';
export const DEFAULT_PORT = 8131;
// The current HTTP request's abort signal, so a tool can stop when its caller leaves.
const requestSignal = new AsyncLocalStorage();
const UUID = '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$';
const RUN_ID = UUID;

/** Copy only receipt fields a caller should pin; the shape is checked, never trusted blindly. */
function receiptOf(receipt) {
  if (!receipt) return null;
  const { id, schema, run_id, snapshot_ids, calc_id, calc_version, output_sha256, render_sha256, committed_at_ms, store, durability } = receipt;
  return { id, schema, run_id, snapshot_ids, calc_id, calc_version, output_sha256, render_sha256, committed_at_ms, store, durability };
}

function reproducedEvidence(reopened) {
  return reopened.reproduced === true && Array.isArray(reopened.events)
    ? reopened.events.filter(event => ['book', 'macro', 'market'].includes(event.type) || (event.type === 'ui_spec' && event.partial === false))
    : [];
}

function attachEvidence(result, reopened) {
  const evidence = result.saved ? reproducedEvidence(reopened) : [];
  // Hearth bounds a tool result to 30,000 characters. Keep room for its
  // envelope; do not turn an otherwise successful saved run into an error.
  if (JSON.stringify({ ...result, evidence }).length > 28000) {
    return { ...result, evidence: [], evidence_error: 'Evidence is too large for this thread; reopen the saved run in the research workspace.' };
  }
  return { ...result, evidence };
}

/**
 * The MCP server description for `handleMcpMessage`. Pure apart from the
 * venue-compare instance it is given, so tests drive it with a fake fetch.
 * `maxConcurrent` bounds simultaneous batches. A call over the bound waits
 * in a short queue (`maxQueued` places, `queueWaitMs` each) rather than
 * failing: a refused agent retries, and a retried comparison is a duplicate
 * saved run. Only a call beyond the queue, or one that waited its full time,
 * is a tool error; neither has started a batch. A caller that disconnects
 * while queued leaves the queue and never runs. The default wait, 30 s, plus
 * a batch (12 s per source at most) fits inside Hearth's 45 s call deadline.
 */
export function createHearthResearchServer({ venueCompare, modelComparison = null, maxConcurrent = 2, maxQueued = 2, queueWaitMs = 30_000 }) {
  if (!Number.isSafeInteger(maxConcurrent) || maxConcurrent < 1 || maxConcurrent > 2) throw new Error('maxConcurrent must be 1 or 2');
  if (!Number.isSafeInteger(maxQueued) || maxQueued < 0 || maxQueued > 4) throw new Error('maxQueued must be 0 to 4');
  if (!Number.isSafeInteger(queueWaitMs) || queueWaitMs < 1 || queueWaitMs > 120_000) throw new Error('queueWaitMs must be 1 to 120000');
  let running = 0;
  const waiting = [];
  // Resolves with the milliseconds spent queued once the caller holds a slot.
  function acquire(signal) {
    if (running < maxConcurrent) { running += 1; return Promise.resolve(0); }
    if (waiting.length >= maxQueued) return Promise.reject(new Error(`${maxConcurrent} comparisons are running and the queue is full; nothing was started, try again later`));
    if (signal?.aborted) return Promise.reject(new Error('the caller left before the comparison started'));
    const queuedAt = Date.now();
    return new Promise((resolve, reject) => {
      const done = () => { clearTimeout(timer); signal?.removeEventListener('abort', onAbort); const i = waiting.indexOf(entry); if (i >= 0) waiting.splice(i, 1); };
      const entry = { start: () => { done(); resolve(Date.now() - queuedAt); } };
      const timer = setTimeout(() => { done(); reject(new Error(`waited ${Math.round(queueWaitMs / 1000)} s in the queue and comparisons are still running; nothing was started`)); }, queueWaitMs);
      const onAbort = () => { done(); reject(new Error('the caller left before the comparison started')); };
      signal?.addEventListener('abort', onAbort, { once: true });
      waiting.push(entry);
    });
  }
  // Hands the slot to the first queued caller, so the count never dips between them.
  function release() {
    const next = waiting[0];
    if (next) next.start(); else running -= 1;
  }
  const compare = {
    name: 'compare_venue_prices',
    title: 'Compare BTC across venues',
    description: 'Read Backpack and Hyperliquid BTC perpetual prices and Polymarket markets in one bounded batch, save pinned evidence, and return exact decimal figures with citations and a commit receipt. Read-only: places no orders. Quote figures exactly as given in figures_decimal.\nUse for BTC prices or spreads across Backpack, Hyperliquid and Polymarket now. Pass question; optional polymarket_query, caller_thread.',
    inputSchema: {
      type: 'object',
      properties: {
        question: { type: 'string', minLength: 1, maxLength: 500 },
        polymarket_query: { type: 'string', minLength: 1, maxLength: 120 },
        caller_thread: { type: 'string', pattern: UUID },
      },
      required: ['question'],
      additionalProperties: false,
    },
    annotations: { readOnlyHint: false, destructiveHint: false, idempotentHint: false, openWorldHint: true },
    async handler({ question, polymarket_query, caller_thread }) {
      const queuedMs = await acquire(requestSignal.getStore());
      try {
        const args = polymarket_query === undefined ? {} : { polymarket_query };
        const threadId = caller_thread ? `hearth:${caller_thread}` : null;
        // A caller that disconnects (Hearth's deadline passed) stops the batch: no saved run
        // is left behind that no thread knows about.
        const payload = await venueCompare.tool({ threadId, question, signal: requestSignal.getStore() }).handler(args);
        // Read back what the store holds: the receipt body and an immediate reproduction check.
        const reopened = venueCompare.reopen(payload.run_id);
        const saved = payload.committed === true && reopened.receipt?.id === payload.receipt_id;
        // Only show cards reconstructed from the retained, verified run. Intermediate
        // streaming patches are omitted; the final spec contains the same visual.
        return attachEvidence({
          saved,
          reproduced: reopened.reproduced,
          mismatches: reopened.mismatches,
          receipt: saved ? receiptOf(reopened.receipt) : null,
          // How long the call waited for a slot, so a thread can show that it was queued.
          queued_ms: queuedMs,
          envelope: modelEnvelope(payload),
        }, reopened);
      } finally {
        release();
      }
    },
  };
  const verify = {
    name: 'verify_research_run',
    title: 'Verify a saved research run',
    description: 'Reopen a saved research run from its pinned evidence snapshots, recompute it, and report whether the calculation and its receipt reproduce. Makes no network requests.\nUse to check a run compare_venue_prices saved before citing it again. Pass run_id from its receipt.',
    inputSchema: { type: 'object', properties: { run_id: { type: 'string', pattern: RUN_ID } }, required: ['run_id'], additionalProperties: false },
    annotations: { readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: false },
    handler({ run_id }) {
      let reopened;
      try { reopened = venueCompare.reopen(run_id); }
      catch { throw new Error(`no saved run ${run_id}`); }
      const receipt = receiptOf(reopened.receipt);
      const details = reopened.reproduced === true ? reopened.events?.find(event => event.type === 'run_receipt')?.data : null;
      return attachEvidence({
        run_id,
        status: reopened.run.status,
        saved: reopened.run.status === 'committed' && receipt !== null,
        reproduced: reopened.reproduced,
        mismatches: reopened.mismatches,
        receipt,
        citations: details?.citations ?? [],
        reasons: details?.reasons ?? [],
      }, reopened);
    },
  };
  return {
    tools: [compare, verify, ...(modelComparison ? [{
      name: 'compare_model_perspectives',
      title: 'Compare model perspectives',
      description: 'Send the supplied question and optional context to the explicitly selected model providers. No research sources are fetched; results are unverified opinions. Optional Sentinel inspection sends the supplied context to the configured Sentinel service.\nUse for a second opinion from other models, not for market data. Pass question and 2 or 3 providers; optional context.',
      inputSchema: { type: 'object', properties: { question: { type: 'string', minLength: 1, maxLength: 2000 }, context: { type: 'string', maxLength: 15000 }, providers: { type: 'array', minItems: 2, maxItems: 3, items: { type: 'string' } }, inspect: { type: 'boolean' }, reputationSubject: { type: 'string', maxLength: 200 }, requireVerified: { type: 'boolean', description: 'Refuse routes without verified confidential transport; Sentinel and local storage are separate trust boundaries.' } }, required: ['question', 'providers'], additionalProperties: false },
      annotations: { readOnlyHint: false, destructiveHint: false, idempotentHint: false, openWorldHint: true },
      handler: async args => { const { context, ...result } = await modelComparison({ ...args, signal: requestSignal.getStore() }); return result; },
    }] : [])],
    serverInfo: { name: 'market-desk-research', version: '1' },
    instructions: 'Research runs and optional model comparison for Hearth threads. No orders or brokerage data. A model comparison sends the supplied question and context to the selected providers.',
  };
}

/** Constant-time bearer check. */
export function bearerMatches(header, token) {
  if (typeof header !== 'string' || !header.startsWith('Bearer ')) return false;
  const given = Buffer.from(header.slice('Bearer '.length));
  const want = Buffer.from(token);
  return given.length === want.length && timingSafeEqual(given, want);
}

/** Reads the token file, creating it (0600) when absent; refuses one others can read. */
export function loadToken(home) {
  mkdirSync(home, { recursive: true, mode: 0o700 });
  const path = join(home, TOKEN_FILE);
  if (!existsSync(path)) writeFileSync(path, randomBytes(32).toString('hex') + '\n', { mode: 0o600, flag: 'wx' });
  const mode = statSync(path).mode & 0o777;
  if (mode & 0o077) throw new Error(`${path} must not be readable by group or others (mode ${mode.toString(8)}); chmod 600 it`);
  const token = readFileSync(path, 'utf8').trim();
  if (token.length < 32) throw new Error(`${path} must hold at least 32 characters`);
  return { token, path };
}

/**
 * The HTTP edge: path, bearer and Origin checks around the MCP handler. The hosted Research MCP
 * (hosted-mcp-server.mjs) reuses it with `respond`, its per-request replies, in place of `server`.
 */
export function createHearthMcpHttpServer({ server, token, respond }) {
  const handle = createMcpHttpHandler({ server, ...(respond ? { respond } : {}), originAllowed: request => request.headers.origin === undefined });
  return createServer(async (request, response) => {
    const send = (status, body, headers = {}) => {
      response.writeHead(status, { 'content-type': 'application/json', 'cache-control': 'no-store', ...headers });
      response.end(body === null ? undefined : JSON.stringify(body));
    };
    if (request.url !== HEARTH_MCP_PATH) { send(404, { error: 'not found' }); request.resume(); return; }
    if (!bearerMatches(request.headers.authorization, token)) { send(401, { error: 'unauthorized' }, { 'www-authenticate': 'Bearer' }); request.resume(); return; }
    const controller = new AbortController();
    response.on('close', () => { if (!response.writableEnded) controller.abort(new Error('the caller closed the request before the reply')); });
    await requestSignal.run(controller.signal, () => handle(request, send));
  });
}

async function main() {
  const home = deskHome();
  const { token, path } = loadToken(home);
  chmodSync(path, 0o600);
  const port = Number(process.env.HEARTH_RESEARCH_MCP_PORT ?? DEFAULT_PORT);
  const host = process.env.HEARTH_RESEARCH_MCP_HOST ?? '127.0.0.1';
  const venueCompare = createVenueCompare({ home });
  const api = createProviders(), ready = new Set();
  for (const name of API_PROVIDERS) if ((await api.configured(name)).ok) ready.add(name);
  const codexHome2 = process.env.RESEARCH_CODEX_HOME_2 || join(home, 'codex-home-2');
  const calls = { codex: codexStreamingModelCall, 'codex-sol': (input, options) => codexStreamingModelCall(input, { ...options, modelOverride: 'gpt-6.1-sol' }), 'codex-luna': (input, options) => codexStreamingModelCall(input, { ...options, modelOverride: 'gpt-6-luna' }), codex2: (input, options) => codexStreamingModelCall(input, { ...options, codexHome: codexHome2 }), claude: claudeStreamingModelCall, ...api.calls };
  const modelComparison = createModelComparisonService({ calls, available: name => name === 'codex2' ? existsSync(join(codexHome2, 'auth.json')) : ['codex', 'codex-sol', 'codex-luna', 'claude'].includes(name) || ready.has(name), inspector: sentinelFromEnv(), reputationLookup: sentinelReputationFromEnv() });
  const http = createHearthMcpHttpServer({ server: createHearthResearchServer({ venueCompare, modelComparison }), token });
  http.listen(port, host, () => {
    const { port: bound } = http.address();
    process.stdout.write(`Hearth research MCP: http://${host}:${bound}${HEARTH_MCP_PATH} (token in ${path})\n`);
  });
  const stop = () => http.close(() => { venueCompare.close(); process.exit(0); });
  process.on('SIGTERM', stop);
  process.on('SIGINT', stop);
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) await main();
