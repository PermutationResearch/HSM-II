// Nasdaq Trader's public trading-halts feed: the current halts list for US-listed securities, with halt and resumption
// times and Nasdaq's reason codes. Shape checked against a real response on 2026-11-17 (80 items); the code names are
// Nasdaq's own, read the same day from https://www.nasdaqtrader.com/Trader.aspx?id=TradeHaltCodes. Read-only; no key.
import { createHash } from 'node:crypto';

const FEED = 'https://www.nasdaqtrader.com/rss.aspx?feed=tradehalts';
const MAX_BYTES = 2 * 1024 * 1024, MAX_ITEMS = 2000;
const CODES = { T1: 'Halt - News Pending', T2: 'Halt - News Released', T3: 'News and Resumption Times', T5: 'Single Stock Trading Pause in Effect', T6: 'Halt - Extraordinary Market Activity', T7: 'Single Stock Trading Pause/Quotation-Only Period',
  T8: 'Halt - Exchange-Traded-Fund (ETF)', T12: 'Halt - Additional Information Requested by NASDAQ', H4: 'Halt - Non-compliance', H9: 'Halt - Not Current', H10: 'Halt - SEC Trading Suspension', H11: 'Halt - Regulatory Concern',
  O1: 'Operations Halt, Contact Market Operations', IPO1: 'IPO Issue not yet Trading', M1: 'Corporate Action', M2: 'Quotation Not Available', LUDP: 'Volatility Trading Pause', LUDS: 'Volatility Trading Pause - Straddle Condition',
  MWC1: 'Market Wide Circuit Breaker Halt - Level 1', MWC2: 'Market Wide Circuit Breaker Halt - Level 2', MWC3: 'Market Wide Circuit Breaker Halt - Level 3', MWC0: 'Market Wide Circuit Breaker Halt - Carry over from previous day',
  R4: 'Qualifications Issues Reviewed/Resolved; Quotations/Trading to Resume', R9: 'Filing Requirements Satisfied/Resolved; Quotations/Trading To Resume', C3: 'Issuer News Not Forthcoming; Quotations/Trading To Resume',
  C4: 'Qualifications Halt ended; maint. req. met; Resume', C9: 'Qualifications Halt Concluded; Filings Met; Quotes/Trades To Resume', C11: 'Trade Halt Concluded By Other Regulatory Auth,; Quotes/Trades Resume', R1: 'New Issue Available', R2: 'Issue Available',
  IPOQ: 'IPO security released for quotation', IPOE: 'IPO security - positioning window extension', MWCQ: 'Market Wide Circuit Breaker Resumption', M: 'Volatility Trading Pause', D: 'Security deletion from NASDAQ / CQS' };
const NOTE = 'Nasdaq Trader\'s current halts list for US-listed securities on every listing market: the day\'s halts and resumptions, plus older halts that never resumed. It is not a history; a resumed halt leaves the list after its day. Times are published in US Eastern and converted to UTC here; halt_time_et keeps the original. status is halted when no trade-resumption time is published, resumption_scheduled when one lies after retrieval, otherwise resumed. reason is Nasdaq\'s published name for the code; an unknown code keeps a null reason. A halt says nothing about the cause beyond its code.';

const ENTITIES = { amp: '&', lt: '<', gt: '>', quot: '"', apos: '\'', nbsp: ' ' };
const plain = raw => String(raw ?? '').replace(/<!\[CDATA\[([\s\S]*?)\]\]>/g, '$1').replace(/<[^>]*>/g, ' ').replace(/&([a-z]{2,6});/gi, (m, e) => ENTITIES[e.toLowerCase()] ?? m).replace(/\s+/g, ' ').trim();
const blocks = (xml, name) => [...xml.matchAll(new RegExp(`<${name}(?:\\s[^>]*)?>([\\s\\S]*?)</${name}>`, 'g'))].map(m => m[1]);
const field = (block, name) => new RegExp(`<${name}(?:\\s[^>]*)?>([\\s\\S]*?)</${name}>`).exec(block)?.[1] ?? null;
const eastern = new Intl.DateTimeFormat('en-US', { timeZone: 'America/New_York', hourCycle: 'h23', year: 'numeric', month: 'numeric', day: 'numeric', hour: 'numeric', minute: 'numeric', second: 'numeric' });
/** How far US Eastern wall time is from UTC at an instant, in ms (negative: behind UTC). */
const offsetAt = ms => { const p = Object.fromEntries(eastern.formatToParts(new Date(ms)).map(x => [x.type, Number(x.value)])); return Date.UTC(p.year, p.month - 1, p.day, p.hour, p.minute, p.second) - Math.floor(ms / 1000) * 1000; };

/** A US Eastern wall time as the feed writes it (MM/DD/YYYY, HH:MM:SS[.mmm]) to a UTC instant; null when absent or unreadable. */
export function easternToUtc(date, time) {
  const d = /^(\d{2})\/(\d{2})\/(\d{4})$/.exec(date ?? ''), t = /^(\d{2}):(\d{2}):(\d{2})(?:\.(\d{1,3}))?$/.exec(time ?? '');
  if (!d || !t) return null;
  const wall = Date.UTC(Number(d[3]), Number(d[1]) - 1, Number(d[2]), Number(t[1]), Number(t[2]), Number(t[3]), Number((t[4] ?? '0').padEnd(3, '0')));
  if (new Date(wall).getUTCDate() !== Number(d[2]) || new Date(wall).getUTCMonth() !== Number(d[1]) - 1 || Number(t[1]) > 23 || Number(t[2]) > 59 || Number(t[3]) > 59) return null;
  return new Date(wall - offsetAt(wall - offsetAt(wall))).toISOString();
}

