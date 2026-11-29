// Numbers the research chat shows must come from a tool. Unit checks of the
// detector and the measured-value match, then whole turns through
// runAgentTurn with a scripted model and the real visual tools.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createMeasuredValues, hasNumericClaim, numeralsIn, visualProblem } from '../core/numeric-grounding.mjs';
import { runAgentTurn as runWithOptions } from '../core/local-research-agent.mjs';
import { withEvidence } from './evidence-fixture.mjs';
const runAgentTurn = withEvidence(runWithOptions);
import { createHtmlRenderTool } from '../core/html-render.mjs';
import { createVisualTool } from '../core/json-runtime/visual-catalog.mjs';
import { createPdfReportTool } from '../core/pdf-report.mjs';

test('answers that state a number in any form are claims', () => {
  for (const text of [
    'BTC is up forty percent this week.', 'One in three signals fired.', 'Volume is up ５%.',
    'About ½ the book is on the bid.', 'A third of fills were makers.', 'Open interest doubled.',
    'The spread is twenty-five bps.', 'That is a million dollars of depth.', 'Up 4 percent.',
    'Thousands of contracts traded.', 'Two out of five rules held.', 'Section Ⅻ', 'Half of the orders cancelled.',
    'Up ٤٠ percent.', 'ｆｏｒｔｙ ｐｅｒｃｅｎｔ higher.',
  ]) assert.equal(hasNumericClaim(text), true, text);
});

test('ordinary prose and exact references are not claims', () => {
  for (const text of [
    'One of the venues quotes a wider book.', 'A third source disagrees with both.', 'No one can tell from this data.',
    'Backpack is {{value:ab}} below Hyperliquid on HIP-4 markets.', 'The one-sided book suggests thin liquidity.',
    'Both venues agree; the second is slower.', 'Use the evidence above.',
  ]) assert.equal(hasNumericClaim(text), false, text);
});

test('numerals are read with their precision and scale; dates and identifiers are not figures', () => {
  const read = text => numeralsIn(text).map(({ value, decimals, scale, percent }) => [value, decimals, scale, percent]);
  assert.deepEqual(read('Bid $75,698.60, change +10.79%, depth 5k, ratio 1.5x'), [[75698.6, 2, 1, false], [10.79, 2, 1, true], [5, 0, 1e3, false], [1.5, 1, 1, false]]);
  assert.deepEqual(read('On 2026-11-07 at 14:05, Nov 7, 2026, in Q3 for v1 of #106090 and BTC_USDC_PERP on HIP-4'), []);
  assert.deepEqual(read('15m pressure and a 30-day window'), [[30, 0, 1, false]]);
  assert.deepEqual(read('Budget 25,000 USDC over 12 days'), [[25000, 0, 1, false], [12, 0, 1, false]], 'a figure followed by a word is still a figure');
});

test('a shown figure matches a measured one after rounding, as a percent, or scaled', () => {
  const measured = createMeasuredValues();
  measured.add({ bid: 75698.6, change: 0.1079, depth: '5120', rows: [{ v: -12.45 }] });
  assert.equal(measured.has(75698.6, 1), true);
  assert.equal(measured.has(75699, 0), true, 'rounded to whole dollars');
  assert.equal(measured.has(75700, 0), false);
  assert.equal(measured.has(10.79, 2, 1, true), true, 'a fraction shown as a percent');
  assert.equal(measured.has(5.1, 1, 1e3), true, '5.1k');
  assert.equal(measured.has(12.45, 2), true, 'a drawdown shown as a positive number');
  assert.equal(measured.has(2.41, 2), false);
});

test('html_render: invented figures in text or script data are refused; layout and colours are not figures', () => {
  const measured = createMeasuredValues();
  measured.add({ best_bid: 75698.6, spread_bps: 0.0792 });
  const ok = `<svg width="600" height="320"><text x="12" y="20">Bid $75,698.60</text><text>Spread 0.08 bps</text></svg>
    <script>const margin={top:20,right:30}; const colours=['#1f77b4','rgb(31,119,180)']; const data=[75698.6];</script>`;
  assert.equal(visualProblem('html_render', { title: 'Backpack book', html: ok }, measured), null);
  const text = visualProblem('html_render', { title: 'Book', html: '<p>Sharpe ratio 2.41</p>' }, measured);
  assert.match(text, /2\.41/);
  const data = visualProblem('html_render', { title: 'Book', html: '<script>const bars=[75698.6, 81234.5];</script>' }, measured);
  assert.match(data, /81234\.5/);
  assert.doesNotMatch(data, /75698/);
});

