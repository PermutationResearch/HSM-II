import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createFundingComparison } from '../research/funding-comparison.mjs';
import { createEvidenceStore } from '../../research/core/evidence-store.mjs';
import { createTurnBudget } from '../../research/latency/turn-budget.mjs';

const ids = ['ev_0000000000000001', 'ev_0000000000000002', 'ev_0000000000000003'];
const observed = 1794874753, payment = 1794873600;
const observation = (venue, rate, interval_hours) => ({ tool: 'get_funding', args: { venue, symbol: 'BTC' }, payload: {
  kind: 'perp_funding', venue, symbol: venue === 'hyperliquid' ? 'BTC' : 'BTCUSDT', source: `${venue} direct public funding`, unit: 'decimal per payment', rate_type: 'realized', observed_at: observed,
  interval_hours, current: { time: payment, rate }, mean_per_payment: rate / 2, coverage: { payments: 3, partial: false },
  predicted: [{ venue: 'hyperliquid', rate: .9 }],
} });
const fixture = () => new Map([[ids[0], observation('hyperliquid', .0001, 1)], [ids[1], observation('bybit', .0003, 8)], [ids[2], observation('binance', -.0002, 8)]]);
const args = { evidence_ids: ids, venues: ['hyperliquid', 'bybit', 'binance'], symbol: 'BTC', side: 'long', notional_usd: 10000, hold_hours: 24 };
const calculator = data => createFundingComparison({ evidence: { get: id => { assert.ok(data.has(id)); return data.get(id); } } });

test('normalizes explicit long carry by each realized payment interval and keeps forecasts out', () => {
  const r = calculator(fixture()).handler(args);
  assert.deepEqual(r.rows.map(x => x.funding_cost_usd), [24, 9, -6]);
  assert.deepEqual(r.rows.map(x => x.recent_mean_funding_cost_usd), [12, 4.5, -3]);
  assert.deepEqual(r.rows.map(x => x.rate_pct), [.01, .03, -.02]);
  assert.equal(r.funding_complete, true);assert.equal(r.symbol, 'BTC');
  assert.equal(r.source_records[0].coverage.payments, 3);
  for (const row of r.rows) { assert.equal(row.payment_utc, new Date(payment * 1000).toISOString());assert.equal(row.observed_utc, new Date(observed * 1000).toISOString());assert.equal(row.fees_usd, null);assert.equal(row.execution_cost_usd, null);assert.equal(row.total_cost_usd, null); }
  assert.match(r.note, /not forecast/);assert.match(r.note, /quote currency/);assert.match(r.note, /unavailable, not zero/);
});

test('short direction reverses payments and known zero remains measured zero', () => {
  const data = fixture();data.get(ids[0]).payload.current.rate = 0;
  const rows = calculator(data).handler({ ...args, side: 'short' }).rows;
  assert.equal(rows[0].funding_cost_usd, 0);assert.deepEqual(rows.slice(1).map(x => x.funding_cost_usd), [-9, 6]);
});

test('a missing venue stays in the requested order with null costs and no fabricated as-of', () => {
  const r = calculator(fixture()).handler({ ...args, evidence_ids: ids.slice(1) });
  assert.equal(r.funding_complete, false);assert.deepEqual(r.rows.map(x => x.venue), args.venues);
  assert.deepEqual(r.partial.map(x => x.venue), ['hyperliquid']);
  for (const field of ['funding_cost_usd','recent_mean_funding_cost_usd','rate_pct','interval_hours','payment_utc','observed_utc','source_evidence','fees_usd','execution_cost_usd','total_cost_usd']) assert.equal(r.rows[0][field], null, field);
  assert.equal(r.rows[0].status, 'Unavailable');assert.deepEqual(r.rows.slice(1).map(x => x.funding_cost_usd), [9, -6]);
  assert.equal(calculator(fixture()).handler({ ...args, evidence_ids: [] }).rows.filter(x => x.status === 'Unavailable').length, 3);
});

test('completed direct-funding tasks are usable; unrelated or failed task results are refused', () => {
  const data = fixture(), row = data.get(ids[1]);row.tool = 'check_async_task';row.args = { task_id: 'task_fixture' };row.payload.task = { tool: 'get_funding', status: 'done' };
  assert.equal(calculator(data).handler(args).rows[1].funding_cost_usd, 9);
  row.payload.task.status = 'failed';assert.throws(() => calculator(data).handler(args), /not a retained funding/);
});

test('wrong asset, extra venue, duplicate venue and unrelated evidence cannot become a comparison', () => {
  const data = fixture();data.get(ids[1]).payload.symbol = 'ETHUSDT';assert.throws(() => calculator(data).handler(args), /does not match/);
  const other = fixture();other.get(ids[1]).tool = 'run_code';assert.throws(() => calculator(other).handler(args), /not a retained funding/);
  const duplicate = fixture();duplicate.get(ids[1]).payload.venue = 'hyperliquid';assert.throws(() => calculator(duplicate).handler(args), /one observation per venue/);
  assert.throws(() => calculator(fixture()).handler({ ...args, venues: ['binance'] }), /does not match/);
});

test('wrong units, unknown interval, forecast rate and future payment time withhold that venue', () => {
  for (const mutate of [d => d.unit = 'percent per payment', d => d.interval_hours = null, d => d.rate_type = 'predicted', d => d.current.time = observed + 3600, d => d.observed_at = null, d => d.current.rate = null]) {
    const data = fixture();mutate(data.get(ids[0]).payload);const r = calculator(data).handler(args);assert.equal(r.rows[0].funding_cost_usd, null);assert.equal(r.funding_complete, false);
  }
});