function halt(item, nowMs) {
  const get = name => plain(field(item, `ndaq:${name}`)), symbol = get('IssueSymbol'), haltDate = get('HaltDate'), haltTime = get('HaltTime'), halted_at = easternToUtc(haltDate, haltTime);
  if (!/^[A-Z][A-Z0-9.\- ]{0,11}$/.test(symbol) || !halted_at) throw Error('Nasdaq halt identity is missing or malformed');
  const code = get('ReasonCode') || null, price = get('PauseThresholdPrice'), resumeDate = get('ResumptionDate');
  const resumption_quote_at = easternToUtc(resumeDate, get('ResumptionQuoteTime')), resumption_trade_at = easternToUtc(resumeDate, get('ResumptionTradeTime'));
  return { symbol, name: get('IssueName') || null, market: get('Market') || null, reason_code: code, reason: code && Object.hasOwn(CODES, code) ? CODES[code] : null, halted_at, halt_date: `${haltDate.slice(6)}-${haltDate.slice(0, 2)}-${haltDate.slice(3, 5)}`, halt_time_et: haltTime,
    pause_threshold_price: /^\d+(\.\d+)?$/.test(price) ? Number(price) : null, resumption_quote_at, resumption_trade_at,
    status: !resumption_trade_at ? 'halted' : Date.parse(resumption_trade_at) > nowMs ? 'resumption_scheduled' : 'resumed' };
}

export function createNasdaqHalts({ fetchImpl = fetch, now = () => Date.now() } = {}) {
  return {
    async halts({ symbol, active_only = false, limit = 50 } = {}) {
      if (symbol !== undefined && (typeof symbol !== 'string' || !/^[A-Z][A-Z0-9.\-]{0,9}$/.test(symbol))) throw Error('symbol must be an upper-case ticker such as AAPL');
      if (typeof active_only !== 'boolean') throw Error('active_only must be true or false');
      if (!Number.isSafeInteger(limit) || limit < 1 || limit > 100) throw Error('limit must be an integer from 1 to 100');
      const response = await fetchImpl(new URL(FEED), { headers: { accept: 'application/rss+xml, text/xml' }, redirect: 'error', signal: AbortSignal.timeout(12000) });
      if (!response.ok) throw Error(`Nasdaq Trader returned HTTP ${response.status}`);
      const chunks = []; let bytes = 0;
      for await (const chunk of response.body) { bytes += chunk.length; if (bytes > MAX_BYTES) { await response.body.cancel?.().catch(() => {}); throw Error('Nasdaq Trader response exceeded 2 MiB; no result accepted'); } chunks.push(chunk); }
      const raw = Buffer.concat(chunks).toString('utf8'), cut = raw.indexOf('<item'), head = cut < 0 ? raw : raw.slice(0, cut), items = blocks(raw, 'item'), listed = Number(plain(field(head, 'ndaq:numItems')));
      if (!/<rss[\s>]/.test(raw) || plain(field(head, 'title')) !== 'NASDAQTrader.com' || plain(field(head, 'description')) !== 'NASDAQ Trade Halts') throw Error('The response is not the Nasdaq Trader halts feed; no result accepted');
      if (!Number.isSafeInteger(listed) || listed !== items.length || items.length > MAX_ITEMS) throw Error('Nasdaq Trader halts feed contract changed; no result accepted');
      const fetchedMs = now(), all = items.map(i => halt(i, fetchedMs)).sort((a, b) => b.halted_at.localeCompare(a.halted_at));
      const matched = all.filter(h => (!symbol || h.symbol === symbol) && (!active_only || h.status !== 'resumed')), rows = matched.slice(0, limit), fetched_at = new Date(fetchedMs).toISOString(), built = Date.parse(plain(field(head, 'pubDate')));
      return { kind: 'trading_halts', source: 'Nasdaq Trader trade halts RSS', source_url: FEED, fetched_at, observed_at: Math.floor(fetchedMs / 1000), source_as_of: Number.isFinite(built) ? new Date(built).toISOString() : null,
        source_sha256: createHash('sha256').update(raw).digest('hex'), note: NOTE, rows, returned: rows.length, matched: matched.length, listed: all.length, halted_now: all.filter(h => h.status === 'halted').length,
        partial: matched.length > rows.length, filters: { symbol: symbol ?? null, active_only }, coverage: 'The whole current list as published; newest halt first. Not a history of past halts.' };
    },
  };
}

export function createTools(context = {}) {
  const reader = createNasdaqHalts(context);
  return [{ name: 'get_trading_halts',
    description: 'Read the current US trading-halts list from Nasdaq Trader: each halted security\'s symbol, listing market, halt time, Nasdaq reason code and its published name (news pending, volatility pause, regulatory concern, circuit breaker), and the quote and trade resumption times with a status of halted, resumption scheduled or resumed. Filter by symbol or to halts not yet resumed. Use for whether a stock is halted now or was halted today and when it resumes. The list covers today plus older halts never resumed; it is not a halt history and does not say why beyond the code.',
    inputSchema: { type: 'object', properties: { symbol: { type: 'string', pattern: '^[A-Z][A-Z0-9.\\-]{0,9}$' }, active_only: { type: 'boolean' }, limit: { type: 'integer', minimum: 1, maximum: 100 } }, additionalProperties: false },
    annotations: { readOnlyHint: true, destructiveHint: false, openWorldHint: true }, handler: args => reader.halts(args) }];
}
