// Paper-trading harness defaults. Evidence for each rule: claudedocs/AGENT_STRATEGY_RESEARCH_2026-09-23.md.
// Pools are the dominant USDG pools observed on 2026-09-23 (local indexer /api/verify pools + GeckoTerminal).
export const DEFAULT_HARNESS_CONFIG = Object.freeze({
  starting_cash_usd: 100_000,
  cycle_seconds: 60,
  rpc_url: 'https://robinhood-rpc.publicnode.com',
  retention_days: 60,
  pools: [
    { symbol: 'NVDA', token: '0xd0601ce157db5bdc3162bbac2a2c8af5320d9eec', venue: 'v3', pool: '0xd4eb21209c4d6093f80b5b84f5c45cc093ea14a3', fee_bps: 5 },
    { symbol: 'PLTR', token: '0x894e1ec2d74ffe5aef8dc8a9e84686accb964f2a', venue: 'v3', pool: '0x851680416a4f4e1c463d45171d61acddbc8554c0', fee_bps: 30 },
    { symbol: 'QQQ', token: '0xd5f3879160bc7c32ebb4dc785f8a4f505888de68', venue: 'v3', pool: '0xd60a5d14db690b7afad71f76b108071d7175597d', fee_bps: 5 },
    { symbol: 'META', token: '0xc0d6457c16cc70d6790dd43521c899c87ce02f35', venue: 'v4', pool: '0x5875d407a42965b0e768c8925cea290e06fa50603ef34fc99eb92a1050e6ae36' },
    { symbol: 'SPY', token: '0x117cc2133c37b721f49de2a7a74833232b3b4c0c', venue: 'v4', pool: '0xe5923c8a8be481ec89a2ca784a2bbfa4235de6d88f92260fd66b660c4babf907' },
    { symbol: 'USO', token: '0xa30fa36db767ad9ed3f7a60fc79526fb4d56d344', venue: 'v4', pool: '0x1f2ad5a274a776d8e1408292bde1d92d8fa7b6444acf14ad60b9c3e4e5b66420' },
    { symbol: 'AMZN', token: '0x12f190a9f9d7d37a250758b26824b97ce941bf54', venue: 'v4', pool: '0x5619cb8420678b47997f20925eb01be8750c907d6226a0df5d7eafeff966346f' },
  ],
  // Sunday reopen: futures that lead each token (Test 3 mapping). Tokens without a mapping never get this signal.
  futures_map: { NVDA: 'NQ=F', META: 'NQ=F', AMZN: 'NQ=F', PLTR: 'NQ=F', QQQ: 'NQ=F', SPY: 'ES=F', USO: 'CL=F' },
  signals: {
    sunday_reopen_futures: { enabled: true, min_expected_pct: 0.30, fee_multiple: 2, beta: 1,
      window_start_min: 18 * 60 + 5, window_end_min: 19 * 60 + 58, exit_after_min: 20 * 60 + 45, position_pct: 5 },
    after_hours_drop_exit: { enabled: true, drop_pct: 3, confirm_minutes: 30, window_start_min: 16 * 60 + 30, window_end_min: 20 * 60 },
    momentum_6_1: { enabled: true, top_n: 3, universe_quantile: 0.2, exit_quantile: 0.4, require_above_ma200: true,
      // Discovery registers a pool only with >= min_pool_reserve_usd (GeckoTerminal reserve): on 2026-09-23 the pools
      // found for the top momentum names held $1k-$68k with 1-5% fees and could never pass the impact cap.
      rebalance_after_min: 16 * 60 + 10, target_vol_pct: 25, discover_pools_max: 40, min_pool_reserve_usd: 250_000,
      // Test 5 ranked single stocks only; ETFs and bond/commodity funds stay out of the ranking.
      exclude_symbols: ['BND', 'EWT', 'EWY', 'GLD', 'INDA', 'QQQ', 'SCHD', 'SGOV', 'SHY', 'SLV', 'SMH', 'SOXX', 'SPMO', 'SPY', 'USO', 'VTI', 'XLK'] },
    thelma_veto: { enabled: true, veto_verdicts: ['avoid'], veto_constraints: ['company_deterioration'] },
  },
  limits: {
    // max_order_usd bounds every fill: pool reserves are virtual (in-range liquidity), so large simulated
    // orders would look cheaper than a real swap that crosses ticks.
    // max_quote_spread_bps: a wider Robinhood quote is not a reference for the pool gap. The widest
    // regular-session quote recorded 2026-09-23..11-07 was 65.6 bps (6,155 quotes); weekend quotes
    // ran at a median of 318 bps, and NVDA's froze at 237 bps from Friday 20:00 on 2026-11-06.
    max_position_pct: 20, max_gross_pct: 80, max_impact_bps: 60, max_pool_quote_gap_bps: 150, max_quote_spread_bps: 100, max_order_usd: 10_000,
    min_order_usd: 250, max_drawdown_pct: 15, max_daily_loss_pct: 4, quote_max_age_s: 120, pool_max_age_s: 120,
    blocked_entry_windows_min: [[15 * 60 + 58, 16 * 60 + 2], [19 * 60 + 58, 20 * 60 + 2]],
  },
  sources: {
    assets: 'https://api.robinhood.com/rhj/assets',
    quotes: 'https://api.robinhood.com/rhj/prices',
    thelma_targets: 'https://www.thelmafinance.com/data/model-targets.json',
    yahoo_chart: 'https://query1.finance.yahoo.com/v8/finance/chart/',
  },
});
