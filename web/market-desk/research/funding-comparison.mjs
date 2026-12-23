// Local arithmetic over retained venue observations. This tool never fetches a source.
const VENUES = ['hyperliquid', 'bybit', 'binance', 'backpack'];
const HANDLE = /^ev_[0-9a-f]{16}$/;
const marketMatches = (market, coin) => [coin, `${coin}USDT`, `${coin}-USDT`, `${coin}_USDC_PERP`, `${coin}-USDC`].includes(String(market).toUpperCase());
const stamp = value => Number.isSafeInteger(value) && value >= 0 && Number.isFinite(new Date(value * 1000).valueOf()) ? new Date(value * 1000).toISOString() : null;
const dollars = value => Number.isFinite(value) ? Number(value.toFixed(8)) : null;

export function createFundingComparison({ evidence } = {}) {
  return {
    name: 'compare_funding',
    description: 'Calculate a funding-only carry comparison from retained get_funding evidence_ids, including completed funding task results. No source requests. First read each requested venue with get_funding; then pass its handles and every requested venue, even unavailable ones. Supply the explicit symbol, position side, USD-equivalent notional and holding hours. Returns latest-rate and recent-mean unchanged scenarios, source/payment/observation times, and nulls for missing venues or costs. The interactive comparison is displayed automatically; cost_simulator is an unrelated hosting model.',
    inputSchema: { type: 'object', properties: {
      evidence_ids: { type: 'array', maxItems: 4, uniqueItems: true, items: { type: 'string', pattern: '^ev_[0-9a-f]{16}$' } },
      venues: { type: 'array', minItems: 1, maxItems: 4, uniqueItems: true, items: { type: 'string', enum: VENUES } },
      symbol: { type: 'string', minLength: 1, maxLength: 32 }, side: { type: 'string', enum: ['long', 'short'] },
      notional_usd: { type: 'number', minimum: 1, maximum: 50000000 }, hold_hours: { type: 'number', minimum: 0, maximum: 8760 },
    }, required: ['evidence_ids', 'venues', 'symbol', 'side', 'notional_usd', 'hold_hours'], additionalProperties: false },
    annotations: { readOnlyHint: true, openWorldHint: false },
    handler: ({ evidence_ids, venues, symbol, side, notional_usd, hold_hours }) => {
      if (!Array.isArray(evidence_ids) || evidence_ids.length > 4 || new Set(evidence_ids).size !== evidence_ids.length || evidence_ids.some(id => !HANDLE.test(id))) throw Error('Provide up to four distinct retained evidence handles');
      if (!Array.isArray(venues) || !venues.length || venues.length > 4 || new Set(venues).size !== venues.length || venues.some(v => !VENUES.includes(v))) throw Error('Provide distinct supported requested venues');
      if (!['long', 'short'].includes(side) || !Number.isFinite(notional_usd) || notional_usd < 1 || notional_usd > 50000000 || !Number.isFinite(hold_hours) || hold_hours < 0 || hold_hours > 8760) throw Error('Supply the explicit side, positive notional and holding hours');
      const coin = String(symbol ?? '').trim().toUpperCase();
      if (!/^[A-Z0-9:_-]{1,32}$/.test(coin)) throw Error('Supply one market symbol');
      const sources = new Map();
      for (const id of evidence_ids) {
        const record = evidence.get(id), d = record.payload, task = record.tool === 'check_async_task' && d?.task?.tool === 'get_funding' && d.task.status === 'done';
        if ((record.tool !== 'get_funding' && !task) || d?.kind !== 'perp_funding') throw Error(`${id} is not a retained funding observation`);
        if (!venues.includes(d.venue) || !marketMatches(d.symbol, coin) || (record.args?.symbol && !marketMatches(record.args.symbol, coin))) throw Error(`${id} does not match the requested venue and symbol`);
        if (sources.has(d.venue)) throw Error(`Supply one observation per venue: ${d.venue}`);
        sources.set(d.venue, { id, d });
      }
      const partial = [], source_records = [], sign = side === 'long' ? 1 : -1;
      const rows = venues.map(venue => {
        const held = sources.get(venue), d = held?.d;
        const observed = stamp(d?.observed_at), payment = stamp(d?.current?.time), interval = d?.interval_hours;
        const valid = d?.unit === 'decimal per payment' && d.rate_type === 'realized' && Number.isFinite(d.current?.rate) && Number.isFinite(interval) && interval > 0 && observed && payment && d.current.time <= d.observed_at;
        const cost = valid ? dollars(sign * notional_usd * d.current.rate * hold_hours / interval) : null;
        const mean = d?.mean_per_payment ?? d?.mean_hourly;
        const meanCost = valid && d.coverage?.partial !== true && Number.isFinite(mean) ? dollars(sign * notional_usd * mean * hold_hours / interval) : null;
        const status = cost === null ? 'Unavailable' : d.coverage?.partial === true ? 'Latest payment only; history incomplete' : 'Observed payment; hypothetical carry';
        if (cost === null) partial.push({ venue, reason: held ? 'Retained data lacks a valid realized rate, interval or timestamp' : 'No retained funding observation supplied' });
        if (held) source_records.push({ venue, evidence_id: held.id, source: d.source, market: d.symbol, observed_at: d.observed_at, payment_at: d.current?.time ?? null, coverage: d.coverage ?? null });
        return { venue, status, funding_cost_usd: cost, recent_mean_funding_cost_usd: meanCost,
          rate_pct: valid ? dollars(d.current.rate * 100) : null, interval_hours: valid ? interval : null,
          payment_utc: payment, observed_utc: observed, source_evidence: held?.id ?? null,
          fees_usd: null, execution_cost_usd: null, total_cost_usd: null };
      });
      return { kind: 'funding_comparison', source: 'Retained direct venue funding observations', symbol: coin, side, notional_usd, hold_hours,
        funding_complete: partial.length === 0, rows, source_records, partial,
        formula: 'signed funding cost = notional × decimal rate per payment × holding hours / payment interval hours; long +1, short -1',
        note: `Funding-only ${side} scenario, USD-equivalent notional ${notional_usd}, ${hold_hours} hours. Positive cost is paid; negative cost is received. Latest realized payments and recent observed means are held unchanged, not forecast. Venue timestamps and historical windows can differ. Predictions are excluded. USD-equivalent amounts assume constant notional in each venue\'s quote currency; no FX conversion is measured. Fees, execution costs, collateral financing and price P&L are not included; total cost is unavailable, not zero. Incomplete history withholds the mean scenario.` };
    },
  };
}