test('visualize_data and PDF reports: rows, metrics and text are checked; illustrative content is not', () => {
  const measured = createMeasuredValues();
  measured.add({ series: [{ t: '2026-11-06', v: 0.455 }, { t: '2026-11-07', v: 0.46 }] });
  const rows = [{ label: '2026-11-06', value: 0.455 }, { label: '2026-11-07', value: 0.46 }];
  assert.equal(visualProblem('visualize_data', { kind: 'time_series', title: 'Yes price', rows, metrics: [{ label: 'Last', value: '46%' }], suggestions: ['Compare the 90-day window?'] }, measured), null);
  assert.match(visualProblem('visualize_data', { kind: 'time_series', title: 'Yes price', rows: [...rows, { label: '2026-11-08', value: 0.61 }] }, measured), /0\.61/);
  assert.match(visualProblem('visualize_data', { kind: 'bar', title: 'Hit rate', rows, summary: 'Hit rate 73.2% over the window' }, measured), /73\.2%/);
  assert.equal(visualProblem('visualize_data', { kind: 'cost_simulator', title: 'Hosting', rows: [{ label: 'RAM', value: 64 }] }, measured), null);
  const report = { title: 'Note', sources: ['Polymarket'], sections: [{ heading: 'Result', body: 'Holdout return 3.9% beat the baseline.' }] };
  assert.match(visualProblem('create_pdf_report', { ...report, illustrative: false }, measured), /3\.9%/);
  assert.equal(visualProblem('create_pdf_report', { ...report, illustrative: true }, measured), null);
});

test('small visual values need evidence just like larger values', () => {
  const measured = createMeasuredValues();
  const visual = { kind: 'bar', title: 'Markets', rows: [{ label: 'Count', value: 2 }] };
  assert.match(visualProblem('visualize_data', visual, measured), /2/);
  measured.add({ count: 2 });
  assert.equal(visualProblem('visualize_data', visual, measured), null);
  assert.equal(hasNumericClaim('There are two markets.'), true);
});

test('a BTC-only source cannot ground an ETH chart', () => {
  const measured = createMeasuredValues();
  measured.add({ symbol: 'BTC', price: 42.5 });
  assert.match(visualProblem('visualize_data', { kind: 'bar', title: 'ETH price', unit: 'USD', rows: [{ label: 'ETH', value: 42.5 }] }, measured), /asset/i);
});

test('a stock quote cannot ground a chart for a different ticker', () => {
  const measured = createMeasuredValues(); measured.add({ symbol: 'AAPL', price: 42.5 });
  assert.match(visualProblem('visualize_data', { kind: 'bar', title: 'NVDA price', unit: 'USD', rows: [{ label: 'NVDA', value: 42.5 }] }, measured), /asset/i);
});

test('a recorded price alone cannot ground a loss chart', () => {
  const measured = createMeasuredValues(); measured.add({ symbol: 'AAPL', price: 42.5 });
  assert.match(visualProblem('visualize_data', { kind: 'bar', title: 'AAPL losses', unit: 'USD', rows: [{ label: 'AAPL', value: 42.5 }] }, measured), /loss/i);
});

test('a recorded price cannot ground a market-capitalization chart', () => {
  const measured = createMeasuredValues(); measured.add({ symbol: 'AAPL', price: 42.5 });
  assert.match(visualProblem('visualize_data', { kind: 'bar', title: 'AAPL market capitalization', unit: 'USD', rows: [{ label: 'AAPL', value: 42.5 }] }, measured), /measure/i);
});

test('a profit chart must match a profit value, not a price alongside another profit', () => {
  const measured = createMeasuredValues(); measured.add({ symbol: 'AAPL', price: 42.5, profit: 8.1 });
  assert.match(visualProblem('visualize_data', { kind: 'bar', title: 'AAPL profit', unit: 'USD', rows: [{ label: 'AAPL', value: 42.5 }] }, measured), /measure/i);
  assert.match(visualProblem('visualize_data', { kind: 'bar', title: 'AAPL profits', unit: 'USD', rows: [{ label: 'AAPL', value: 42.5 }] }, measured), /measure/i);
  assert.equal(visualProblem('visualize_data', { kind: 'bar', title: 'AAPL profit', unit: 'USD', rows: [{ label: 'AAPL', value: 8.1 }] }, measured), null);
  assert.equal(hasNumericClaim('Le prix est un.'), true);
  assert.equal(hasNumericClaim('Il coûte un euro.'), true);
  assert.equal(hasNumericClaim('Il examine une étude.'), false);
});

