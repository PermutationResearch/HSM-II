import {test} from 'node:test';
import assert from 'node:assert/strict';
import {summarizePortfolioRisk} from '../research/portfolio-risk.mjs';

test('risk summary measures daily returns and recovered and open drawdowns from equity',()=>{
 const points=[100,110,88,99,110,99].map((value,i)=>({at:i*86400,rule_equity:value,benchmark_equity:100}));
 const result=summarizePortfolioRisk({schema:'free-crypto-portfolio/v1',points,note:'Modeled replay'});
 const rule=result.strategies[0];assert.ok(Math.abs(rule.max_drawdown_pct+20)<1e-10);assert.equal(rule.longest_drawdown_days,3);assert.equal(rule.current_drawdown_days,1);assert.equal(rule.drawdowns[0].recovered_at,4*86400);assert.equal(rule.drawdowns[1].recovered_at,null);assert.ok(Number.isFinite(rule.annualized_volatility_pct));assert.equal(result.strategies[1].annualized_volatility_pct,0);assert.match(result.note,/not intraday/i);
});

test('risk summary refuses gaps and nonpositive equity',()=>{
 const base={schema:'free-crypto-portfolio/v1',note:'fixture',points:[{at:0,rule_equity:100,benchmark_equity:100},{at:86400,rule_equity:100,benchmark_equity:100},{at:172800,rule_equity:100,benchmark_equity:100}]};
 assert.throws(()=>summarizePortfolioRisk({...base,points:[base.points[0],{...base.points[1],at:172800},base.points[2]]}),/daily/i);
 assert.throws(()=>summarizePortfolioRisk({...base,points:[base.points[0],{...base.points[1],rule_equity:0},base.points[2]]}),/positive/i);
});
