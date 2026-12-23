// Interaction eval (2026-11-11): does a card that can answer a follow-up locally save a model turn, and what does each
// answer cost? Two arms over the same cases and the same data:
//   static     the person asks the follow-up; the model answers it in a second turn (the payload is in context).
//   interactive the card already holds the asked cut; the engine answers it with no model call.
// The data is a stub payload per case, so the eval measures turns and tokens, not the connector. A live provider is
// required for real numbers; the scorer never invents a token count.
import { runAgentTurn } from '../core/local-research-agent.mjs';

const option = () => ({
  kind: 'options_payoff', source: 'Deribit public market data', exchange: 'deribit', underlying: 'BTC',
  observed_at: 1794388208, index: 73709.83, first_expiry: '2026-11-27', quote_kind: 'mark',
  legs: [{ instrument: 'BTC-27NOV26-95000-C', type: 'call', strike: 95000, expiry: '2026-11-27', side: 'long', quantity: 1,
    mark: 25.93, bid: 25.5, ask: 26.3, open_interest: 1200, volume: 80, iv: 0.5053, iv_pct: 50.53, delta: 0.0101 }],
  breakevens: [95025.93], probability_of_profit: 0.4,
  curves: { at_expiry: [[60000, -25.93], [95000, -25.93], [100000, 474.07]] },
});
const funding = () => ({
  kind: 'perp_funding', source: 'Hyperliquid public API', venue: 'hyperliquid', symbol: 'BTC', observed_at: 1794388200,
  current: { rate: 0.0008, rate_pct: 0.08 }, mean_hourly: 0.0002, mean_annualized: 1.752,
  history: Array.from({ length: 168 }, (_, i) => ({ time: 1794388200 - i * 3600, rate: 0.0001 + i / 1e6 })),
});
const series = () => ({
  kind: 'price_series', source: 'Coin Metrics', series_id: 'btc-close', symbol: 'BTC', interval: '1d',
  observed_at: 1794388200, summary: 'BTC daily close, 90 points.',
  rows: Array.from({ length: 90 }, (_, i) => ({ time: 1794388200 - (89 - i) * 86400, close: 60000 + i * 150 })),
});
const lending = () => ({
  kind: 'lending_compare', source: 'Morpho and Aave public data', observed_at: 1794388200, asset: 'USDC', chains: ['Robinhood Chain'],
  rows: [
    { protocol: 'Morpho', chain: 'Robinhood Chain', market: 'USDC', supply_apy: 4.2, borrow_apy: 5.6, utilization: 0.74, supply_usd: 12000000, usable: true },
    { protocol: 'Aave', chain: 'Robinhood Chain', market: 'USDC', supply_apy: 3.8, borrow_apy: 6.1, utilization: 0.68, supply_usd: 8000000, usable: true },
  ],
  best_supply: { protocol: 'Morpho', supply_apy: 4.2 }, cheapest_borrow: { protocol: 'Morpho', borrow_apy: 5.6 },
});

const c = (id, question, followup, payload, path, value) => ({ id, question, followup, path, value, payload });

// Twenty follow-ups a person would plausibly ask after the card appears. Each one names a value the payload already
// holds, so the interactive arm can answer it from the card; the static arm must ask the model.
export const INTERACTION_CASES = Object.freeze([
  c('option-mark', 'Price a BTC 95000 call expiring end of month.', 'What is its mark?', option(), 'legs.0.mark', 25.93),
  c('option-bid', 'Price a BTC 95000 call expiring end of month.', 'What is the bid?', option(), 'legs.0.bid', 25.5),
  c('option-ask', 'Price a BTC 95000 call expiring end of month.', 'What is the ask?', option(), 'legs.0.ask', 26.3),
  c('option-oi', 'Price a BTC 95000 call expiring end of month.', 'How much open interest is on it?', option(), 'legs.0.open_interest', 1200),
  c('option-breakeven', 'Price a BTC 95000 call expiring end of month.', 'Where does it break even?', option(), 'breakevens.0', 95025.93),
  c('funding-rate', 'What is BTC funding on Hyperliquid right now?', 'What is the hourly rate?', funding(), 'current.rate', 0.0008),
  c('funding-pct', 'What is BTC funding on Hyperliquid right now?', 'What is that in percent per hour?', funding(), 'current.rate_pct', 0.08),
  c('funding-mean', 'What is BTC funding on Hyperliquid right now?', 'What has the mean hourly rate been?', funding(), 'mean_hourly', 0.0002),
  c('funding-annual', 'What is BTC funding on Hyperliquid right now?', 'What does that annualize to?', funding(), 'mean_annualized', 1.752),
  c('funding-last', 'What is BTC funding on Hyperliquid right now?', 'What was the oldest hourly rate in the window?', funding(), 'history.167.rate', 0.0001 + 167 / 1e6),
  c('series-last', 'Show the BTC daily close for the last 90 days.', 'What was the last close?', series(), 'rows.89.close', 73350),
  c('series-first', 'Show the BTC daily close for the last 90 days.', 'What was the first close in the window?', series(), 'rows.0.close', 60000),
  c('series-mid', 'Show the BTC daily close for the last 90 days.', 'What was the close 45 days in?', series(), 'rows.44.close', 66600),
  c('series-interval', 'Show the BTC daily close for the last 90 days.', 'At what interval is the series?', series(), 'interval', '1d'),
  c('series-symbol', 'Show the BTC daily close for the last 90 days.', 'Which symbol is this?', series(), 'symbol', 'BTC'),
  c('lending-supply', 'Where is USDC supply paying the most?', 'What is Morpho\'s supply APY?', lending(), 'rows.0.supply_apy', 4.2),
  c('lending-borrow', 'Where is USDC supply paying the most?', 'What does borrowing cost on Morpho?', lending(), 'rows.0.borrow_apy', 5.6),
  c('lending-util', 'Where is USDC supply paying the most?', 'What is Morpho\'s utilization?', lending(), 'rows.0.utilization', 0.74),
  c('lending-size', 'Where is USDC supply paying the most?', 'How much USDC is supplied there?', lending(), 'rows.0.supply_usd', 12000000),
  c('lending-best', 'Where is USDC supply paying the most?', 'Which protocol is the cheapest to borrow from?', lending(), 'cheapest_borrow.protocol', 'Morpho'),
]);