test('a different asset’s profit cannot ground this asset’s price as profit', () => {
  const measured = createMeasuredValues();
  measured.add({ symbol: 'AAPL', price: 42.5 });
  measured.add({ symbol: 'NVDA', profit: 42.5 });
  assert.match(visualProblem('visualize_data', { kind: 'bar', title: 'AAPL profit', unit: 'USD', rows: [{ label: 'AAPL', value: 42.5 }] }, measured), /measure/i);
});

test('a return cannot be used as the value in a profit chart', () => {
  const measured = createMeasuredValues(); measured.add({ symbol: 'AAPL', return_pct: 42.5 });
  assert.match(visualProblem('visualize_data', { kind: 'bar', title: 'AAPL profit', unit: 'USD', rows: [{ label: 'AAPL', value: 42.5 }] }, measured), /measure/i);
});

test('loss labels are checked on secondary series and custom visuals', () => {
  const measured = createMeasuredValues(); measured.add({ symbol: 'AAPL', price: 42.5, profit: 8.1 });
  assert.match(visualProblem('visualize_data', { kind: 'time_series', title: 'AAPL profit', unit: 'USD', rows: [{ label: 'AAPL', value: 8.1, after: 42.5 }] }, measured), /measure/i);
  assert.match(visualProblem('html_render', { title: 'AAPL profit', html: '<p>42.5</p>' }, measured), /measure/i);
  assert.match(visualProblem('create_pdf_report', { title: 'AAPL profit', sections: [{ heading: 'Profit', body: '42.5' }] }, measured), /measure/i);
  assert.equal(visualProblem('html_render', { title: 'AAPL profit', html: '<p>8.1</p>' }, measured), null);
});

test('a recorded price alone cannot ground a chart in basis points', () => {
  const measured = createMeasuredValues();
  measured.add({ btc_price: 42.5 });
  assert.match(visualProblem('visualize_data', { kind: 'bar', title: 'Return', unit: 'bps', rows: [{ label: 'BTC', value: 42.5 }] }, measured), /unit/i);
});

// --- whole turns ---------------------------------------------------------------

const depthTool = {
  name: 'get_backpack_depth', description: 'Backpack depth', inputSchema: { type: 'object', properties: {} },
  handler: async () => ({ kind: 'backpack_book', symbol: 'BTC_USDC_PERP', best_bid: 75698.6, best_ask: 75699.2, spread_bps: 0.0792 }),
};
const callTool = (name, args = {}) => ({ tool_calls: [{ id: `c-${name}`, function: { name, arguments: args } }] });

async function turn({ question = 'How wide is the Backpack BTC book?', replies }) {
  const events = [], tools = [depthTool, createHtmlRenderTool(), createVisualTool(), createPdfReportTool()];
  let index = 0;
  const answer = await runAgentTurn({
    question, tools, emit: event => events.push(event),
    modelCall: async () => replies[Math.min(index++, replies.length - 1)],
  });
  return { answer, events, types: events.map(e => e.type) };
}

test('turn: an answer with a spelled-out number is not shown as fact', async () => {
  const { answer } = await turn({ replies: [callTool('get_backpack_depth'), { content: 'The spread is forty percent wider than usual.' }] });
  assert.doesNotMatch(answer, /forty/);
  assert.match(answer, /statement was removed: its figures could not be verified/, 'the claim is removed and said so (brief §14)');
});

test('turn: html_render with an invented figure is refused, and with measured figures it is shown', async () => {
  const refused = await turn({ replies: [callTool('get_backpack_depth'), callTool('html_render', { title: 'Book', html: '<p>Bid $75,698.60, Sharpe 2.41</p>' }), { content: 'See the evidence above.' }] });
  assert.equal(refused.types.includes('html_render'), false, 'the invented figure is not drawn');
  assert.ok(refused.events.some(e => e.type === 'error' && /2\.41/.test(e.text)), refused.types.join());
  const shown = await turn({ replies: [callTool('get_backpack_depth'), callTool('html_render', { title: 'Book', html: '<p>Bid $75,698.60, spread 0.08 bps</p>' }), { content: 'See the evidence above.' }] });
  assert.ok(shown.types.includes('html_render'), shown.types.join());
});

