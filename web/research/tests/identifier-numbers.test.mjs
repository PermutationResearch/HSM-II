// A number inside an identifier (rsi_14, ma_50) is the tool's own figure (2026-11-10). A demo answer wrote
// "RSI(14.46)" citing buy_hold_return_pct: the period 14 lived only in the string "rsi_14", typed numbers are not
// allowed, so the model took the closest-looking citation and a wrong number showed as verified.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createNumericReferences } from '../core/grounded-numbers.mjs';
import { runAgentTurn } from '../core/local-research-agent.mjs';

const backtest = { kind: 'series_backtest', symbol: 'BTC', rule: [{ feature: 'rsi_14', op: '<=', value: 30 }], hold: 10, trades: 47, buy_hold_return_pct: 14.46 };

test('the period inside rsi_14 gets a citation of its own', () => {
  const refs = createNumericReferences().add('series_backtest', backtest);
  assert.deepEqual(refs.filter(r => r.path === 'rule[0].feature').map(r => r.value), [14]);
});

test('an answer can cite the RSI period with its own token, so it renders as 14, not another field', async () => {
  const tool = { name: 'series_backtest', description: 'Backtest a rule.', inputSchema: { type: 'object', properties: {} }, handler: () => backtest };
  let call = 0;
  const answer = await runAgentTurn({ question: 'Backtest buying BTC when RSI is under 30', tools: [tool], emit: () => {},
    modelCall: async input => {
      if (call++ === 0) return { content: '', tool_calls: [{ function: { name: 'series_backtest', arguments: {} } }] };
      const tool = input.messages.filter(m => m.role === 'tool').at(-1), refs = JSON.parse(String(tool.content)).numeric_references ?? [];
      const token = path => refs.find(r => r.path === path)?.token, period = token('rule[0].feature'), level = token('rule[0].value'), trades = token('trades');
      assert.ok(period, 'the RSI period is offered as a citation');
      return { content: `It bought when RSI(${period}) was at or below ${level} and made ${trades} trades.`, tool_calls: [] };
    } });
  assert.match(answer, /RSI\(14\b/, answer);
  assert.doesNotMatch(answer, /14\.46|could not be verified/, answer);
});

// A demo answer about Aave lost its TVL sentence: "Aave V3" counted as an unverified figure (2026-11-10).
test('a version name such as Aave V3 is not a figure; a real figure still is', async () => {
  const { hasNumericClaim } = await import('../core/numeric-grounding.mjs');
  assert.equal(hasNumericClaim('Aave V3 is a lending protocol, like Uniswap v4 is a DEX.', { allow: [] }), false);
  assert.equal(hasNumericClaim('Aave V3 holds 15 billion.', { allow: [] }), true);
});

// Demo answers lost sentences over "24-hour" and a year inside a market title (2026-11-10).
test('"24-hour" and a year in a title are not figures; counts and window lengths still are', async () => {
  const { hasNumericClaim } = await import('../core/numeric-grounding.mjs');
  for (const t of ['The top event by 24-hour volume was the Fed decision.', 'Kalshi lists "Fed rate cut before 2027?".', 'The 2026 midterms market leads.']) assert.equal(hasNumericClaim(t, { allow: [] }), false, t);
  for (const t of ['Volume was 2027 contracts.', 'TVL rose 24 percent.', 'It covers a 30-day window.']) assert.equal(hasNumericClaim(t, { allow: [] }), true, t);
});

// "The week beginning in November of 966": the calendar's count of companies cited where a day or year belongs (2026-11-10).
test('a citation placed right after a month must be a day, date or year field', async () => {
  const refs = createNumericReferences(), r = refs.add('earnings_calendar', { total: 966, from_day: 11 }), tok = p => r.find(x => x.path === p).token;
  assert.equal(refs.resolve(`The week beginning in November of ${tok('total')}.`), null, 'a count in a date slot is refused');
  assert.notEqual(refs.resolve(`Nasdaq lists ${tok('total')} reports for the week of November 11.`), null, 'the same count in a sentence is fine');
  assert.notEqual(refs.resolve(`From November ${tok('from_day')}.`), null, 'a day field after a month is fine');
  const tool = { name: 'earnings_calendar', description: 'Earnings.', inputSchema: { type: 'object', properties: {} }, handler: () => ({ kind: 'earnings_calendar', from: '2026-11-11', to: '2026-11-17', total: 966 }) };
  let call = 0;
  const answer = await runAgentTurn({ question: 'Which companies report this week?', tools: [tool], emit: () => {},
    modelCall: async input => {
      if (call++ === 0) return { content: '', tool_calls: [{ function: { name: 'earnings_calendar', arguments: {} } }] };
      const refsSeen = JSON.parse(String(input.messages.filter(m => m.role === 'tool').at(-1)?.content ?? '{}')).numeric_references ?? [];
      const total = refsSeen.find(x => x.path === 'total')?.token;
      return { content: total ? `The calendar covers the week beginning in November of ${total}.` : 'No calendar.', tool_calls: [] };
    } });
  assert.doesNotMatch(answer, /November of 966/, answer);
});

// "It eased from 1.50 on 1.50": a value cited where its own date belongs (its period_high_date; 2026-11-11).
test('a value that has a date beside it is refused right after on, for, since or as of; other numbers are not', () => {
  const refs = createNumericReferences(), r = refs.add('bitcoin_chain_metric', { latest: 1.36, period_high: 1.5, period_high_date: '2026-11-03', days: 30, trades: 47, rows: [{ date: '2026-11-10', value: 1.36 }] });
  const tok = p => r.find(x => x.path === p).token;
  assert.equal(refs.resolve(`It eased from ${tok('period_high')} on ${tok('period_high')}.`), null);
  assert.equal(refs.resolve(`Latest is ${tok('latest')} for ${tok('rows[0].value')}.`), null);
  for (const ok of [`It peaked at ${tok('period_high')} on Nov 3.`, `Held for ${tok('days')} days.`, `It traded on ${tok('trades')} days.`]) assert.notEqual(refs.resolve(ok), null, ok);
});

// "Best place to park USDC" lost the sentence naming its market: "PT-reUSD-10DEC2026" counted as figures (2026-11-11).
test('a date-coded token name such as PT-reUSD-10DEC2026 is a name; figures beside it are still figures', async () => {
  const { hasNumericClaim } = await import('../core/numeric-grounding.mjs');
  for (const t of ['The best usable supply is Morpho on Ethereum, the PT-reUSD-10DEC2026 market.', 'Use the PT-sUSDe-27MAR2025 pool.']) assert.equal(hasNumericClaim(t, { allow: [] }), false, t);
  assert.equal(hasNumericClaim('The PT-reUSD-10DEC2026 market pays 8.1%.', { allow: [] }), true);
});
