// Representative result contracts from the named production readers. All figures
// here are deterministic test fixtures, never a claim about a live market.
const at = 1795046400, day = 86400;
const fixture = (id, tool, shape, payload, checks) => ({ id, tool, label: `Fixture ${id} result`, shape,
  payload: { source: `Fixture ${id} data · not live`, observed_at: at, ...payload }, checks });

export const FEATURE_FIXTURES = [
  fixture('macro', 'get_macro_board', 'sources/macro-board: source/observed_at/quotes (no kind)', {
    quotes: [{ label: 'S&P 500', symbol: 'xyz:SP500', status: 'available', price: 6020, price_basis: 'mid', change_pct: 2.5, funding: .00001 },
      { label: 'Gold', symbol: 'xyz:GOLD', status: 'available', price: 2650, price_basis: 'mark', change_pct: -1.25, funding: -.00001 }],
    note: 'Perpetual mid/mark prices. Change versus the provider previous-day price.',
  }, { text: ['S&P 500', 'Gold'], comparison: true, percent: true }),
  fixture('fx', 'get_series', 'core/series-desk + sources/frankfurter: price_series with time/close rows', {
    kind: 'price_series', series_kind: 'fx', venue: 'ecb', symbol: 'EUR/USD', interval: '1d',
    rows: [{ time: at - 3 * day, close: 1.08 }, { time: at - 2 * day, close: 1.1 }, { time: at - day, close: 1.09 }, { time: at, close: 1.12 }],
    note: 'ECB reference fixing; USD per EUR, not a tradable quote.',
  }, { text: ['USD', '1.12'], chart: true, forbidden: ['1.12%'] }),
  fixture('funding', 'get_funding', 'sources/hyperliquid-perps: fractional funding history and annualized mean', {
    kind: 'perp_funding', venue: 'hyperliquid', symbol: 'ETH', current: { time: at, rate: .0000125 }, mean_annualized: .1095,
    history: [{ time: at - 7200, rate: -.00001 }, { time: at - 3600, rate: .000005 }, { time: at, rate: .0000125 }],
  }, { text: ['0.00125%', '1h'], chart: true }),
  fixture('lending', 'compare_lending', 'core/market-compare: lending_compare, APYs fractional, supplied USD separate', {
    kind: 'lending_compare', asset: 'USDC', chains: ['ethereum', 'base'],
    rows: [{ protocol: 'Aave v3', chain: 'ethereum', market: 'Core', collateral: 'any listed', supply_usd: 2000000, supply_apy: .04, borrow_apy: .06, utilization: .7, usable: true, flags: [] },
      { protocol: 'Morpho', chain: 'base', market: '0xmarket', collateral: 'WETH', supply_usd: 3000000, supply_apy: .05, borrow_apy: .065, utilization: .8, usable: true, flags: [] }],
    errors: [], note: 'Variable APYs before incentives; supplied amounts are USD.',
  }, { text: ['Aave v3', 'Morpho', 'USD'], percent: true, table: true }),
  fixture('protocol', 'protocol_state', 'sources/defillama-protocols: protocol_state with chain TVL and fee scopes', {
    kind: 'protocol_state', name: 'Aave', slug: 'aave', category: 'Lending', tvl: 9000000000, change_1d_pct: 1.5, change_7d_pct: -2,
    chains: [{ chain: 'Ethereum', tvl: 6000000000 }, { chain: 'Base', tvl: 3000000000 }],
    fees: { h24: 250000, d7: 1700000, d30: 7000000, change_1d_pct: 2 }, revenue: { h24: 50000, d7: 340000, d30: 1400000, change_1d_pct: 1 },
    fees_scope: 'the aave family', similar: [],
  }, { text: ['Ethereum', 'Base', 'USD'], table: true }),
  fixture('book', 'get_backpack_depth', 'sources/market-data: backpack_book with [price,size] tuples', {
    kind: 'backpack_book', symbol: 'BTC_USDC', best_bid: 60100, best_ask: 60200,
    bids: [[60100, 2], [60000, 3]], asks: [[60200, 1.5], [60300, 4]],
    note: 'Displayed public order-book levels, not guaranteed fills.',
  }, { text: ['60,100', '60,200'], table: true }),
  fixture('trades', 'get_trades', 'sources/hyperliquid-perps: perp_trades with newest fills first', {
    kind: 'perp_trades', venue: 'hyperliquid', symbol: 'BTC', vwap: 60160, buy_notional: 180600, sell_notional: 120200,
    trades: [{ time: at, side: 'buy', price: 60200, size: 3, notional: 180600 }, { time: at - 60, side: 'sell', price: 60100, size: 2, notional: 120200 }],
  }, { text: ['buy', 'sell'], chart: true, table: true }),
  fixture('onchain', 'onchain_metrics', 'core/source-tools: nested values and explicit metric meanings', {
    kind: 'onchain_metrics', asset: 'btc', metrics: { AdrActCnt: 'active addresses', TxCnt: 'transactions', FeeTotNtv: 'fees in the native coin', SplyCur: 'current supply' },
    rows: [{ time: '2026-11-17T00:00:00Z', values: { AdrActCnt: 700000, TxCnt: 400000, FeeTotNtv: 12.3, SplyCur: 20000000 } },
      { time: '2026-11-18T00:00:00Z', values: { AdrActCnt: 720000, TxCnt: 420000, FeeTotNtv: 13.1, SplyCur: 20000003 } },
      { time: '2026-11-19T00:00:00Z', values: { AdrActCnt: 710000, TxCnt: 410000, FeeTotNtv: 12.8, SplyCur: 20000006 } }],
  }, { text: ['active addresses', 'transactions'], table: true }),
  fixture('calendar', 'earnings_calendar', 'sources/nasdaq-calendar: dated report records, no invented price history', {
    kind: 'earnings_calendar', from: '2026-12-02', to: '2026-12-04', total: 2,
    reports: [{ date: '2026-12-02', symbol: 'ORCL', name: 'Oracle Corporation', time: 'after close', market_cap: 500000000000, fiscal_quarter: 'Nov 2026', eps_forecast: 1.54, estimates: 18, last_year_eps: 1.4 },
      { date: '2026-12-03', symbol: 'CRM', name: 'Salesforce', time: 'after close', market_cap: 280000000000, fiscal_quarter: 'Oct 2026', eps_forecast: 2.2, estimates: 22, last_year_eps: 2 }],
  }, { text: ['Oracle Corporation', 'Salesforce'], noChart: true }),
  fixture('study', 'series_score_rule', 'core/series-compute: distinct train and holdout rule scores', {
    kind: 'series_rule_score', symbol: 'ETH-USD', rule: [{ feature: 'ret_1', op: '>', value: 0 }], text: 'Previous daily return above zero',
    horizon: 5, threshold_pct: 0, direction: 'up', firing_now: true,
    train: { n: 70, hit_rate: .6, mean_pct: 1.2, median_pct: .7, base_rate: .5, base_mean_pct: .8, lift: 1.2 },
    holdout: { n: 25, hit_rate: .52, mean_pct: .3, median_pct: .1, base_rate: .48, base_mean_pct: .2, lift: 1.083 },
    note: 'Training and holdout remain separate; overlapping five-bar outcomes.',
  }, { text: ['train', 'holdout'], noChart: true }),
  fixture('backtest', 'series_backtest', 'core/series-compute: equity curve base1, percentage-point result fields', {
    kind: 'series_backtest', symbol: 'BTC-USD', side: 'long', hold: 5, fee_bps: 10, trades: 3, win_rate: 2 / 3,
    total_return_pct: 8, max_drawdown_pct: -2.94, buy_hold_return_pct: 12,
    curve: [{ time: at - 20 * day, equity: 1 }, { time: at - 15 * day, equity: 1.02 }, { time: at - 10 * day, equity: .99 }, { time: at, equity: 1.08 }],
    recent_trades: [{ signal_time: at - 6 * day, entry_time: at - 5 * day, exit_time: at, entry: 60000, exit: 66000, return_pct: 9.8 }],
    note: 'Paper backtest only; fees included, no slippage or funding costs.',
  }, { text: ['8%', '12%'], chart: true }),
  fixture('watch', 'watch_status', 'core/watch-desk: retained watch state plus samples, no watch mutation', {
    kind: 'watch_status', watch: { id: 'watch-fixture', name: 'BTC price watch', kind: 'price', spec: { asset: 'BTC', series_kind: 'crypto' },
      condition: { op: '>', value: 60000 }, every_minutes: 5, status: 'active', last_check_at: at, last_value: 60100, condition_true: true, alerts: 1 },
    samples: [{ at: at - 300, value: 59900, state: false, error: null, gap_minutes: null }, { at, value: 60100, state: true, error: null, gap_minutes: null }], gaps: [],
  }, { text: ['BTC price watch', 'active'] }),
  fixture('document', 'pdf_attachment', 'ui/chat-workspace attachment + composer-thread-resources retained document', {
    name: 'Fixture research memo.pdf', text: '[Page 1] Central bank reference rates are daily fixings.\n[Page 2] Source coverage is incomplete for corporate earnings.',
    note: 'User-supplied fixture document; not independently verified.',
  }, { text: ['Central bank reference rates are daily fixings.'], noChart: true }),
  fixture('record', 'source_health', 'new scalar/nested record: readable fallback without a domain-specific renderer', {
    kind: 'future_provider_status', status: 'operational', summary: { retained_samples: 23, window: 'last hour' },
  }, { text: ['operational', '23'], noChart: true }),
  fixture('empty', 'get_series', 'empty retained source result', { kind: 'price_series', symbol: 'EMPTY', rows: [] }, { empty: true, noChart: true }),
];

export const AFTER_SEND_FIXTURES = [
  { id: 'fx', payload: { kind: 'price_series', series_kind: 'fx', symbol: 'EUR/USD', source: 'Fixture ECB result · not live', interval: '1d',
    rows: Array.from({ length: 20 }, (_, i) => ({ time: at - (19 - i) * day, close: +(1.05 + i * .001).toFixed(3) })) }, first: ['1.05 USD'], last: ['1.069 USD'] },
  { id: 'rate', payload: { kind: 'price_series', series_kind: 'rate', symbol: 'DGS10', source: 'Fixture FRED result · not live', interval: '1d',
    rows: Array.from({ length: 20 }, (_, i) => ({ time: at - (19 - i) * day, close: +(4 + i * .01).toFixed(2) })) }, first: ['4%'], last: ['4.19%'] },
  { id: 'morpho', payload: { kind: 'morpho_history', collateral: 'WETH', loan: 'USDC', source: 'Fixture Morpho result · not live',
    rows: Array.from({ length: 20 }, (_, i) => ({ time: at - (19 - i) * day, borrow_apy: .04 + i * .001, supply_apy: .02 + i * .001 })) }, first: ['4 % APY', '2 % APY'], last: ['5.9 % APY', '3.9 % APY'] },
];
