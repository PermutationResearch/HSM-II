import {test} from 'node:test';
import assert from 'node:assert/strict';
import {hasNumericClaim,numeralsIn} from '../core/numeric-grounding.mjs';
import {createNumericReferences} from '../core/grounded-numbers.mjs';
import {checkClaims} from '../core/claim-check.mjs';

test('fractional-second clock times are not treated as financial claims',()=>{
 for(const clock of ['21:37:49.080 UTC','9:03:02.001 AM','00:00:00.5','23:59:59.999999Z']){
  assert.equal(hasNumericClaim('Fetched at '+clock+'.'),false,clock);
  assert.deepEqual(numeralsIn('Fetched at '+clock+'.'),[],clock);
 }
});

test('a volatility reference cannot replace the milliseconds in a source timestamp',async()=>{
 const refs=createNumericReferences();refs.add('get_volatility',{forecast_pct:{week:80.11}});
 const draft='The desk run was recorded at 21:37:49.080 UTC.';
 const checked=await checkClaims(draft,{refs});
 assert.equal(checked.text,draft);assert.equal(checked.stats.failing,0);
});

test('clock exclusions preserve adjacent financial claims and reject invalid clock values',()=>{
 for(const text of ['Fetched at 21:37:49.080 UTC; volatility was 80.11%.','Fetched at 21:37:49.080 UTC; the cost was $12.50.','The timestamp was 25:78:99.080.'])assert.equal(hasNumericClaim(text),true,text);
 const figures=numeralsIn('Fetched at 21:37:49.080 UTC; volatility was 80.11%.');
 assert.equal(figures.length,1);assert.equal(figures[0].value,80.11);assert.equal(figures[0].percent,true);
});
