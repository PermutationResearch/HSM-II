// Claim-level grounding (brief §14): no whole-draft rejection, a mechanical fix where a typed figure matches exactly one
// reference, one local repair per failing sentence against a compact context, then an honest "(unverified)" mark.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createEvidenceStore } from '../core/evidence-store.mjs';
import { createNumericReferences } from '../core/grounded-numbers.mjs';
import { checkClaims, UNVERIFIED_MARK, REMOVED_NOTE, PARTIAL_ANSWER } from '../core/claim-check.mjs';

const turn = () => {
  const refs = createNumericReferences();
  const tokens = refs.add('top_prediction_markets', { polymarket: { events: [{ volume_24h: 1834221.5, lead: { price: 0.9665 } }, { volume_24h: 920114, lead: { price: 0.455 } }] }, kalshi: { events: [{ volume_24h: 920114 }] } });
  const tok = path => tokens.find(t => t.path === path).token;
  return { refs, tok };
};

test('small figures require evidence while identifiers and user quantities retain their meaning', async () => {
  const { refs } = turn();
  const { numbersInQuestion } = await import('../core/numeric-grounding.mjs');
  const allow = numbersInQuestion('Compare HIP-4 with a 3 bp fee.');
  const result = await checkClaims('HIP-4 has 3 bp fees. There are 2 markets.', { refs, allow });
  assert.match(result.text, /HIP-4 has 3 bp fees/);
  assert.doesNotMatch(result.text, /2 markets/);
  const wrongUnit = await checkClaims('The fee is 3%.', { refs, allow });
  assert.doesNotMatch(wrongUnit.text, /3%/);
  const smallRefs = createNumericReferences();
  smallRefs.add('markets', { count: 2 });
  const supported = await checkClaims('There are 2 markets.', { refs: smallRefs });
  assert.match(supported.text, /2 \(markets: count\)/);
  const identifierOnly = numbersInQuestion('Explain HIP-4.');
  const notUserValue = await checkClaims('There are 4.', { refs, allow: identifierOnly });
  assert.doesNotMatch(notUserValue.text, /4\./);
  const negative = numbersInQuestion('What if the return is -3%?');
  const reversed = await checkClaims('The return is 3%.', { refs, allow: negative });
  assert.doesNotMatch(reversed.text, /3%/);
});

test('a price reference cannot be presented as a percent return', async () => {
  const refs = createNumericReferences();
  refs.add('get_btc', { price: 42.5 });
  const result = await checkClaims('The price gained {{value:a}}%.', { refs });
  assert.doesNotMatch(result.text, /42\.5/);
});

test('a BTC-only evidence value cannot be assigned to ETH', async () => {
  const refs = createNumericReferences();
  refs.add('get_btc', { symbol: 'BTC', price: 42.5 });
  const result = await checkClaims('ETH is 42.5 dollars.', { refs });
  assert.doesNotMatch(result.text, /42\.5/);
});

test('a stock quote cannot be assigned to a different ticker', async () => {
  const refs = createNumericReferences();
  refs.add('get_quote', { symbol: 'AAPL', price: 42.5 });
  assert.doesNotMatch((await checkClaims('NVDA is 42.5 dollars.', { refs })).text, /42\.5/);
});

test('a price cannot be presented as the amount lost', async () => {
  const refs = createNumericReferences(); refs.add('get_quote', { symbol: 'AAPL', price: 42.5 });
  assert.doesNotMatch((await checkClaims('AAPL lost 42.5 dollars.', { refs })).text, /42\.5/);
});

test('price values cannot be relabeled as changes or profit', async () => {
  const refs = createNumericReferences(); refs.add('get_quote', { symbol: 'AAPL', price: 42.5, return_pct: 8.1 });
  for (const text of ['AAPL declined 42.5 dollars.', 'AAPL plunged 42.5 dollars.', 'AAPL shed 42.5 dollars.', 'AAPL profit was 42.5 dollars.', 'AAPL profits were 42.5 dollars.', 'AAPL earnings were 42.5 dollars.', 'AAPL market capitalization was 42.5 dollars.', 'AAPL change was 42.5 dollars.']) {
    assert.doesNotMatch((await checkClaims(text, { refs })).text, /42\.5/, text);
  }
  assert.match((await checkClaims('AAPL price was 42.5 dollars.', { refs })).text, /42\.5/);
});

