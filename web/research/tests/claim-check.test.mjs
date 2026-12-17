// Claim-level grounding (brief §14): no whole-draft rejection, a mechanical fix where a typed figure matches exactly one
// reference, one local repair per failing sentence against a compact context, then an honest "(unverified)" mark.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createNumericReferences } from '../core/grounded-numbers.mjs';
import { checkClaims, UNVERIFIED_MARK, REMOVED_NOTE, PARTIAL_ANSWER } from '../core/claim-check.mjs';

const turn = () => {
  const refs = createNumericReferences();
  const tokens = refs.add('top_prediction_markets', { polymarket: { events: [{ volume_24h: 1834221.5, lead: { price: 0.9665 } }, { volume_24h: 920114, lead: { price: 0.455 } }] }, kalshi: { events: [{ volume_24h: 920114 }] } });
  const tok = path => tokens.find(t => t.path === path).token;
  return { refs, tok };
};

test('a table cell can show two independently cited counts separated by a slash', async () => {
  const refs=createNumericReferences(),[a,b]=refs.add('replay',{fills:7,withheld_quotes:121}).map(x=>x.token);
  const {text}=await checkClaims(`| Policy | Fills / withheld |\n|---|---|\n| Wallet | ${a} / ${b} |`,{refs});
  assert.match(text,/7 \(replay: fills\) \/ 121 \(replay: withheld_quotes\)/);
  assert.equal(refs.resolve(`A ratio is ${a} / ${b}.`),null,'a slash outside a table remains guarded');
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
  const draft = `Polymarket leads at ${tok('polymarket.events[0].lead.price')}. Both venues show 920000 contracts traded.`;
  const { text, stats } = await checkClaims(draft, { refs, repair: async prompt => { prompts.push(prompt); return `Both venues show ${tok('kalshi.events[0].volume_24h')} traded.`; } });
  assert.equal(prompts.length, 1, 'one repair for one failing sentence');
  assert.ok(!prompts[0].includes('Polymarket leads at'), 'the passing sentence is not sent back');
  assert.match(prompts[0], /Sentence:\nBoth venues show 920000 contracts traded\./);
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

test('at the deadline a finished repair is kept and only the late sentence degrades', async () => {
  const { refs, tok } = turn(), started = Date.now();
  const draft = 'Both venues show 920000 contracts traded. Liquidity was roughly 77 thousand dollars per side.';
  const { text, stats } = await checkClaims(draft, { refs, deadlineMs: 50, repair: prompt => /Sentence:\nBoth venues/.test(prompt) ? Promise.resolve(`Both venues show ${tok('kalshi.events[0].volume_24h')} traded.`) : new Promise(() => {}) });
  assert.ok(Date.now() - started < 1000, 'the deadline still bounds the check');
  assert.match(text, /^Both venues show 920114 \(top_prediction_markets: kalshi\.events\[0\]\.volume_24h\) traded\. /, 'the repair that finished in time is used');
  assert.match(text, PARTIAL_ANSWER); assert.ok(!/77/.test(text), 'the late sentence ships without its figure');
  assert.equal(stats.repaired, 1); assert.equal(stats.unverified, 1);
});

test('a repair still running at the deadline is told to stop', async () => {
  const { refs } = turn(); let signal, liveAtCall;
  await checkClaims('Liquidity was roughly 77 thousand dollars per side.', { refs, deadlineMs: 50, repair: (prompt, options) => { signal = options?.signal; liveAtCall = signal?.aborted === false; return new Promise(() => {}); } });
  assert.ok(liveAtCall, 'the repair starts with a live abort signal');
  assert.ok(signal.aborted, 'the signal is aborted once the deadline has passed');
});

test('repair calls are capped: a sentence past the cap degrades with no call', async () => {
  const draft = n => Array.from({ length: n }, (_, k) => `Desk ${'ABCDEFGHIJ'[k]} quoted roughly ${71 + k} thousand dollars.`).join(' ');
  const run = async options => { let calls = 0; const { text, stats } = await checkClaims(draft(10), { refs: turn().refs, ...options, repair: async () => { calls++; return 'The desk quoted in size.'; } }); return { calls, text, stats }; };
  const byDefault = await run({});
  assert.equal(byDefault.calls, 8, 'eight repair calls by default');
  assert.equal(byDefault.stats.repaired, 8); assert.equal(byDefault.stats.unverified, 2);
  const tight = await run({ maxRepairs: 2 });
  assert.equal(tight.calls, 2); assert.equal(tight.stats.repaired, 2); assert.equal(tight.stats.unverified, 8);
  assert.ok(tight.text.startsWith('The desk quoted in size. The desk quoted in size. '), 'the first sentences are the ones repaired');
  assert.ok(!/7[3-9]|80/.test(tight.text), 'a sentence past the cap ships without its figure');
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

test('in a real turn: one mechanical fix, one compact repair, never a whole-draft rewrite, and phases are emitted', async () => {
  const { runAgentTurn } = await import('../core/local-research-agent.mjs');
  const depth = { name: 'get_backpack_depth', description: 'Backpack depth', inputSchema: { type: 'object', properties: {} }, handler: async () => ({ kind: 'backpack_book', symbol: 'BTC_USDC_PERP', best_bid: 75698.6, best_ask: 75699.2, spread_bps: 0.0792 }) };
  const calls = [], events = [];
  const replies = [{ tool_calls: [{ id: 'c1', function: { name: 'get_backpack_depth', arguments: {} } }] }, { content: 'The best bid is 75698.6 and the book is deep. The spread is about 3 bps.', tool_calls: [] }, { content: 'The spread is tight.', tool_calls: [] }];
  const answer = await runAgentTurn({ question: 'How wide is the Backpack BTC book?', tools: [depth], emit: e => events.push(e), modelCall: async input => { calls.push(input); return replies[Math.min(calls.length - 1, replies.length - 1)]; } });
  assert.equal(calls.length, 3, 'tool step, draft, one repair');
  assert.equal(calls[2].messages.length, 1, 'the repair sees one compact message, not the transcript');
  assert.match(calls[2].messages[0].content, /Sentence:\nThe spread is about 3 bps\./);
  assert.ok(!calls[2].messages[0].content.includes('The best bid'), 'the verified sentence is not regenerated');
  assert.match(answer, /^The best bid is 75698\.6 \(get_backpack_depth: best_bid\) and the book is deep\. The spread is tight\.$/);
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

test('an abbreviation does not end a sentence, so a removed figure takes its whole sentence, not half of it', async () => {
  const { refs } = turn();
  const { text, stats } = await checkClaims('**Bills vs. Vikings** trades at sixty-two cents, e.g. on Polymarket. Lakers vs. Celtics is next.', { refs });
  assert.equal(stats.sentences, 2, 'two sentences, not split after "vs." or "e.g."');
  assert.ok(text.startsWith(REMOVED_NOTE), `the whole matchup sentence goes, no "**Bills vs." fragment: ${text}`);
  assert.match(text, /Lakers vs\. Celtics is next\.$/);
});

test('removing a statement never leaves an unbalanced bold marker on its line', async () => {
  const { refs } = turn();
  const { text, stats } = await checkClaims('**Watch this. Volume hit nine hundred thousand.** Then it fell.\nNext line stays **bold**.', { refs });
  assert.equal(stats.unverified, 1);
  assert.ok(text.includes(REMOVED_NOTE), text);
  for (const line of text.split('\n')) assert.equal(line.split('**').length % 2, 1, `balanced ** on: ${line}`);
  assert.match(text, /Next line stays \*\*bold\*\*\.$/, 'a line with nothing removed keeps its bold');
});

test('a numbered list keeps its numbers: a list marker is not a sentence, so it is never repaired, removed or cited', async () => {
  const { refs } = turn(); let calls = 0;
  const draft = '1. **Bills vs. Vikings** (`nfl-buf-min`), NFL\n2. **Lakers vs. Hawks** traded nine hundred thousand.\n3. **Grizzlies vs. Raptors**, NBA';
  const { text } = await checkClaims(draft, { refs, repair: async () => { calls++; return null; } });
  const lines = text.split('\n');
  assert.equal(lines[0], '1. **Bills vs. Vikings** (`nfl-buf-min`), NFL');
  assert.equal(lines[2], '3. **Grizzlies vs. Raptors**, NBA', 'the 3 is a list number, not a cited figure');
  assert.equal(calls, 1, 'only the line with an unverified number goes to repair');
});

// "Long the (unverified figure) put": a strike is in the chain rows and in the spread's legs, so the old rule (exactly
// one match) blanked it. Several fields with the value: the one the sentence names, else the latest result (2026-11-11).
test('a typed figure that several fields hold takes the field the sentence names, else the latest result', async () => {
  const refs = createNumericReferences();
  refs.add('option_chain', { rows: [{ strike: 68000 }, { strike: 70000 }] });
  refs.add('options_payoff', { net_premium: 354.82, legs: [{ strike: 70000 }, { strike: 68000 }], max_loss: -354.82 });
  const spread = await checkClaims('Long the 70,000 put and short the 68,000 put.', { refs });
  assert.match(spread.text, /70000 \(options_payoff: legs\[0\]\.strike\) put and short the 68000 \(options_payoff: legs\[1\]\.strike\)/);
  assert.match((await checkClaims('The net premium is 354.82.', { refs })).text, /options_payoff: net_premium/);
  assert.match((await checkClaims('Max loss is 354.82.', { refs })).text, /options_payoff: max_loss/);
  assert.match((await checkClaims('A 71,500 strike would cost more.', { refs })).text, /unverified figure/, 'a figure no tool returned is still refused');
});

// "…observed at the same time. 11.18B and 5.62B": a trailing run of bare citations (2026-11-11).
test('a trailing run of bare citations is dropped; a sentence that uses them is not', async () => {
  const refs = createNumericReferences(), [a, b] = refs.add('protocol_state', { tvl: 15e9, borrowed: 11e9 }).map(r => r.token);
  assert.match((await checkClaims(`Aave has ${a} of TVL and ${b} borrowed. Observed at the same time. ${a} and ${b}`, { refs })).text, /Observed at the same time\.$/);
  assert.match((await checkClaims(`The totals: ${a} and ${b}.`, { refs })).text, /^The totals: 15000000000 .* and 11000000000 .*\.$/);
});

test('a trace keeps each removed sentence and the figures that failed, so a partial answer is explained (2026-11-11)', async () => {
  const { mkdtempSync, rmSync } = await import('node:fs'), { tmpdir } = await import('node:os'), { join } = await import('node:path');
  const { createTurnTraces } = await import('../learning/turn-traces.mjs');
  const refs = createNumericReferences();refs.add('get_funding', { rate: 0.5 });
  const { stats } = await checkClaims('Funding is 0.5 now. Open interest is 7123 contracts.', { refs });
  assert.deepEqual(stats.dropped, [{ text: 'Open interest is 7123 contracts.', figures: ['7123'] }]);
  const home = mkdtempSync(join(tmpdir(), 'dropped-')), traces = createTurnTraces({ home });
  try {
    const t = traces.begin({ threadId: 'th', question: 'Funding?' });
    t.observe({ type: 'phase', name: 'check', ms: 5, claims: stats });
    t.end({ answer: 'Funding is 0.5 now. (A statement was removed...)' });
    assert.deepEqual(traces.get(t.id).dropped, stats.dropped);
  } finally { traces.close?.(); rmSync(home, { recursive: true, force: true }); }
});

// Live Claude chat, 2026-11-11: every one of these sentences was removed, though none states a figure the tools lack. A
// bold list number, 24h, the 25-delta label, a month-day expiry and the Black-76 model are names, not claims. A window
// ("7-day") or a duration ("took 45 days") still counts: the repair rewrites it.
test('24h, bold list numbers, 25d, month-day expiries and model names are not figures; a stated duration is', async () => {
  const { refs, tok } = turn(); let calls = 0;
  const v = tok('polymarket.events[0].volume_24h');
  for (const line of ['**3. The book is too thin to arbitrage the discount away.** Volume was ' + v + '.', 'Price is down in 24h, and the low is ' + v + '.',
    'At this tenor 25d put IV sits above calls.', 'Greeks are Black-76 on the expiry forward.', 'Say the word and I will pull open interest for the 11-27 expiry.']) {
    const { text } = await checkClaims(line, { refs, repair: async () => { calls++; return null; } });
    assert.doesNotMatch(text, PARTIAL_ANSWER, line);
  }
  assert.equal(calls, 0, 'nothing needed a repair');
  const { text } = await checkClaims('It took 45 days to recover.', { refs, repair: async () => null });
  assert.match(text, PARTIAL_ANSWER, 'an invented duration is still caught');
});

// Live Claude chat, 2026-11-11, a follow-up on an option chain. "The put marks {{value:x}}" was refused as a date ("mar…"
// read as March), and "strikes from 58000 to 120000" failed because only the first 48 values of a result had tokens.
test('a word starting like a month is not a date; any value in a result grounds a typed figure, not only the 48 shown', async () => {
  const refs = createNumericReferences();
  const rows = Array.from({ length: 60 }, (_, i) => ({ strike: 58000 + i * 1000, call: { mark: 900 - i, iv_pct: 35 + i / 10 } }));
  rows[59].strike = 120000;
  const shown = refs.add('option_chain', { count: 60, rows }), tok = p => shown.find(t => t.path === p)?.token;
  assert.ok(shown.length <= 48, 'fixture: the model is still shown at most 48 tokens');
  assert.notEqual(refs.resolve(`The next strike up, ${tok('rows[1].strike')}, marks ${tok('rows[1].call.mark')} at ${tok('rows[1].call.iv_pct')}% IV.`), null, '"marks" is not March');
  assert.equal(refs.resolve(`Results land in March ${tok('count')}.`), null, 'a count right after a real month is still refused');
  let calls = 0;
  const { text } = await checkClaims(`The chain lists ${tok('count')} strikes, from 58000 to 120000.`, { refs, repair: async () => { calls++; return null; } });
  assert.doesNotMatch(text, PARTIAL_ANSWER);
  assert.equal(calls, 0, 'grounded mechanically, with no repair');
});

// Live Claude swap answer, 2026-11-11: a bulleted leg ("- {{value:h}} bps …") was refused as a minus sign before a
// reference, and "the two USDT-hop legs" counted as two USDT. A real sign and "two dollars" still count.
test('a list bullet is not a minus sign and a token name with a hyphen is not a unit', async () => {
  const refs = createNumericReferences(), r = refs.add('get_swap_quote', { legs: [{ share_bps: 8847, hops: [{ fee_bps: 5 }] }] }), tok = p => r.find(x => x.path === p).token;
  assert.notEqual(refs.resolve(`- ${tok('legs[0].share_bps')} bps of the size at ${tok('legs[0].hops[0].fee_bps')} bps fee`), null, 'a bullet');
  assert.equal(refs.resolve(`The gap is - ${tok('legs[0].share_bps')} bps.`), null, 'a sign before a token is still refused');
  const { hasNumericClaim } = await import('../core/numeric-grounding.mjs');
  assert.equal(hasNumericClaim('The two USDT-hop legs beat the main pool.'), false);
  assert.equal(hasNumericClaim('It costs two dollars.'), true);
});

// Live FOMO answer, 2026-11-11: five sentences were removed for naming traders (notanicecat69, 0xAvast) and short wallet
// addresses (0xd5f1...e725). And "$5M" was never checked at all: the 5m candle interval matched it, case-insensitively.
test('trader handles and wallet addresses are names; "$5M" and "15M" are figures, a "5m candle" is not', async () => {
  const { hasNumericClaim } = await import('../core/numeric-grounding.mjs');
  for (const s of ['Most active names: notanicecat69 and 0xAvast.', '- **microduck** (`0xd5f1...e725`): buys lead the tape.', 'Wallet 0x0b5748af9a52e09cd7bb2d66b2318b3b22c21295 sold.', 'Read the 5m candles.'])
    assert.equal(hasNumericClaim(s), false, s);
  for (const s of ['Volume hit $5M.', 'It has a 15M market cap.', 'There were 10k trades.']) assert.equal(hasNumericClaim(s), true, s);
});

// Live pump.fun answer, 2026-11-11: "Mints, for reference: PREDICT `7GM6…AUTd9`" was removed; a Solana mint is a name.
test('a Solana mint address is a name, not a figure', async () => {
  const { hasNumericClaim } = await import('../core/numeric-grounding.mjs');
  assert.equal(hasNumericClaim('Mints: PREDICT `7GM6DTUa3q9V2Dv6efRuGhrvW4aDz6Gk2GAgoC4AUTd9`, mihao 4CxjZyMNoF1p6eXHXHv1TWpS2X47CuUmLwtGe18spump.'), false);
  assert.equal(hasNumericClaim('Liquidity is 474812 USD.'), true);
});

test('a failing clause is dropped while its grounded neighbours survive', async () => {
  const { refs, tok } = turn();
  const price = tok('polymarket.events[0].lead.price'), volume = tok('polymarket.events[0].volume_24h');
  const { text, stats } = await checkClaims(`The 48h window: low ${price} to high ${volume}, last ${price}.`, { refs });
  assert.ok(!text.includes('48h'), text);
  assert.match(text, /low 0\.9665/, 'the grounded clauses are kept');
  assert.ok(!text.includes(REMOVED_NOTE), 'the sentence is not removed whole');
  assert.equal(stats.unverified, 1);
});

test('a trailing failing clause is dropped without taking the grounded lead', async () => {
  const { refs, tok } = turn();
  const price = tok('polymarket.events[0].lead.price');
  const { text } = await checkClaims(`Polymarket leads at ${price}, a 30-day mean.`, { refs });
  assert.match(text, /^Polymarket leads at 0\.9665 \(top_prediction_markets: polymarket\.events\[0\]\.lead\.price\)$/);
});

// A dash between two references used to become a range before anything read the "=" after it, so "50 - 4 = 46"
// shipped as "50 to 4 = 46" and a wrong difference shipped the same way. A formula keeps its minus and is checked.
test('a subtraction that states its result keeps its minus and is checked, not rewritten as a range', async () => {
  const refs = createNumericReferences(), r = refs.add('run_code', { result: { entry: 50, riskPerShare: 4, stopPrice: 46, wholeShares: 50 } }), tok = name => r.find(x => x.path === `result.${name}`).token;
  const held = await checkClaims(`Stop price: ${tok('entry')} - ${tok('riskPerShare')} = ${tok('stopPrice')}.`, { refs });
  assert.equal(held.text, 'Stop price: 50 (run_code: result.entry) - 4 (run_code: result.riskPerShare) = 46 (run_code: result.stopPrice).');
  assert.equal(held.stats.failing, 0);
  const wrong = await checkClaims(`Stop price: ${tok('entry')} - ${tok('riskPerShare')} = ${tok('wholeShares')}.`, { refs });
  assert.equal(wrong.stats.unverified, 1, 'a difference that does not hold fails the check');
  assert.doesNotMatch(wrong.text, /\d/, 'and none of its figures ship');
  const range = await checkClaims(`It traded ${tok('riskPerShare')} - ${tok('entry')} all day.`, { refs });
  assert.match(range.text, /4 \(run_code: result\.riskPerShare\) to 50 \(run_code: result\.entry\)/, 'a dash with no result is still a range');
});

test('a tool result holding database rows (objects with no prototype) is referenced, not a crash', () => {
  // The 2026-11-21 benchmark: market_pulse returned node:sqlite rows; testing them for an id with a regular expression
  // converted them to text and threw "Cannot convert object to primitive value", failing the whole turn.
  const row = fields => Object.assign(Object.create(null), fields);
  const refs = createNumericReferences();
  let references;
  assert.doesNotThrow(() => { references = refs.add('market_pulse', { desk: row({ active_watches: 1, latest_alert: row({ message: 'ETH funding turns negative', at: 1795190552 }) }) }); });
  assert.ok(references.some(r => r.path === 'desk.active_watches' && r.value === 1), 'the row\'s figures are still referenced');
});

test("how a tool ran (run_code's budget, receipts, logs) is never offered as a figure to cite", () => {
  // The 2026-11-21 benchmark: with run_code's result null, budget.max_calls and budget.calls_used were the only
  // references, and an answer cited them as the strategy's and buy-and-hold's returns.
  const run = result => ({ kind: 'code_run', ok: true, result, elapsed_ms: 292, logs: [{ n: 3 }], receipts: [{ n: 1, ms: 244, bytes: 6589 }], budget: { timeout_ms: 60000, max_calls: 1, calls_used: 1 } });
  const empty = createNumericReferences().add('run_code', run(null));
  assert.equal(empty.filter(r => /^(budget|receipts|logs)(\.|\[)/.test(r.path)).length, 0, `run counters offered: ${JSON.stringify(empty.map(r => r.path))}`);
  const computed = createNumericReferences().add('run_code', run({ strategy_return_pct: -0.29, buy_hold_return_pct: 2.38 }));
  assert.ok(computed.some(r => r.path === 'result.strategy_return_pct' && r.value === -0.29), 'computed figures are still citable');
  assert.ok(!computed.some(r => r.path.startsWith('budget')), 'and the budget never is');
});

test('an annualization constant under a square root is not a figure to cite', async () => {
  // The 2026-11-21 benchmark: "Annualized volatility = daily volatility × √365" read "× √(unverified figure)".
  const { hasNumericClaim } = await import('../core/numeric-grounding.mjs');
  for (const text of ['Annualized volatility = daily volatility × √365.', 'It was annualized by sqrt(252).', 'Scaled by the square root of 365.', 'Multiply by √(12) for monthly data.'])
    assert.equal(hasNumericClaim(text), false, text);
  for (const text of ['BTC fell 365 dollars.', 'There were 252 trading days with gains.', 'A √2 move.'])
    assert.equal(hasNumericClaim(text), true, `${text}: still a figure outside an annualizing square root`);
});

test('a price cannot be presented as the size of a move', async () => {
  const refs = createNumericReferences(); refs.add('get_quote', { symbol: 'AAPL', price: 42.5 });
  assert.match((await checkClaims('AAPL lost 42.5 dollars.', { refs })).text, PARTIAL_ANSWER, 'a price is not the amount lost');
  assert.match((await checkClaims('The price gained {{value:a}}%.', { refs })).text, PARTIAL_ANSWER, 'a price is not a percent gain');
  assert.match((await checkClaims('AAPL price was 42.5 dollars.', { refs })).text, /42\.5 \(get_quote: price\)/, 'a price stated as a price is cited');
});

test('a move between two prices reads both ends from one result, in the stated direction', async () => {
  const refs = createNumericReferences();
  const rows = refs.add('get_free_crypto_metrics', { rows: [{ values: { PriceUSD: 100 } }, { values: { PriceUSD: 90 } }] });
  const first = rows.find(row => row.path === 'rows[0].values.PriceUSD').token, last = rows.find(row => row.path === 'rows[1].values.PriceUSD').token;
  assert.doesNotMatch((await checkClaims(`BTC price fell from ${first} to ${last}.`, { refs })).text, PARTIAL_ANSWER);
  assert.doesNotMatch((await checkClaims(`The series declined from ${first} USD to ${last} USD.`, { refs })).text, PARTIAL_ANSWER);
  assert.match((await checkClaims(`The series declined from ${last} USD to ${first} USD.`, { refs })).text, PARTIAL_ANSWER, 'the direction contradicts the values');
  const other = refs.add('get_free_crypto_metrics', { rows: [{ values: { PriceUSD: 80 } }] }).find(row => row.path === 'rows[0].values.PriceUSD').token;
  assert.match((await checkClaims(`BTC price fell from ${first} to ${other}.`, { refs })).text, PARTIAL_ANSWER, 'the two ends come from different results');
});
