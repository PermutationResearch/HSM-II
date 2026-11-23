// Strategy ideas (2026-11-20): textbook rule families written as finder rules on the traded series, so a person or the
// model can start from a named idea instead of a blank search. Each is a starting point with conventional settings,
// not a result: nothing here was tested, and no figure belongs in an entry. A backtest of one is a candidate like any
// other (series_backtest, with its guardrails); comparing several of them is that many trials.
import { checkConditions, describeConditions } from './finder.mjs';

const above200 = { transform: 'sma_diff', window: 200, fast: 1, op: '>', value: 0 };
const idea = (id, family, name, words, rule, note, side = 'long') => Object.freeze({ id, family, name, words, rule: Object.freeze(checkConditions(rule)), side, note });

export const IDEAS = Object.freeze([
  idea('ma_cross_50_200', 'trend', 'Moving-average cross, 50 over 200', 'golden cross trend following crossover', [{ transform: 'sma_diff', window: 200, fast: 50, op: '>', value: 0 }],
    'Long while the 50-bar mean is above the 200-bar mean.'),
  idea('ma_cross_10_50', 'trend', 'Moving-average cross, 10 over 50', 'fast crossover trend following', [{ transform: 'sma_diff', window: 50, fast: 10, op: '>', value: 0 }],
    'Long while the 10-bar mean is above the 50-bar mean.'),
  idea('above_200_mean', 'trend', 'Trend filter, price above its 200-bar mean', '200-day filter time-series trend regime', [above200],
    'Long while the close is above its 200-bar mean.'),
  idea('range_breakout_20', 'breakout', 'Range breakout, 20-bar high', 'donchian channel new high breakout', [{ transform: 'percentile', window: 20, op: '>', value: 95 }],
    'Long while the close is the highest of the last 20 bars. Simplified: a classic channel system exits on a lower low, this one exits when the close is no longer the high.'),
  idea('range_breakout_55', 'breakout', 'Range breakout, 55-bar high', 'donchian turtle channel new high breakout', [{ transform: 'percentile', window: 55, op: '>', value: 97 }],
    'Long while the close is among the two highest of the last 55 bars. Same simplification as the 20-bar breakout.'),
  idea('momentum_top_90', 'momentum', 'Momentum, top fifth of the 90-bar range', 'momentum relative strength time-series momentum', [{ transform: 'percentile', window: 90, op: '>', value: 80 }],
    'Long while the close ranks in the top fifth of the last 90 closes.'),
  idea('rsi_above_50', 'momentum', 'RSI momentum, RSI(14) above 50', 'rsi momentum strength', [{ transform: 'rsi', window: 14, op: '>', value: 50 }],
    'Long while the 14-bar RSI is above 50.'),
  idea('rsi2_oversold', 'mean_reversion', 'Short-term oversold, RSI(2) under 10', 'connors rsi 2 oversold dip mean reversion', [{ transform: 'rsi', window: 2, op: '<=', value: 10 }],
    'Long while the 2-bar RSI is at or under 10.'),
  idea('rsi14_oversold', 'mean_reversion', 'Oversold, RSI(14) under 30', 'rsi oversold mean reversion', [{ transform: 'rsi', window: 14, op: '<=', value: 30 }],
    'Long while the 14-bar RSI is at or under 30.'),
  idea('lower_band', 'mean_reversion', 'Band reversion, 2 deviations under the 20-bar mean', 'bollinger lower band z-score stretch mean reversion', [{ transform: 'zscore', window: 20, op: '<=', value: -2 }],
    'Long while the close is at least two standard deviations under its 20-bar mean.'),
  idea('pullback_in_uptrend', 'mean_reversion', 'Pullback in an uptrend', 'dip buying buy the dip pullback rsi 2 200-day filter mean reversion', [above200, { transform: 'rsi', window: 2, op: '<=', value: 10 }],
    'Long while the close is above its 200-bar mean and the 2-bar RSI is at or under 10.'),
  idea('upper_band_fade', 'mean_reversion', 'Band fade, short 2 deviations over the 20-bar mean', 'bollinger upper band overbought fade short', [{ transform: 'zscore', window: 20, op: '>', value: 2 }],
    'Short while the close is at least two standard deviations over its 20-bar mean.', 'short'),
  idea('ma_cross_short', 'trend', 'Downtrend, short while the 50-bar mean is under the 200', 'death cross downtrend short trend following', [{ transform: 'sma_diff', window: 200, fast: 50, op: '<=', value: 0 }],
    'Short while the 50-bar mean is at or under the 200-bar mean.', 'short'),
]);

/** Launcher entries: selecting one gives series_backtest the idea's exact rule and side; the person names the series. */
export const ideaSearch = () => IDEAS.map(i => ({ type: 'strategy_idea', id: i.id, title: i.name,
  detail: `${i.family.replace('_', ' ')} idea, untested here: ${describeConditions(i.rule, 'price')}${i.side === 'short' ? ', short' : ''}. ${i.note} Run it with series_backtest on a series; the result is a candidate, not a strategy. ${i.words}`,
  action: { tool: 'series_backtest', args: { rule: i.rule, side: i.side } } }));
