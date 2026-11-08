// research-core library entry (2026-11-08). createResearchDesk gives a program the research desk without the workspace
// server or the host app: the source tools, the stateful desk tools (series, studies, watches, ideas, memory,
// run_code, health), and ask() to run one research turn with a model call you pass in (or a provider by name).
// Everything it writes goes under one home (RESEARCH_HOME by default). It imports only research/ modules and Node.
import { ensureHome, researchHome } from './research-home.mjs';
import { createDeskExtensions } from './desk-extensions.mjs';
import { sourceTools } from './source-tools.mjs';
import { runAgentTurn } from './local-research-agent.mjs';
import { createProviders } from './providers.mjs';
import { createRecallJudge } from './recall-judge.mjs';
import { createMarketData } from './market-data.mjs';
import { createHyperliquidCandles } from './hyperliquid-candles.mjs';
import { createKalshi } from './kalshi.mjs';
import { createMorpho } from './morpho.mjs';
import { createKalshiRanking } from './top-markets.mjs';
import { createHyperliquidPerps } from './hyperliquid-perps.mjs';
import { createBackpackPerps } from './backpack-perps.mjs';
import { createOkxLiquidations } from './okx-liquidations.mjs';
import { createAave } from './aave.mjs';
import { createCoinbase } from './coinbase.mjs';
import { createBinance } from './binance.mjs';
import { createPolymarketGamma } from './polymarket-gamma.mjs';
import { createRobinhoodChain } from './robinhood-chain.mjs';
import { createDeskMcp } from './desk-mcp.mjs';
import { createSolanaToken } from './solana-token.mjs';
import { createDexscreener } from './dexscreener.mjs';
import { createDefillamaProtocols } from './defillama-protocols.mjs';
import { createNasdaqCalendar } from './nasdaq-calendar.mjs';
import { createThelma } from './thelma.mjs';

export { researchHome } from './research-home.mjs';
export { PROVIDER_INFO } from './providers.mjs';

/**
 * @param {object} [options]
 * @param {string} [options.home] state directory (default RESEARCH_HOME, then MARKET_DESK_HOME, then ~/.market-desk)
 * @param {Function} [options.fetchImpl] fetch for every source (tests pass a fake)
 * @param {Function} [options.hostTools] more tools from a host app, merged after the desk's own
 */
export function createResearchDesk({ home = researchHome(), fetchImpl = fetch, hostTools = () => [], env = process.env } = {}) {
  ensureHome(home);
  const r = { fetchImpl };
  const kalshi = createKalshi(r), sources = sourceTools({ marketData: createMarketData(), hyperliquidCandles: createHyperliquidCandles(r), kalshi, morpho: createMorpho(r), kalshiRanking: createKalshiRanking(r),
    hyperliquidPerps: createHyperliquidPerps(r), backpackPerps: createBackpackPerps(r), okxLiquidations: createOkxLiquidations(r), aave: createAave(r), coinbase: createCoinbase(r), binance: createBinance(r),
    polymarketGamma: createPolymarketGamma(r), robinhoodChain: createRobinhoodChain(r), deskMcp: createDeskMcp({ fetchImpl }), solana: createSolanaToken(r), dexscreener: createDexscreener(r),
    defillama: createDefillamaProtocols(r), nasdaq: createNasdaqCalendar(r), thelma: createThelma(r) });
  const host = () => [...sources, ...hostTools()];
  const desk = createDeskExtensions({ home, hostTools: host, fetchImpl });
  const providers = createProviders({ env, fetchImpl });
  const tools = () => [...host(), ...desk.tools()];

  /** One research turn. Pass modelCall({messages, tools}) or provider ('anthropic', 'openai', 'ollama'). */
  async function ask(question, { modelCall, provider, emit = () => {}, history = [], signal } = {}) {
    const call = modelCall ?? providers.calls[provider];
    if (!call) throw new Error('ask needs a modelCall or a provider: anthropic, openai or ollama');
    const events = [];
    const answer = await runAgentTurn({ question, history, tools: [...host(), ...desk.tools({ emit: e => { events.push(e); emit(e); }, question, judge: createRecallJudge((input, options) => call(input, { ...options, signal })) })], evidenceStore: desk.evidence, modelCall: (input, options) => call(input, { ...options, signal }), emit: e => { events.push(e); emit(e); }, signal });
    return { answer, events };
  }
  return { home, tools, ask, desk, providers, start: () => desk.start(), close: () => desk.close() };
}
