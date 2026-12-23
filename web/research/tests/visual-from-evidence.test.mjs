// visualize_data draws an evidence handle's rows in the shape they have (owner, 2026-11-10). The model names the
// handle, optionally a kind, path, measure and columns; it never re-types rows. Fixtures keep the field
// layouts of real stored results (price series, a THELMA-style ranking, a Pinechart-style threshold study, funding
// history) with made-up values.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createVisualTool, validateVisual, visualSpecStream } from '../core/json-runtime/visual-catalog.mjs';
import { shapeOf, shapeRecords, shapeGaps, evidenceVisual, suggestMeasure } from '../core/json-runtime/shape-visual.mjs';

const day = Date.parse('2026-08-01T00:00:00Z') / 1000;
const stored = {
  ev_00000000000000a1: { tool: 'get_series', payload: { kind: 'price_series', source: 'Fixture venue', observed_at: day + 5 * 86400, rows: Array.from({ length: 5 }, (_, i) => ({ time: day + i * 86400, open: 100 + i, high: 104 + i, low: 98 + i, close: 102 + i, volume: 10 + i })) } },
  ev_00000000000000a2: { tool: 'get_thelma_panel', payload: { kind: 'thelma_panel', source: 'Fixture panel', targets: ['MU', 'NVDA', 'AMD'].map((symbol, i) => ({ rank: i + 1, symbol, bucket: 'core', expected_return_pct: [4.2, 3.1, -0.6][i], company_score: [71, 64, 40][i] })) } },
  ev_00000000000000a3: { tool: 'get_research_comparison', payload: { product: 'pinechart', result: { rows: [0.3, 0.1, 0.2].map((threshold, i) => ({ threshold, train: { mean: [1.1, -1.2, 0.4][i], samples: [22, 40, 31][i] }, holdout: { mean: [0.6, -0.9, 0.2][i] } })) }, errors: [{ source: 'replay' }] } },
  ev_00000000000000a4: { tool: 'get_funding', payload: { kind: 'perp_funding', venue: 'hyperliquid', history: Array.from({ length: 6 }, (_, i) => ({ time: day + i * 3600, rate: 0.0001 * (i + 1), premium: -0.0002 * i })), predicted: [{ venue: 'binance', rate: 0.0001 }, { venue: 'bybit', rate: 0.0002 }] } },
};
const evidence = { get: id => { if (!stored[id]) throw new Error(`No evidence ${id} on this desk`); return stored[id]; } };
const tool = createVisualTool({ evidence }), draw = args => tool.handler(args);
const numbersIn = v => (typeof v === 'number' ? [v] : v && typeof v === 'object' ? Object.values(v).flatMap(numbersIn) : []);

test('the model selects a visual while data stays in evidence', () => {
  const props = tool.inputSchema.properties;
  assert.ok(props.kind.enum.includes('heatmap'), 'compatible visual kinds are available');
  assert.equal(props.rows, undefined, 'no rows to re-type');
  assert.deepEqual(tool.inputSchema.required, ['evidence_id']);
});

test('open/high/low/close over time draws candles from the stored rows', async () => {
  const v = await draw({ evidence_id: 'ev_00000000000000a1' });
  assert.equal(v.kind, 'candlestick');
  assert.deepEqual(v.rows.map(r => r.close), [102, 103, 104, 105, 106]);
  assert.match(v.source, /5 rows at rows · evidence ev_00000000000000a1/);
  assert.ok(validateVisual(v), 'the renderer accepts it');
});

test('one contract draws a THELMA-style ranking and a Pinechart-style study', async () => {
  const ranking = await draw({ evidence_id: 'ev_00000000000000a2' }), study = await draw({ evidence_id: 'ev_00000000000000a3', measure: 'holdout.mean' });
  assert.deepEqual([ranking.shape, ranking.kind], ['comparison', 'bar']);
  assert.deepEqual(ranking.rows.map(r => [r.label, r.value]), [['MU · core', 4.2], ['NVDA · core', 3.1], ['AMD · core', -0.6]], 'rank is an id, so the first measure is drawn');
  assert.deepEqual([study.shape, study.kind], ['series', 'time_series']);
  assert.deepEqual(study.rows.map(r => r.value), [-0.9, 0.2, 0.6], 'ordered by the threshold index');
  assert.match(study.assumptions, /1 source error/, 'the result\'s gaps travel with the visual');
});

