import assert from 'node:assert/strict';
import {matchedPriceRisk} from '../research/asset-risk.mjs';
const p=(day,a,b)=>({time:`2026-01-${String(day).padStart(2,'0')}T00:00:00Z`,asset_index:a,benchmark_index:b});
const r=matchedPriceRisk([p(1,100,100),p(2,120,110),p(3,90,99),p(5,108,108.9)]);
assert.ok(Math.abs(r.asset.max_drawdown_pct+25)<1e-9,'drawdown uses the preceding peak');
assert.ok(Math.abs(r.asset.cumulative_return_pct-8)<1e-9);assert.equal(r.daily_return_pairs,2);assert.equal(r.excluded_nonconsecutive_pairs,1);assert.ok(Number.isFinite(r.asset.daily_volatility_pct));assert.ok(Number.isFinite(r.daily_return_correlation));
const short=matchedPriceRisk([p(1,100,100),p(3,110,105)]);assert.equal(short.daily_volatility_pct,undefined);assert.equal(short.asset.daily_volatility_pct,null);assert.equal(short.daily_return_correlation,null);assert.equal(short.excluded_nonconsecutive_pairs,1);
const empty=matchedPriceRisk([]);assert.equal(empty.asset.max_drawdown_pct,null);assert.equal(empty.asset.cumulative_return_pct,null);console.log('Matched prices: drawdown, consecutive-day volatility, correlation, gaps and unavailable values passed');