test('a return cannot be relabeled as a profit even when its value matches', async () => {
  const refs = createNumericReferences(); refs.add('get_quote', { symbol: 'AAPL', return_pct: 42.5 });
  assert.doesNotMatch((await checkClaims('AAPL profit was 42.5 dollars.', { refs })).text, /42\.5/);
});

test('a verified draft resolves as it is, with no repair call', async () => {
  const { refs, tok } = turn(); let calls = 0;
  const { text, stats } = await checkClaims(`The top market traded ${tok('polymarket.events[0].volume_24h')} today. It leads clearly.`, { refs, repair: async () => { calls++; return null; } });
  assert.match(text, /1834221\.5 \(top_prediction_markets: polymarket\.events\[0\]\.volume_24h\)/);
  assert.equal(calls, 0); assert.equal(stats.failing, 0);
});

test('a typed figure matching exactly one value becomes its reference with no model call', async () => {
  const { refs } = turn(); let calls = 0;
  const { text, stats } = await checkClaims('The top market traded $1,834,221.5 in the last day.', { refs, repair: async () => { calls++; return null; } });
  assert.equal(calls, 0, 'no repair call for a mechanical fix');
  assert.equal(stats.mechanical, 1);
  assert.match(text, /\$1834221\.5 \(top_prediction_markets: polymarket\.events\[0\]\.volume_24h\)/);
  assert.ok(!text.includes(UNVERIFIED_MARK));
});

test('only the failing sentence is repaired, once, against the sentence and the references alone', async () => {
  const { refs, tok } = turn(), prompts = [];
  const draft = `Polymarket leads at ${tok('polymarket.events[0].lead.price')}. Both venues show 920114 contracts traded.`;
  const { text, stats } = await checkClaims(draft, { refs, repair: async prompt => { prompts.push(prompt); return `Both venues show ${tok('kalshi.events[0].volume_24h')} traded.`; } });
  assert.equal(prompts.length, 1, 'one repair for one failing sentence');
  assert.ok(!prompts[0].includes('Polymarket leads at'), 'the passing sentence is not sent back');
  assert.match(prompts[0], /Sentence:\nBoth venues show 920114 contracts traded\./);
  assert.match(text, /^Polymarket leads at 0\.9665 \(top_prediction_markets: polymarket\.events\[0\]\.lead\.price\)\. Both venues show 920114 \(top_prediction_markets: kalshi\.events\[0\]\.volume_24h\) traded\.$/);
  assert.equal(stats.repaired, 1); assert.equal(stats.unverified, 0);
});