test('every plotted value is in the stored result', async () => {
  for (const evidence_id of Object.keys(stored)) {
    const v = await draw({ evidence_id }), held = new Set(numbersIn(stored[evidence_id].payload));
    const plotted = (v.rows || []).flatMap(r => [r.value, r.open, r.high, r.low, r.close, r.x, r.y]).filter(Number.isFinite);
    if (v.kind !== 'histogram') for (const n of plotted) assert.ok(held.has(n), `${evidence_id}: ${n} is not in the result`);
  }
});

test('path, measure and the table are the model\'s and person\'s choices; bad ones say what exists', async () => {
  const predicted = await draw({ evidence_id: 'ev_00000000000000a4', path: 'predicted' });
  assert.deepEqual(predicted.rows.map(r => r.label), ['binance', 'bybit']);
  const premium = await draw({ evidence_id: 'ev_00000000000000a4', measure: 'premium' });
  assert.equal(premium.unit, 'premium');
  await assert.rejects(draw({ evidence_id: 'ev_00000000000000a4', measure: 'basis' }), /basis is not a numeric column at history; columns: rate, premium/);
  await assert.rejects(draw({ evidence_id: 'ev_00000000000000a4', path: 'current' }), /No list of records at current/);
  await assert.rejects(draw({ evidence_id: 'ev_00000000000000ff' }), /No evidence/);
  const grid = await draw({ evidence_id: 'ev_00000000000000a2', measure: '__table' });
  assert.equal(grid.kind, 'data_grid');
  assert.ok(grid.grid.columns.some(c => c.key === 'company_score'));
});

test('the largest record list is found without a path, and many bare values make a distribution', () => {
  assert.equal(shapeRecords(stored.ev_00000000000000a4.payload).path, 'history');
  const many = Array.from({ length: 40 }, (_, i) => ({ value: (i % 7) * 1.5 }));
  const s = shapeOf(many);
  assert.equal(s.shape, 'distribution');
  assert.equal(s.visual.rows.reduce((t, b) => t + b.value, 0), 40, 'every value lands in a bin');
});


test('each gallery visual reads compatible fields from retained evidence', async () => {
  const rows=[{label:'A',group:'G1',time:day,x:1,y:1,z:2,value:2,before:4,after:5,open:2,high:5,low:1,close:3},{label:'B',group:'G2',time:day+86400,x:2,y:1,z:3,value:3,before:5,after:7,open:3,high:6,low:2,close:4},{label:'C',group:'G1',time:day+172800,x:1,y:2,z:4,value:4,before:6,after:8,open:4,high:7,low:3,close:5},{label:'D',group:'G2',time:day+259200,x:2,y:2,z:5,value:5,before:7,after:9,open:5,high:8,low:4,close:6}];
  const grouped=[{label:'first',group:'A',time:day,value:2},{label:'first',group:'B',time:day,value:3},{label:'second',group:'A',time:day+86400,value:4},{label:'second',group:'B',time:day+86400,value:5}];
  const inputs={users:200,active_pct:20,ram_gb:8,disk_gb:50,price:39,host_cost:302,host_ram:200,storage_per_gb:.035,fixed_cost:750};
  const store={get:()=>({tool:'fixture',payload:{source:'Recorded fixture',rows,inputs}})}, chart=createVisualTool({evidence:store});
  for(const kind of ['bar','histogram','treemap','table','cost_simulator','time_series','area','candlestick','scatter','waterfall','heatmap','donut','radar','waffle','sankey','data_grid','scatter_3d','surface_3d']){
    const v=await chart.handler({evidence_id:'ev_00000000000000a1',kind,measure:kind==='candlestick'?undefined:'value'});
    assert.equal(v.kind,kind,kind);assert.ok(validateVisual(v),kind);assert.match(v.source,/Recorded fixture/);
  }
  const stacked=createVisualTool({evidence:{get:()=>({tool:'fixture',payload:{rows:grouped}})}});
  assert.equal((await stacked.handler({evidence_id:'ev_00000000000000a1',kind:'stacked_area',measure:'value'})).kind,'stacked_area');
});

test('incompatible visual requests fail instead of inventing values', async () => {
  await assert.rejects(draw({evidence_id:'ev_00000000000000a2',kind:'sankey'}),/Cannot draw sankey/);
  await assert.rejects(draw({evidence_id:'ev_00000000000000a2',kind:'surface_3d'}),/Cannot draw surface_3d/);
  await assert.rejects(draw({evidence_id:'ev_00000000000000a2',kind:'cost_simulator'}),/recorded inputs/);
});

