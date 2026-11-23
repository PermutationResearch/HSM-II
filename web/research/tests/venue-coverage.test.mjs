// Venue coverage (owner, 2026-11-12): "If the ask is whether the Hyperliquid premium and the Bybit lag persist, a
// report that only holds Hyperliquid history is not a finished answer with a caveat." A question naming several venues
// passes only when each was read; otherwise the turn is incomplete with a typed remainder that can resume it.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { venuesIn, venueOf, turnRemainder } from '../learning/venue-coverage.mjs';
import { createTurnTraces } from '../learning/turn-traces.mjs';

const question = 'Do the Hyperliquid premium and the Bybit lag persist?';
const hyperliquid = { tool: 'get_funding', args: { symbol: 'BTC', venue: 'hyperliquid' }, evidence_id: 'ev_00000000000000a1',
  payload: { kind: 'perp_funding', venue: 'hyperliquid', observed_at: 1794470000, predicted: [{ venue: 'bybit', rate: 0.0001 }] } };

test('the venues a question names, and the venue a result was read from', () => {
  assert.deepEqual(venuesIn(question), ['hyperliquid', 'bybit']);
  assert.deepEqual(venuesIn('BTC funding on Binance vs OKX'), ['binance', 'okx']);
  assert.equal(venueOf('get_funding', {}, { venue: 'Hyperliquid' }), 'hyperliquid');
  assert.equal(venueOf('thalex_funding', {}, {}), 'thalex', 'a venue-specific tool names its venue');
  assert.equal(venueOf('get_series', {}, { rows: [] }), null);
});

test('one venue of two is incomplete, with the held handle and the call that reads the other', () => {
  const r = turnRemainder({ question, reads: [hyperliquid], reason: 'time_budget' });
  assert.equal(r.status, 'incomplete');
  assert.deepEqual(r.held, [{ evidence_id: 'ev_00000000000000a1', venue: 'hyperliquid', tool: 'get_funding', as_of: new Date(1794470000 * 1000).toISOString() }]);
  assert.deepEqual(r.missing, [{ venue: 'bybit', tool: 'get_funding', args: { symbol: 'BTC', venue: 'bybit' }, as_of: new Date(1794470000 * 1000).toISOString() }], 'Hyperliquid\'s predicted Bybit row is not a read of Bybit');
  assert.equal(r.reason, 'time_budget');
});

test('every named venue read, a single-venue question, or a failed read', () => {
  const bybit = { ...hyperliquid, args: { symbol: 'BTC', venue: 'bybit' }, payload: { kind: 'perp_funding', venue: 'bybit', observed_at: 1794470000 } };
  assert.equal(turnRemainder({ question, reads: [hyperliquid, bybit] }), null);
  assert.equal(turnRemainder({ question: 'Hyperliquid BTC funding', reads: [hyperliquid] }), null);
  const failed = { ...bybit, payload: { error: 'Bybit returned HTTP 503' } };
  assert.deepEqual(turnRemainder({ question, reads: [hyperliquid, failed] }).missing.map(m => m.venue), ['bybit'], 'a failed read is not a read');
});

test('the trace scores a one-venue answer to a two-venue question as incomplete and keeps the remainder', () => {
  const home = mkdtempSync(join(tmpdir(), 'venue-trace-')), traces = createTurnTraces({ home });
  try {
    const t = traces.begin({ question });
    t.observe({ type: 'evidence', name: 'get_funding', data: hyperliquid.payload });
    t.observe({ type: 'evidence_ref', name: 'get_funding', evidence_id: 'ev_00000000000000a1' });
    assert.equal(t.end({ answer: 'Hyperliquid pays more; Bybit was not read.' }), 'incomplete');
    assert.deepEqual(traces.get(t.id).remainder.missing.map(m => m.venue), ['bybit']);
    assert.equal(traces.get(t.id).remainder.held[0].evidence_id, 'ev_00000000000000a1');
  } finally { traces.close?.(); rmSync(home, { recursive: true, force: true }); }
});

// "Time budget is a harness limit, not a writing prompt" (owner, 2026-11-12): the note that ends gathering no longer
// asks the model to write about what it left unchecked; the remainder is the harness's record.
test('the time-budget note does not ask for a limitations paragraph', async () => {
  const { BUDGET_NOTE } = await import('../latency/turn-budget.mjs');
  assert.doesNotMatch(BUDGET_NOTE, /say so plainly/i);
  assert.match(BUDGET_NOTE, /Do not write about what was left unchecked/);
});

// Live, 2026-11-12: the remainder offered get_funding(venue: bybit) as the resume call, but get_funding reads only
// Hyperliquid and Backpack. A swapped call is offered only when the tool's schema accepts that venue; otherwise the
// missing venue says no tool here reads it, and there is nothing to resume.
test('a resume call is offered only when the tool accepts the missing venue', () => {
  const schemas = { get_funding: { type: 'object', properties: { venue: { type: 'string', enum: ['hyperliquid', 'backpack'] }, symbol: { type: 'string' } } } };
  const r = turnRemainder({ question, reads: [hyperliquid], schemas });
  assert.deepEqual(r.missing, [{ venue: 'bybit', tool: null, args: {}, as_of: null, note: 'no tool in this workspace reads bybit for get_funding' }]);
  const open = { get_funding: { type: 'object', properties: { venue: { type: 'string' } } } };
  assert.equal(turnRemainder({ question, reads: [hyperliquid], schemas: open }).missing[0].tool, 'get_funding', 'a free-form venue argument may be swapped');
});

test('retained native reads inside analysis code establish venue coverage, predicted rows do not',async()=>{
 const {createEvidenceStore}=await import('../core/evidence-store.mjs');const home=mkdtempSync(join(tmpdir(),'nested-venue-')),evidence=createEvidenceStore({home});
 try{
  const receipts=['hyperliquid','bybit','binance'].map(venue=>{const args={venue,symbol:'BTC'},payload={kind:'perp_funding',venue,observed_at:1794470000};return {ok:true,tool:'get_funding',args,evidence_id:evidence.put({tool:'get_funding',args,payload})}});
  const reads=[{tool:'run_code',args:{},payload:{kind:'code_run',ok:true,receipts}}],question='Compare funding on Hyperliquid, Bybit and Binance';
  assert.equal(turnRemainder({question,reads,evidence}),null);
  assert.equal(turnRemainder({question,reads}).missing.length,3,'unresolved receipts are not claimed as verified reads');
  const partial=[{...reads[0],payload:{...reads[0].payload,receipts:[receipts[0]],result:{predicted:[{venue:'bybit'},{venue:'binance'}]}}}];
  assert.deepEqual(turnRemainder({question,reads:partial,evidence}).missing.map(x=>x.venue),['bybit','binance']);
  const traces=createTurnTraces({home,evidence});try{const trace=traces.begin({question});trace.observe({type:'evidence',name:'run_code',data:reads[0].payload});assert.equal(trace.end({answer:'Native venue histories were read.'}),'answered')}finally{traces.close()}
 }finally{evidence.close();rmSync(home,{recursive:true,force:true})}
});
