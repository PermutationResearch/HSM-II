// Public Deribit market data. Prices are indicative and option prices are in the instrument's quoted units.
export function createDeribitOptions({ fetchImpl = fetch, now = () => Date.now() } = {}) {
  async function read(method, params) {
    const url = new URL(`https://www.deribit.com/api/v2/public/${method}`);
    for (const [key, value] of Object.entries(params)) url.searchParams.set(key, String(value));
    const response = await fetchImpl(url, { signal: AbortSignal.timeout(8000) });
    if (!response.ok) throw new Error(`Deribit returned HTTP ${response.status}`);
    const body = await response.json();
    if (body.error || body.result == null) throw new Error(`Deribit ${body.error?.message || 'returned no data'}`);
    return body.result;
  }
  function currency(value) {
    if (!['BTC', 'ETH'].includes(value)) throw new Error('Currency must be BTC or ETH');
    return value;
  }
  return {
    async chain({ currency: asset, limit = 100 }) {
      currency(asset);
      if (!Number.isInteger(limit) || limit < 1 || limit > 500) throw new Error('Limit must be 1–500');
      const rows = await read('get_book_summary_by_currency', { currency: asset, kind: 'option' });
      if (!Array.isArray(rows)) throw new Error('Invalid Deribit option chain');
      return { source: 'Deribit public option book summaries', observed_at: Math.floor(now() / 1000), currency: asset, total: rows.length, truncated: rows.length > limit, rows: rows.slice(0, limit), note: 'Indicative snapshots, not guaranteed executable prices; option prices use the instrument quote currency and mark IV is percent.' };
    },
    async ticker({ instrument_name }) {
      if (typeof instrument_name !== 'string' || !/^(BTC|ETH)-[A-Z0-9.-]{3,60}$/.test(instrument_name)) throw new Error('Provide a BTC or ETH Deribit instrument name');
      const quote = await read('ticker', { instrument_name });
      return { source: 'Deribit public ticker', observed_at: Math.floor(now() / 1000), quote, note: 'Provider Greeks and implied volatility are estimates; a reported zero is a value, not missing data. Quotes are not guaranteed fills.' };
    },
    async dvol({ currency: asset }) {
      currency(asset); const end = now();
      const result = await read('get_volatility_index_data', { currency: asset, start_timestamp: end - 86400000, end_timestamp: end, resolution: '3600' });
      if (!Array.isArray(result.data)) throw new Error('Invalid Deribit volatility index response');
      return { source: 'Deribit public volatility index', currency: asset, observed_at: Math.floor(end / 1000), rows: result.data, note: 'Rows are provider timestamp, open, high, low, close; the latest interval may be incomplete.' };
    },
  };
}
