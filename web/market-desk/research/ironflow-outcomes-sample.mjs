// A bounded dataset-viewer sample is not a complete trade history or maker replay.
export function summarizeOutcomeSample(viewerResponse) {
  if (!Array.isArray(viewerResponse?.rows)) throw Error('Expected dataset viewer rows');
  const markets = new Map(); let rejected = 0;
  for (const entry of viewerResponse.rows) {
    const row = entry?.row;
    if (!row || !Number.isSafeInteger(row.market_id) || typeof row.market !== 'string' ||
        !Number.isFinite(row.price) || row.price < 0 || row.price > 1 ||
        !Number.isFinite(row.size) || row.size < 0 || !Number.isFinite(row.notional_usd) || row.notional_usd < 0 ||
        typeof row.crossed !== 'boolean' || typeof row.dir !== 'string') { rejected++; continue; }
    const current = markets.get(row.market_id) || { market_id: row.market_id, market: row.market, fills: 0, trade_fills: 0, taker_trade_fills: 0, taker_notional_usd: 0, other_fills: 0 };
    if (current.market !== row.market) throw Error('A market ID has conflicting names in this sample');
    current.fills++;
    if (row.dir === 'Buy' || row.dir === 'Sell') {
      current.trade_fills++;
      if (row.crossed) { current.taker_trade_fills++; current.taker_notional_usd += row.notional_usd; }
    } else current.other_fills++;
    markets.set(row.market_id, current);
  }
  return { schema: 'ironflow-outcome-sample/v1', rows: viewerResponse.rows.length, rejected, markets: [...markets.values()].sort((a,b)=>a.market_id-b.market_id), note: 'Partial dataset-viewer sample, not a complete market window or an execution backtest. Taker trade fills only; no inferred quote depth or fill probability.' };
}
