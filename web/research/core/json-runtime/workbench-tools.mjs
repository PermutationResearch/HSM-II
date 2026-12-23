// Only explicitly selected, read-only research tools may be rerun from a result card.
export const WORKBENCH_TOOLS=Object.freeze([
 'options_payoff','option_chain','volatility_explorer','vol_skew','vol_term_structure','futures_basis','thalex_funding',
 'thalex_historical_pnl','thalex_delta_hedge_replay','thalex_subjective_valuation','thalex_option_risk_grid',
 'thalex_strategy_simulation','thalex_rolling_backtest','thalex_delta_follower_replay','thalex_option_pnl_attribution',
 'thalex_combo_pnl_attribution','thalex_option_grid','thalex_stop_comparison','thalex_carry_history','thalex_volatility_history',
 'thalex_combo_greeks','thalex_option_delta_follower','thalex_auto_rolling_backtest','thalex_subjective_vrp',
 'thalex_backtest_parameter_sweep','thalex_carry_heatmap','options_historical_metrics','options_open_interest',
 'options_block_trades','dvol_history','option_chain_exposure','coinbase_realized_jump_variation','coinbase_spot_volatility',
 'kraken_spot_volatility','get_daily_crypto_forecast','metric_pools','metric_quote','get_meteora_dlmm_pool',
 'get_backpack_depth','get_trades','get_funding','get_open_interest','get_hyperliquid_candles',
 'flow_state','flow_screen','trigger_reputation','fomo_tape','trenches_market','token_trail','top_traders',
 'trader_record','closed_trades','large_trades','verify_tokens','token_candles','pumpfun_token','pumpfun_board',
 'toraniko_snapshot','toraniko_factor_history','toraniko_replay','get_series','factor_breakdown','get_fundamentals','get_volatility','series_label_stats','series_score_rule',
 'series_rule_search','series_backtest','series_regimes','correlation_study','search_polymarket','get_polymarket_book',
 'get_polymarket_price_history','top_prediction_markets','search_kalshi','get_kalshi_book','get_kalshi_history',
 'study_polymarket_threshold','sweep_polymarket_thresholds','get_free_crypto_metrics','get_free_chain_tvl',
 'bitcoin_chain_metric','search_bitcoin_chain_metrics','protocol_state','solana_token','greeks_live_rfq',
 'builder_perp_markets','perp_funding_board','get_macro_board','describe_free_crypto_metrics','list_free_crypto_metrics',
 'list_morpho_markets','get_morpho_market_history','earnings_calendar','get_liquidations','chain_transfers',
 'token_holders','chain_swaps','get_swap_quote','get_sextant_health','get_thelma_panel','compare_crypto_assets',
 'research_free_crypto','basis_check','true_cost','onchain_metrics'
]);