const at = (value, path) => String(path).split('.').filter(Boolean).reduce((here, key) => here == null ? undefined : here[/^\d+$/.test(key) ? Number(key) : key], value);
const norm = value => String(value).toLowerCase().replaceAll(',', '').replaceAll(' ', '');
const figure = (text, value) => norm(text).includes(norm(value));

/** Meter a model call; one record per call with provider-reported input and output tokens. */
export function meter(call) {
  const usage = [];
  const wrapped = async (input, options = {}) => call(input, { ...options, onUsage: u => { usage.push(u); options.onUsage?.(u); } });
  return { wrapped, usage, tokens: () => usage.reduce((t, u) => t + (Number.isFinite(u?.input_tokens) ? u.input_tokens : 0) + (Number.isFinite(u?.output_tokens) ? u.output_tokens : 0), 0), calls: () => usage.length };
}

const toolName = k => k.payload.kind === 'perp_funding' ? 'get_funding' : k.payload.kind === 'price_series' ? 'get_series' : k.payload.kind === 'lending_compare' ? 'compare_lending' : 'options_payoff';
const stub = (name, payload) => ({ name, description: `Fixture ${name}`, inputSchema: { type: 'object', properties: {}, additionalProperties: true }, handler: () => payload });

/** One case, both arms. The static arm asks the model again; the interactive arm reads the card's payload. */
export async function runCase(k, { modelCall }) {
  try {
  const tool = stub(toolName(k), k.payload);
  const run = async (question, memoryContext, call) => {
    const events = [];
    const answer = await runAgentTurn({ toolMap: false, question, tools: [tool], memoryContext, modelCall: call, emit: e => events.push(e), evidenceStore: null, threadId: `interaction-${k.id}` });
    return { answer, events };
  };
  const staticMeter = meter(modelCall), staticStarted = Date.now();
  const first = await run(k.question, null, staticMeter.wrapped);
  const second = await run(k.followup, `Earlier result (not evidence): ${JSON.stringify(k.payload)}`, staticMeter.wrapped);
  const staticMs = Date.now() - staticStarted;

  const interactiveMeter = meter(modelCall), interactiveStarted = Date.now();
  const once = await run(k.question, null, interactiveMeter.wrapped);
  const interactiveMs = Date.now() - interactiveStarted;
  const local = at(k.payload, k.path);

  return {
    id: k.id,
    static: { calls: staticMeter.calls(), tokens: staticMeter.tokens(), ms: staticMs, correct: figure(second.answer, k.value), answer: second.answer },
    interactive: { calls: interactiveMeter.calls(), tokens: interactiveMeter.tokens(), ms: interactiveMs, correct: local === k.value || String(local) === String(k.value), value: local },
    first_ok: Boolean(first.answer),
    once_ok: Boolean(once.answer),
  };
  } catch (error) { return { id: k.id, error: String(error?.message ?? error).slice(0, 300) }; }
}

export async function runInteractionEval({ cases = INTERACTION_CASES, modelCall, limit, only, onCase } = {}) {
  const chosen = cases.filter(k => (!only || only.has(k.id))).slice(0, limit ?? cases.length);
  const rows = [], voided = [];
  for (const k of chosen) {
    const row = await runCase(k, { modelCall });
    if (row.error) voided.push(row); else rows.push(row);
    onCase?.(k, row);
  }
  const sum = key => rows.reduce((t, r) => t + r[key].tokens, 0), correct = key => rows.filter(r => r[key].correct).length;
  const staticCorrect = correct('static'), interactiveCorrect = correct('interactive');
  return {
    rows,
    static: { correct: staticCorrect, calls: rows.reduce((t, r) => t + r.static.calls, 0), tokens: sum('static'), tokens_per_correct: staticCorrect ? Math.round(sum('static') / staticCorrect) : null, wall_ms: rows.reduce((t, r) => t + r.static.ms, 0) },
    interactive: { correct: interactiveCorrect, calls: rows.reduce((t, r) => t + r.interactive.calls, 0), tokens: sum('interactive'), tokens_per_correct: interactiveCorrect ? Math.round(sum('interactive') / interactiveCorrect) : null, wall_ms: rows.reduce((t, r) => t + r.interactive.ms, 0) },
    cases: chosen.length,
    void: voided.length,
    void_cases: voided.map(r => ({ id: r.id, error: r.error })),
  };
}