test('histogram bin counts keep observation units while ranges keep percentages', () => {
 const rows=Array.from({length:24},(_,i)=>({basis_pct:i/10})), shaped=shapeOf(rows);
 assert.equal(shaped.visual.kind,'histogram');assert.equal(shaped.visual.unit,'observations');assert.match(shaped.visual.rows[0].label,/%$/);
 assert.equal(shaped.visual.rows.reduce((n,r)=>n+r.value,0),24);const rendered=evidenceVisual({evidence_id:'test',tool:'carry',payload:{rows},kind:'histogram'});assert.equal(rendered.unit,'observations');assert.match(rendered.rows[0].label,/%$/);
});

test('missing carry intervals are visible in chart coverage',()=>{
  assert.deepEqual(shapeGaps({missing_intervals:[{instrument:'BTC-A',count:2},{instrument:'BTC-B',count:1}]}),['3 requested intervals missing']);
  assert.deepEqual(shapeGaps({missing_requested_intervals:1}),['1 requested interval missing']);
});

test('stock replay table and paired returns use the recorded columns', async()=>{
 const rows=[{date:'2026-06-10',symbol:'AAPL',return_pct:1.25,fitted_return_pct:-.75,residual_pct:2},{date:'2026-06-11',symbol:'AAPL',return_pct:-2,fitted_return_pct:.5,residual_pct:-2.5}];
 const replay=createVisualTool({evidence:{get:()=>({tool:'toraniko_replay',payload:{kind:'toraniko_replay',symbol:'AAPL',source:'Recorded replay',rows}})}});
 const table=await replay.handler({evidence_id:'ev_00000000000000a1',kind:'table',columns:['date','return_pct','fitted_return_pct','residual_pct']});
 assert.equal(table.kind,'data_grid');assert.deepEqual(table.grid.records.map(r=>r.return_pct),[1.25,-2]);assert.ok(validateVisual(table));
 const pair=await replay.handler({evidence_id:'ev_00000000000000a1',kind:'time_series'});
 assert.deepEqual(pair.series_names,['Actual','Model fit']);assert.deepEqual(pair.rows.map(r=>[r.value,r.after]),[[1.25,-.75],[-2,.5]]);assert.ok(validateVisual(pair));
 const explicit=await replay.handler({evidence_id:'ev_00000000000000a1',kind:'time_series',columns:['date','return_pct','fitted_return_pct']});
 assert.deepEqual(explicit.rows.map(r=>[r.value,r.after]),[[1.25,-.75],[-2,.5]]);
});

test('paired series reject missing values and duplicate timestamps rather than inventing a line',async()=>{
 const rows=[{date:'2026-06-10',return_pct:1,fitted_return_pct:2},{date:'2026-06-11',return_pct:3,fitted_return_pct:null}];
 const replay=createVisualTool({evidence:{get:()=>({tool:'toraniko_replay',payload:{kind:'toraniko_replay',symbol:'AAPL',rows}})}});
 await assert.rejects(replay.handler({evidence_id:'ev_00000000000000a1',kind:'time_series'}),/complete values/);
 rows[1].fitted_return_pct=4;rows[1].date=rows[0].date;
 await assert.rejects(replay.handler({evidence_id:'ev_00000000000000a1',kind:'time_series'}),/distinct recorded dates/);
});

test('mixed-security dated prices remain a table instead of a false single series', async () => {
  const rows = [
    { symbol: 'AAPL', date: '2017-01-03', close: 116.15, recorded_at: '2017-01-04T12:00:00Z' },
    { symbol: 'MSFT', date: '2017-01-03', close: 62.58, recorded_at: '2017-01-04T12:00:00Z' },
    { symbol: 'AAPL', date: '2017-01-04', close: 116.02, recorded_at: '2017-01-05T12:00:00Z' },
    { symbol: 'MSFT', date: '2017-01-04', close: 62.30, recorded_at: '2017-01-05T12:00:00Z' },
  ];
  const chart = createVisualTool({ evidence: { get: () => ({ tool: 'archived_prices', payload: { rows } }) } });
  const table = await chart.handler({ evidence_id: 'ev_00000000000000a1' });
  assert.equal(table.kind, 'data_grid');
  assert.deepEqual(table.grid.records.map(r => [r.symbol, r.close]), rows.map(r => [r.symbol, r.close]));
  assert.equal((await chart.handler({ evidence_id: 'ev_00000000000000a1', measure: 'close' })).kind, 'data_grid');
  await assert.rejects(chart.handler({ evidence_id: 'ev_00000000000000a1', kind: 'time_series' }), /multiple securities/);
  await assert.rejects(chart.handler({ evidence_id: 'ev_00000000000000a1', kind: 'area' }), /multiple securities/);
  const nonoverlap = rows.map((r, i) => ({ ...r, date: `2017-01-0${i + 3}` }));
  assert.equal(shapeOf(nonoverlap).visual.kind, 'data_grid', 'different securities never become one line even when dates differ');
  assert.equal(shapeOf(nonoverlap.map(({symbol,...r})=>({...r,ticker:symbol}))).visual.kind, 'data_grid');
  const single = createVisualTool({ evidence: { get: () => ({ tool: 'archived_prices', payload: { rows: rows.filter(r => r.symbol === 'AAPL') } }) } });
  assert.equal((await single.handler({ evidence_id: 'ev_00000000000000a1' })).kind, 'time_series');
});