test('gapped history retains the latest payment scenario but withholds the mean', () => {
  const data = fixture();data.get(ids[0]).payload.coverage.partial = true;
  const r = calculator(data).handler(args);assert.equal(r.rows[0].funding_cost_usd, 24);assert.equal(r.rows[0].recent_mean_funding_cost_usd, null);assert.match(r.rows[0].status, /history incomplete/);
});

test('explicit position fields are required and not clamped or defaulted', () => {
  const run = a => calculator(fixture()).handler(a);
  for (const patch of [{notional_usd:undefined},{notional_usd:0},{notional_usd:Infinity},{notional_usd:50000001},{hold_hours:-1},{hold_hours:8761},{side:'buy'},{venues:['binance','binance']},{evidence_ids:[ids[0],ids[0]]}]) assert.throws(() => run({...args,...patch}));
  assert.equal(run({...args,hold_hours:0}).rows[0].funding_cost_usd, 0);
});

test('lookup budget still permits only the local funding calculation and existing presentation tools', async () => {
  const tool = calculator(fixture());assert.equal(tool.annotations.openWorldHint, false);
  let clock = 0, seen;const budget = createTurnBudget({now:()=>clock});budget.gathered('get_funding');clock = 61000;
  const call = budget.wrap(async input => { seen = input;return {content:'',tool_calls:[{name:'compare_funding'},{name:'get_funding'}]}; });
  const response = await call({messages:[],tools:[tool,{name:'get_funding'},{name:'run_code'}]});
  assert.deepEqual(seen.tools.map(x => x.name), ['compare_funding']);assert.deepEqual(response.tool_calls.map(x=>x.name), ['compare_funding']);
  assert.equal(tool.handler(args).rows[0].funding_cost_usd, 24);
});

test('reopening the evidence store preserves the computed result and original funding handles', () => {
  const home = mkdtempSync(join(tmpdir(), 'funding-comparison-'));let store;
  try {
    store = createEvidenceStore({home});const handles = [...fixture().values()].map(r => store.put({tool:r.tool,args:r.args,payload:r.payload,threadId:'fixture'}));
    const result = createFundingComparison({evidence:store}).handler({...args,evidence_ids:handles.slice(1)});
    const saved = store.put({tool:'compare_funding',args:{...args,evidence_ids:handles.slice(1)},payload:result,threadId:'fixture'});store.close();store = createEvidenceStore({home});
    assert.deepEqual(store.get(saved).payload, result);for(const id of handles)assert.equal(store.get(id).payload.kind,'perp_funding');assert.equal(store.get(saved).payload.rows[0].funding_cost_usd,null);
  } finally {store?.close();rmSync(home,{recursive:true,force:true});}
});

test('scripted turn recovers from a venue failure after the lookup budget and retains its partial comparison', async () => {
  const { runAgentTurn } = await import('../../research/core/local-research-agent.mjs');
  const home=mkdtempSync(join(tmpdir(),'funding-turn-')),store=createEvidenceStore({home});
  const events=[],offered=[];let clock=0,step=0,sourceCalls=0;
  const budget=createTurnBudget({now:()=>clock});
  const source={name:'get_funding',description:'Read one venue funding',inputSchema:{type:'object',properties:{venue:{type:'string'},symbol:{type:'string'},days:{type:'integer'}},required:['venue','symbol']},handler:({venue})=>{sourceCalls++;clock=61000;if(venue==='hyperliquid')throw Error('Recorded source timeout');return fixture().get(venue==='bybit'?ids[1]:ids[2]).payload;}};
  const call=(name,args)=>({id:'step-'+step,function:{name,arguments:args}});
  const model=async input=>{
    offered.push(input.tools.map(t=>t.function?.name??t.name));
    if(step++===0)return {content:'',tool_calls:args.venues.map(venue=>call('get_funding',{venue,symbol:'BTC',days:1}))};
    if(step===2){assert.ok(offered.at(-1).includes('compare_funding'));assert.ok(!offered.at(-1).includes('get_funding'));const handles=events.filter(e=>e.type==='evidence_ref'&&e.name==='get_funding').map(e=>e.evidence_id);assert.equal(handles.length,2);return {content:'',tool_calls:[call('compare_funding',{...args,evidence_ids:handles})]};}
    return {content:'The partial funding comparison is displayed. Hyperliquid is unavailable. Funding-only scenarios assume unchanged rates; fees and execution costs remain unknown.',tool_calls:[]};
  };
  try{
    const answer=await runAgentTurn({question:'Compare BTC funding and carry on Hyperliquid, Bybit and Binance for a hypothetical $10000 long over 24 hours.',tools:[source,createFundingComparison({evidence:store})],modelCall:budget.wrap(model),evidenceStore:store,threadId:'fixture-turn',emit:e=>{events.push(e);if(e.type==='tool_progress'&&e.status==='completed')budget.gathered(e.tool);}});
    assert.match(answer,/Hyperliquid is unavailable/);assert.equal(sourceCalls,3,'the local comparison never retries a venue');const ref=events.find(e=>e.type==='evidence_ref'&&e.name==='compare_funding');assert.ok(ref);const result=store.get(ref.evidence_id).payload;assert.equal(result.rows[0].funding_cost_usd,null);assert.deepEqual(result.rows.slice(1).map(r=>r.funding_cost_usd),[9,-6]);assert.ok(events.some(e=>e.type==='evidence'&&e.name==='compare_funding'));assert.ok(!events.some(e=>e.name==='visualize_data'),'a separate visual request is unnecessary');
  }finally{store.close();rmSync(home,{recursive:true,force:true});}
});