test('turn: visualize_data rows must be measured; the person’s own numbers count as measured', async () => {
  const invented = await turn({ replies: [callTool('get_backpack_depth'), callTool('visualize_data', { kind: 'bar', title: 'Book', source: 'Backpack public depth', unit: 'USDC', rows: [{ label: 'Bid', value: 75698.6 }, { label: 'Ask', value: 76000 }] }), { content: 'Done.' }] });
  assert.equal(invented.types.includes('ui_spec'), false);
  const measuredRows = await turn({ replies: [callTool('get_backpack_depth'), callTool('visualize_data', { kind: 'bar', title: 'Book', source: 'Backpack public depth', unit: 'USDC', rows: [{ label: 'Bid', value: 75698.6 }, { label: 'Ask', value: 75699.2 }] }), { content: 'Done.' }] });
  assert.ok(measuredRows.types.includes('ui_spec'), measuredRows.types.join());
  const typed = await turn({ question: 'Show a budget of 25,000 USDC next to the bid', replies: [callTool('get_backpack_depth'), callTool('html_render', { title: 'Budget', html: '<p>Budget 25,000 USDC; bid 75,698.6</p>' }), { content: 'Done.' }] });
  assert.ok(typed.types.includes('html_render'), typed.types.join());
});

test('turn: a streamed visual draft with unmeasured rows is not previewed', async () => {
  const draft = rows => JSON.stringify({ tool_calls: [{ name: 'visualize_data', arguments_json: { kind: 'bar', title: 'Book', source: 'Backpack public depth', unit: 'USDC', rows } }] });
  const previews = async rows => {
    const events = [];
    let index = 0;
    await runAgentTurn({
      question: 'How wide is the Backpack BTC book?', tools: [depthTool, createVisualTool()], emit: event => events.push(event),
      modelCall: async (_request, { onDelta } = {}) => {
        if (index++ === 0) return callTool('get_backpack_depth');
        onDelta?.(draft(rows));
        return { content: 'See the evidence above.' };
      },
    });
    return events.filter(e => e.type === 'visual_preview').length;
  };
  assert.equal(await previews([{ label: 'Bid', value: 75698.6 }, { label: 'Ask', value: 75699.2 }]), 1, 'a measured draft is previewed');
  assert.equal(await previews([{ label: 'Bid', value: 75698.6 }, { label: 'Ask', value: 76000 }]), 0, 'an invented draft is not');
});

test('html_render may label its axes with round numbers near the data; other visuals may not', () => {
  const measured = createMeasuredValues();
  measured.add({ rows: [{ price: 81731.8801367154 }, { price: 75724.4061539509 }] });
  // The live turn on 2026-11-07 drew these tick labels around BTC near 76k-82k.
  const ticks = '<svg><text>75,000</text><text>80,000</text><text>85,000</text></svg><script>axis.tickValues([75000, 80000, 85000]);</script>';
  assert.equal(visualProblem('html_render', { title: 'BTC', html: ticks }, measured), null);
  assert.match(visualProblem('html_render', { title: 'BTC', html: '<text>150,000</text>' }, measured), /150,000/, 'far from the data');
  assert.match(visualProblem('html_render', { title: 'BTC', html: '<text>Target 80,500</text>' }, measured), /80,500/, 'three significant figures is a claim');
  const rates = createMeasuredValues();
  rates.add({ hit_rate_pct: 72 }); // within 25% of 80, but 80% was never measured
  assert.match(visualProblem('html_render', { title: 'Hit rate', html: '<text>Up 80%</text>' }, rates), /80%/, 'percentages are never axis labels');
  assert.match(visualProblem('visualize_data', { kind: 'bar', title: 'BTC', source: 'Coin Metrics', unit: 'USD', rows: [{ label: 'Target', value: 80000 }] }, measured), /80000/, 'data charts stay strict');
});

// --- the 2026-11-07 independent adversarial review: every proven bypass, kept refused -------

test('review: visual bypasses are refused', () => {
  const measured = createMeasuredValues();
  measured.add({ ret: 45.5, price: 68250.5 });
  const svg = Buffer.from('<svg><text>Up 873%</text></svg>').toString('base64');
  for (const [name, html] of [
    ['month-prefix word', '<p>Margin 87%</p>'], ['month-prefix word 2', '<p>Decline 87%</p>'],
    ['month-prefix word with a day-sized number', '<p>Decline 25 contracts</p>'], ['month-prefix word 3', '<p>Margin 12 bps</p>'],
    ['split digits', '<span>8</span><span>7</span><span>3</span>'], ['hex entities', '&#x38;&#x37;&#x33;%'],
    ['css content', '<style>p:before{content:"873%"}</style><p>x</p>'], ['script text', '<script>document.body.append(String(873)+"%")</script>'],
    ['script object', '<script>const d={y:873}</script>'], ['title attribute', '<p title="Up 873%">x</p>'],
    ['100x inflation', '<p>Price $4550</p>'], ['sign flip', '<p>Return -45.5</p>'], ['bare year as price', '<p>Gold at 2050</p>'],
    ['odds as clock', '<p>Odds 65:35</p>'], ['fake date', '<p>Return 87/12/34</p>'], ['spelled number', '<p>Return eighty-seven percent</p>'],
    ['scientific notation', '<p>Size 1.0e3</p>'], ['raster data url', '<img src="data:image/png;base64,iVBORw0KGgo=">'],
    ['svg data url', `<img src="data:image/svg+xml;base64,${svg}">`], ['axis label outside svg text', '<p>Target $70,000</p>'],
  ]) assert.ok(visualProblem('html_render', { title: 'Chart', html }, measured), `${name} was allowed`);
});