test('cross-source series with ambiguous or missing points stays a table', async () => {
  const repeated=[{time:day,venue:'A',rate:1},{time:day,venue:'B',rate:2},{time:day+3600,venue:'A',rate:3}];
  assert.equal(shapeOf(repeated).visual.kind,'data_grid');
  const duplicate=[{time:day,rate:1},{time:day,rate:2},{time:day+3600,rate:3}];
  assert.equal(shapeOf(duplicate).visual.kind,'data_grid');
  const missing=[{time:day,rate:1},{time:day+3600,rate:null},{time:day+7200,rate:3}];
  assert.equal(shapeOf(missing).visual.kind,'data_grid');
  const candles=[{time:day,open:1,high:4,low:0,close:3},{time:day+3600,open:2,high:5,low:1,close:null},{time:day+7200,open:3,high:6,low:2,close:5}];
  assert.equal(shapeOf(candles).visual.kind,'data_grid','incomplete candles do not disappear from a chart');
  const visual=rows=>evidenceVisual({evidence_id:'ev_test',tool:'funding',payload:{rows},kind:'time_series'});
  assert.throws(()=>visual(duplicate),/distinct/);
  assert.throws(()=>visual(missing),/complete/);
  assert.equal(shapeOf([{time:day,rate:1},{time:day+3600,rate:3}]).visual.kind,'time_series');
});


test('question-specific measure selection only picks an unambiguous recorded column', () => {
  const rows=[{symbol:'A',price:10,volume:100,expected_return_pct:5},{symbol:'B',price:12,volume:500,expected_return_pct:-2}];
  assert.equal(suggestMeasure(rows,'Compare expected returns for the stocks'), 'expected_return_pct');
  assert.equal(suggestMeasure(rows,'Which has the highest volume?'), 'volume');
  assert.equal(suggestMeasure(rows,'Compare prices and volume'), null);
  assert.equal(suggestMeasure(rows,'What are the latest results?'), null);
});

// A scatter names its axes (2026-11-21, owner: "Most traded prediction markets: price vs liquidity" had no axis names
// or units). The rows keep a zoomed top-markets list's layout: title, liquidity in dollars and a nested lead price.
test('a scatter carries axis names and units from the drawn columns, through the contract and the stream', async () => {
  const items = ['Fed cut in December?', 'Bitcoin above $150k?', 'Ballon d\'Or 2026'].map((title, i) => ({ rank: i + 1, title, liquidity: [62737895, 1750, 27600000][i], lead: { outcome: 'Yes', price: [0.963, 0.0015, 0.45][i] } }));
  stored.ev_00000000000000b9 = { tool: 'zoom_evidence', payload: { kind: 'evidence_zoom', items } };
  const v = await draw({ evidence_id: 'ev_00000000000000b9', path: 'items', kind: 'scatter', columns: ['title', 'lead.price', 'liquidity'] });
  assert.deepEqual(v.x_axis, { label: 'Lead price', format: 'probability' });
  assert.deepEqual(v.y_axis, { label: 'Liquidity', format: 'usd' });
  assert.deepEqual(v.rows.map(r => r.label), items.map(r => r.title), 'points keep the market names');
  const root = [...visualSpecStream({ ...v, source: 'Fixture' })].at(-1).elements.root.props;
  assert.deepEqual([root.x_axis, root.y_axis], [v.x_axis, v.y_axis], 'the streamed card keeps the axes');
  const auto = shapeOf([{ label: 'a', x: 1, y: 2 }, { label: 'b', x: 3, y: 1 }]).visual;
  assert.deepEqual([auto.x_axis, auto.y_axis], [{ format: 'number' }, { format: 'number' }], 'bare x and y name nothing');
  assert.equal(validateVisual({ ...v, source: 'Fixture', x_axis: { format: 'dollars' } }), null, 'an unknown format is refused');
});
