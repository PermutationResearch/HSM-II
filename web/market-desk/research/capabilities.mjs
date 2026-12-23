// What the desk can do (owner, 2026-11-13: "what's this capable of doing?" got a generic paragraph that named none of
// the volatility, factor, fundamentals, Bybit/Binance, trenches, pump.fun or report features). The answer comes from
// the live tool map, so a new area shows up without editing a prompt, plus plain example questions per area that the
// card offers as one-click questions. Always offered (no group).
import { GROUPS } from '../../research/core/tool-map.mjs';

/** Plain questions people actually ask, per area; areas without examples are listed under "also". */
export const EXAMPLES = Object.freeze({
  markets: ['Show me the BTC order book', 'Chart the ETH/BTC ratio over the last 90 days', 'Show me the macro board'],
  options: ['What are the most interesting option strategies on ETH right now?', 'Price an ETH iron condor expiring in about three weeks'],
  perps: ['Is funding crazy anywhere right now?', 'Compare BTC funding on Hyperliquid, Bybit and Binance', 'What were the biggest BTC liquidations today?'],
  equities: ['How volatile is NVDA right now?', 'Which hedge funds hold NVDA?', 'What is dark-pool flow buying and selling right now?', "What was Microsoft's revenue last quarter?"],
  series: ["How much of AMD's drop this quarter is just the market?"],
  trenches: ['What was the hottest meme on Robinhood in the last 24h?', 'What are the fomo traders buying right now?', 'What just graduated on pump.fun?'],
  onchain: ['How much NVDA can I sell on Robinhood Chain without moving the price?'],
  prediction: ['Compare the odds of a Fed cut in December on Polymarket and Kalshi', 'Check unemployment markets on Polymarket'],
  lending: ['Show Morpho USDC borrow history'],
  series_research: ['Test this trading rule against historical data'],
  monitoring: ['Watch BTC funding and alert me if it goes above 30% a year'],
  ideas: ['What should I look at right now?'],
  present: ['Make me a PDF report on BTC funding across Hyperliquid, Binance and Bybit', 'Give me a watch report on BTC, ETH, SOL and HYPE'],
});

/** A question about the desk itself. Claude answered these from memory even with the tool offered and named in the
 * instructions (routing eval, 2 runs), so the server answers them with the tool's result in hand. */
export const CAPABILITY_QUESTION = /\b(what (can|could|do|does) (you|this|it|the desk)( \w+)? (do|help)|(you|this|it|the desk)( \w+){0,2} capable of|what (are|is) (you|this|it) (for|able to)|how (do|can|should) i use (you|this|it)|what (should|can) i ask)\b/i;

/** The note the model answers from, short: areas and their examples, what else exists, the limits. */
export const capabilityNote = data => `What this desk can do, from desk_capabilities (the card on screen lists it with one-click examples): ${JSON.stringify({ areas: data.areas.map(a => ({ area: a.area, covers: a.covers, examples: a.examples })), also: data.also, works_with: data.works_with, limits: data.limits })}. Answer briefly from this, highlighting a few areas; do not list every example again.`;

export function createCapabilities({ groups = GROUPS } = {}) {
  return {
    name: 'desk_capabilities',
    description: 'What this research desk can do, by area, with plain example questions. Use when the person asks what you can do, how to use this, or what to ask; answer from it, not from memory.',
    inputSchema: { type: 'object', properties: {}, additionalProperties: false },
    annotations: { readOnlyHint: true },
    handler: () => ({
      kind: 'desk_capabilities',
      areas: groups.filter(g => EXAMPLES[g.id]).map(g => ({ id: g.id, area: g.title, covers: g.ask, examples: EXAMPLES[g.id] })),
      also: groups.filter(g => !EXAMPLES[g.id]).map(g => g.title),
      works_with: ['Paste or drop a chart or screenshot and ask about it', 'Every figure comes from a tool result and shows its source on hover', 'An answer says when data is stale, and when it could only read part of what you asked'],
      limits: 'Research only: no brokerage connection and no orders. Results depend on each source\'s coverage and freshness.',
      presentation_hints: { already_displayed: 'capability card with one-click example questions', note: 'The card lists every area and its examples; answer briefly, highlighting what fits the person, without repeating the whole list.' },
    }),
  };
}
