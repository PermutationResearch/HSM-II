import assert from 'node:assert/strict';
import {summarizeOutcomeSample} from '../research/ironflow-outcomes-sample.mjs';
const row=(dir,crossed,notional_usd)=>({row:{market_id:1,market:'Example-Yes',price:.4,size:10,dir,crossed,notional_usd}});
const result=summarizeOutcomeSample({rows:[row('Buy',true,4),row('Buy',false,4),row('Settlement',true,10),{row:{}}]});
assert.equal(result.rejected,1);assert.deepEqual(result.markets[0],{market_id:1,market:'Example-Yes',fills:3,trade_fills:2,taker_trade_fills:1,taker_notional_usd:4,other_fills:1});
assert.throws(()=>summarizeOutcomeSample({rows:[row('Buy',true,4),{row:{...row('Buy',true,4).row,market:'Other'}}]}),/conflicting/);
assert.match(result.note,/Partial/);
console.log('Ironflow HIP-4 sample: taker-only trade totals, non-trade exclusions and identity checks passed');