test('review: honest visuals still pass', () => {
  const measured = createMeasuredValues();
  measured.add({ ret: 0.455, loss: -12.45, price: 68250.5 });
  const page = `<svg><text>68,000</text><text>70,000</text></svg><p>Return 45.5%, drawdown 12.45, price $68,250.50, on Nov 7, 2026 at 14:03</p>
    <script>const width = 600, margin = { top: 20, left: 40 }; const colours = ['#1f77b4', 'rgb(31,119,180)']; axis.tickValues([68000, 70000]); chart.attr('height', 320);</script>`;
  assert.equal(visualProblem('html_render', { title: 'BTC', html: page }, measured), null);
});

test('review: visualize_data keys are skipped only at the top level, and only a percent unit rescales', () => {
  const measured = createMeasuredValues();
  measured.add({ ret: 0.455 });
  const base = { kind: 'bar', title: 'Return', source: 'Coin Metrics' };
  assert.match(visualProblem('visualize_data', { ...base, unit: 'USD', rows: [{ label: 'A', value: 0.455, suggestions: 99999 }] }, measured), /99999/);
  assert.equal(visualProblem('visualize_data', { ...base, unit: 'percent', rows: [{ label: 'A', value: 45.5 }] }, measured), null);
  assert.match(visualProblem('visualize_data', { ...base, unit: 'USD', rows: [{ label: 'A', value: 45.5 }] }, measured), /45\.5/);
});

test('review: answers that state a number in words are claims; ordinary names, dates and lists are not', () => {
  for (const text of ['Yes trades at sixty-three.', 'It closed at ninety-seven.', 'Bitcoin gained twelve points.', 'Odds are seventy-two to twenty-eight.',
    'one point five', 'fortyish percent', 'Dozens of wallets bought.', 'double-digit returns', 'six figures', 'It trebled.', 'almost double',
    'one-third of the supply', 'baissé de vingt pour cent', 'quarante-deux dollars', 'La moitié des marchés', 'veinte por ciento', '四十二', '百分之十',
    'widened by a basis point', 'half a percent', 'mid-teens'])
    assert.equal(hasNumericClaim(text), true, text);
  for (const text of ['Last updated 2026-11-07.', 'As of Nov 7, 2026 at 14:03 UTC.', '1. First venue', 'The S&P 500 futures moved.', 'An ERC-20 token on Layer 2.',
    'See https://api.backpack.exchange/v1/depth for the source.', 'Q3 results are pending.', 'One of the venues is wider.', 'A third source disagrees.'])
    assert.equal(hasNumericClaim(text), false, text);
});

test('an answer may restate the person\'s own number with the same unit, and name a ticker in code formatting; other figures still fail', async () => {
  const { hasNumericClaim, numbersInQuestion, unsupportedFigures } = await import('../core/numeric-grounding.mjs');
  const allow = numbersInQuestion('What is Kalshi pricing for a 25 bp hike at the December 2026 Fed meeting?');
  assert.equal(hasNumericClaim('Kalshi prices the 25 bp hike at {{value:d}}.', { allow }), false, 'the question\'s "25 bp" restated');
  assert.equal(hasNumericClaim('The market is `KXFEDDECISION-26DEC-H25`.', { allow }), false, 'an identifier in code formatting');
  assert.equal(hasNumericClaim('A 25% chance.', { allow }), true, 'the same numeral with another unit is a new figure');
  assert.equal(hasNumericClaim('It costs $25.', { allow }), true, 'or with a currency sign the question did not have');
  assert.equal(hasNumericClaim('Midpoint `0.77`.', { allow }), true, 'a number in code formatting is still a number');
  assert.equal(hasNumericClaim('Kalshi prices the 25 bp hike.'), true, 'without the question, the same text is a typed figure');
  assert.deepEqual(unsupportedFigures('The $1 contract at 0.77 and 76%.', { allow }), ['$1', '0.77', '76%'], 'the rewrite request can quote each typed figure');
});
