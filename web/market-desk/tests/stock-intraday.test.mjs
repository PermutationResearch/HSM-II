import assert from 'node:assert/strict';
import { createLiveAnalytics } from '../live-analytics.mjs';
import { createIntradaySeries, recordIntraday, intradayView } from '../stock-intraday.mjs';

const base = 1_779_999_960; // aligned minute, in the past: fills dated beyond now + 60 s are rejected
const fill = (minute, overrides = {}) => ({ token: 'stock', wallet: 'alice', side: 'buy', ts: base + minute * 60 + 30, price: 100 * 1.01 ** minute, usd: minute < 56 ? 100 : 200, ...overrides });
const near = (actual, expected) => assert.ok(Math.abs(actual - expected) < 1e-9, `${actual} should equal ${expected}`);
{
  const analytics = createLiveAnalytics();
  // Out-of-order arrival cannot change the event-time windows.
  for (let minute = 60; minute >= 0; minute--) analytics.record(fill(minute));
  const view = analytics.intradayView('stock', base + 61 * 60 + 10);
  near(view.momentum_5m_pct, (1.01 ** 5 - 1) * 100);
  near(view.momentum_15m_pct, (1.01 ** 15 - 1) * 100);
  near(view.momentum_60m_pct, (1.01 ** 60 - 1) * 100);
  near(view.volatility_1m_pct, 0);
  assert.equal(view.volume_ratio_5m, 2);
  assert.equal(view.intraday_asof, base + 61 * 60);
  assert.equal(view.intraday_coverage_minutes, 61);
  analytics.record(fill(61, { price: 9999 }));
  assert.equal(analytics.intradayView('stock', base + 61 * 60 + 40).intraday_price_usd, view.intraday_price_usd, 'unfinished minute cannot move the signal');
}
{
  const analytics = createLiveAnalytics();
  for (let minute = 0; minute <= 20; minute++) if (minute !== 17) analytics.record(fill(minute));
  const view = analytics.intradayView('stock', base + 21 * 60);
  assert.equal(view.momentum_5m_pct, null, 'missing minute cannot be interpolated');
  assert.equal(view.volume_ratio_5m, null, 'missing minute is not zero volume');
  assert.equal(view.volatility_1m_pct, null, 'short segments cannot imply measured volatility');
  assert.equal(view.intraday_coverage_minutes, 3);
}
{
  const analytics = createLiveAnalytics();
  for (let minute = 0; minute <= 20; minute++) analytics.record(fill(minute, { ts_estimated: true }));
  analytics.record(fill(18, { price: null, usd: null }));
  const view = analytics.intradayView('stock', base + 21 * 60);
  assert.equal(view.volume_ratio_5m, null, 'any unpriced fill invalidates affected volume');
  assert.equal(view.intraday_status, "ready");
  assert.match(view.intraday_note, /estimated/i);
  const stale = analytics.intradayView('stock', base + 25 * 60);
  assert.equal(stale.momentum_5m_pct, null);
  assert.equal(stale.volatility_1m_pct, null);
  assert.equal(stale.intraday_price_usd, null);
  assert.match(stale.intraday_status, /stale/i);
}
{
  const analytics = createLiveAnalytics({ maxTrackedTokens: 1 });
  for (let minute = 0; minute <= 240; minute++) analytics.record(fill(minute));
  analytics.record(fill(0, { price: 999 }));
  assert.equal(analytics.intradayView('stock', base + 241 * 60).intraday_coverage_minutes, 120, 'retained window is bounded by event time');
  analytics.record(fill(240, { token: 'other' }));
  assert.equal(analytics.intradayView('stock', base + 241 * 60).intraday_asof, null, 'token eviction also evicts intraday data');
  analytics.clear();
  assert.equal(analytics.intradayView('other', base + 241 * 60).intraday_asof, null);
}
{
  const analytics = createLiveAnalytics();
  const returns = Array.from({ length: 20 }, (_, index) => index % 2 ? 0.5 : -0.5);
  let price = 100;
  analytics.record(fill(0, { price }));
  for (let minute = 1; minute <= 20; minute++) {
    price *= Math.exp(returns[minute - 1] / 100);
    // Median suppresses an isolated extreme print; arrival order differs from time order.
    analytics.record(fill(minute, { price, ts: base + minute * 60 + 50 }));
    analytics.record(fill(minute, { price: price * 100, ts: base + minute * 60 + 20 }));
    analytics.record(fill(minute, { price, ts: base + minute * 60 + 10 }));
  }
  const view = analytics.intradayView('stock', base + 21 * 60);
  near(view.volatility_1m_pct, Math.sqrt(20 * 0.25 / 19));
  near(view.intraday_price_usd, price);
  assert.equal(analytics.intradayView('stock', base + 20 * 60 + 50 + 180).intraday_status, 'ready', '180 seconds since actual last price is still usable');
  assert.equal(analytics.intradayView('stock', base + 20 * 60 + 50 + 181).intraday_status, 'stale');
}
{
  const analytics = createLiveAnalytics();
  for (let minute = 0; minute < 10; minute++) analytics.record(fill(minute, { usd: 0, price: null }));
  assert.equal(analytics.intradayView('stock', base + 10 * 60).intraday_asof, null, 'unpriced minutes cannot create a signal anchor');
  analytics.record(fill(9));
  assert.equal(analytics.intradayView('stock', base + 10 * 60).volume_ratio_5m, null, 'zero denominator remains unknown');
}
{
  const analytics = createLiveAnalytics();
  for (let index = 0; index < 100; index++) analytics.record(fill(0, { ts: base + index / 2, price: index < 59 ? 1 : 200 }));
  analytics.record(fill(0, { ts: base + 1, price: 9999 }));
  assert.equal(analytics.intradayView('stock', base + 60).intraday_price_usd, 200, 'median uses the latest bounded event-time sample and discards late old prices');
}
{
  const analytics = createLiveAnalytics({ intradayEligible: (token) => token === 'verified' });
  analytics.record(fill(0));
  assert.equal(analytics.intradayView('stock', base + 60).intraday_asof, null, 'unverified assets cannot allocate an intraday series');
  analytics.record(fill(0, { token: 'verified' }));
  assert.equal(analytics.intradayView('verified', base + 60).intraday_asof, base + 60);
  assert.match(analytics.intradayView('verified', base + 60).intraday_note, /unknown/i, 'absent timestamp provenance cannot claim exact observation');
}
{
  const analytics = createLiveAnalytics();
  for (let index = 0; index < 11; index++) analytics.record(fill(0, { price: 1000 }));
  for (let index = 0; index < 11; index++) analytics.record(fill(0, { price: 100 }));
  assert.equal(analytics.intradayView('stock', base + 60).intraday_price_usd, 100, 'equal timestamps retain recent arrivals without selecting the highest prices');
}
{
  // One future-dated fill must not advance latestMinute and evict the retained window.
  const real = Math.floor(Date.now() / 1000), minute = Math.floor(real / 60);
  const series = createIntradaySeries();
  for (let m = 30; m >= 1; m--) recordIntraday(series, { ts: (minute - m) * 60 + 30, price: 100 + m, usd: 10, ts_estimated: false }, real);
  const before = intradayView(series, real);
  assert.equal(before.intraday_status, 'ready'); assert.equal(before.intraday_coverage_minutes, 30);
  recordIntraday(series, { ts: real + 86_400, price: 1, usd: 1, ts_estimated: false }, real);
  recordIntraday(series, { ts: real + 61, price: 1, usd: 1, ts_estimated: false }, real);
  assert.equal(series.minutes.size, 30, 'future-dated fills are not retained');
  assert.equal(series.latestMinute, minute - 1, 'and do not move the window');
  assert.deepEqual(intradayView(series, real), before, 'the measured view is unchanged');
  recordIntraday(series, { ts: real + 30, price: 105, usd: 1, ts_estimated: false }, real);
  assert.equal(series.minutes.size, 31, 'clock skew inside 60 s is accepted');
}
console.log('stock intraday: event-time windows, gaps, unknown economics, stale data and bounded lifecycle passed');