test('a repair that still fails is never retried: the figure is removed and marked', async () => {
  const { refs, tok } = turn(); let calls = 0;
  const { text, stats } = await checkClaims(`Volume rose about 40% overnight. Polymarket leads at ${tok('polymarket.events[0].lead.price')}.`, { refs, repair: async () => { calls++; return 'Volume rose about 40% overnight.'; } });
  assert.equal(calls, 1, 'repair cap is one');
  assert.ok(text.startsWith(`Volume rose about ${UNVERIFIED_MARK} overnight.`), text);
  assert.ok(!text.includes('40'), 'the unverified number is not shown');
  assert.match(text, /Polymarket leads at 0\.9665 \(top_prediction_markets/, 'verified sentences are kept');
  assert.equal(stats.unverified, 1);
});

test('a repair past the deadline degrades instead of holding the turn', async () => {
  const { refs } = turn(), started = Date.now();
  const { text, stats } = await checkClaims('Liquidity was roughly 77 thousand dollars per side.', { refs, deadlineMs: 50, repair: () => new Promise(() => {}) });
  assert.ok(Date.now() - started < 1000, 'the deadline bounds the check');
  assert.match(text, PARTIAL_ANSWER); assert.ok(!/77/.test(text)); assert.equal(stats.unverified, 1);
});

test('with nothing to repair from, the figure is removed and marked rather than the answer replaced', async () => {
  const refs = createNumericReferences();
  const { text } = await checkClaims('BTC is near 76,000 today. Funding is calm.', { refs });
  assert.equal(text, `BTC is near ${UNVERIFIED_MARK} today. Funding is calm.`);
});

test('a sentence stating a spelled-out number is removed whole, with a note', async () => {
  const refs = createNumericReferences();
  const { text } = await checkClaims('The spread is forty percent wider. Liquidity looks thin.', { refs });
  assert.equal(text, `${REMOVED_NOTE} Liquidity looks thin.`);
});

test('in a real turn: one mechanical fix, one compact repair, never a whole-draft rewrite, and phases are emitted', async t => {
  const home = mkdtempSync(join(tmpdir(), 'claim-evidence-'));
  const evidenceStore = createEvidenceStore({ home });
  t.after(() => { evidenceStore.close(); rmSync(home, { recursive: true, force: true }); });
  const { runAgentTurn } = await import('../core/local-research-agent.mjs');
  const depth = { name: 'get_backpack_depth', description: 'Backpack depth', inputSchema: { type: 'object', properties: {} }, handler: async () => ({ kind: 'backpack_book', symbol: 'BTC_USDC_PERP', best_bid: 75698.6, best_ask: 75699.2, spread_bps: 0.0792 }) };
  const calls = [], events = [];
  const replies = [{ tool_calls: [{ id: 'c1', function: { name: 'get_backpack_depth', arguments: {} } }] }, { content: 'The best bid is 75698.6 and the book is deep. The spread is about 3 bps.', tool_calls: [] }, { content: 'The spread is tight.', tool_calls: [] }];
  const answer = await runAgentTurn({ question: 'How wide is the Backpack BTC book?', evidenceStore, tools: [depth], emit: e => events.push(e), modelCall: async input => { calls.push(input); return replies[Math.min(calls.length - 1, replies.length - 1)]; } });
  assert.equal(calls.length, 3, 'tool step, draft, one repair');
  assert.equal(calls[2].messages.length, 1, 'the repair sees one compact message, not the transcript');
  assert.match(calls[2].messages[0].content, /Sentence:\nThe spread is about 3 bps\./);
  assert.ok(!calls[2].messages[0].content.includes('The best bid'), 'the verified sentence is not regenerated');
  assert.match(answer, /^The best bid is 75698\.6 \(get_backpack_depth: best_bid; ev_[0-9a-f]{16}\) and the book is deep\. The spread is tight\.$/);
  const check = events.find(e => e.type === 'phase' && e.name === 'check');
  assert.equal(check.claims.mechanical, 1); assert.equal(check.claims.repaired, 1);
  assert.ok(events.filter(e => e.type === 'phase' && e.name === 'model').length >= 2, 'each model step is timed');
});

test('traces keep phase timings and call a turn with a removed claim partial', async () => {
  const { mkdtempSync, rmSync } = await import('node:fs'), { tmpdir } = await import('node:os'), { join } = await import('node:path');
  const { createTurnTraces } = await import('../learning/turn-traces.mjs');
  const home = mkdtempSync(join(tmpdir(), 'phases-')), traces = createTurnTraces({ home });
  try {
    const t = traces.begin({ threadId: 'th', question: 'Spread?' });
    for (const e of [{ type: 'phase', name: 'model', ms: 4000 }, { type: 'tool_timing', data: { name: 'x', duration: 1200 } }, { type: 'phase', name: 'model', ms: 3000 }, { type: 'phase', name: 'check', ms: 900, repair_ms: 850 }]) t.observe(e);
    assert.equal(t.end({ answer: `The spread is ${UNVERIFIED_MARK}.` }), 'partial');
    assert.deepEqual(traces.get(t.id).phases, { model: 7000, fetch: 1200, check: 900, repair: 850 });
  } finally { traces.close?.(); rmSync(home, { recursive: true, force: true }); }
});
