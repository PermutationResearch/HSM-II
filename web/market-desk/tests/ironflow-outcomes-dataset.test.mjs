import assert from 'node:assert/strict';
import {outcomeMinuteDataset,combineOutcomeDatasets} from '../research/ironflow-outcomes-dataset.mjs';
const revision='a'.repeat(40),shardSha256='b'.repeat(64), t=Date.UTC(2026,7,1);
const fill=(minute,price,extra={})=>({market_id:1,coin:'#10',crossed:true,dir:'Buy',timestamp:new Date(t+minute*60000+1000),price,notional_usd:10,...extra});
const rows=[fill(0,.4),fill(0,.2,{dir:'Sell',timestamp:new Date(t+500),notional_usd:5}),fill(0,.5,{crossed:false}),fill(0,.9,{dir:'Settlement'}),fill(1,.6),fill(3,.3),fill(4,.2),fill(4,.3),fill(5,.4),fill(0,.7,{market_id:2}),fill(0,.9,{coin:'#11'})];
const data=outcomeMinuteDataset(rows,{marketId:1,coin:'#10',revision,shardSha256});
assert.equal(data.source_coverage.coin,'#10');assert.equal(data.rows[0].entity,'#10');assert.equal(data.rows[0].facts.last_trade_price.value,.4);assert.equal(data.rows[0].facts.taker_trade_count.value,2);assert.equal(data.rows[0].facts.taker_buy_notional_usd.value,10);assert.equal(data.rows[0].facts.taker_sell_notional_usd.value,5);assert.equal(data.rows[0].facts.taker_flow_imbalance.value,1/3);assert.equal(data.rows[0].facts.taker_flow_imbalance.available_at,t/1000+60);
assert.ok(Math.abs(data.rows[0].outcome.value-50)<1e-9);assert.equal(data.rows[0].facts.last_trade_price.available_at,t/1000+60);
assert.equal(data.rows[1].outcome.value,null,'gaps do not produce a one-minute outcome');
assert.equal(data.rows[2].outcome.value,null,'ambiguous last trade is not used as an exit');
assert.equal(data.rows[3].facts.last_trade_price.value,null,'same-time differing prices are ambiguous');
assert.equal(data.source_coverage.ambiguous_closes,1);
assert.throws(()=>outcomeMinuteDataset(rows,{marketId:1,revision,shardSha256:'bad'}));
console.log('Ironflow outcome minute dataset: timestamps, taker selection, gaps and ambiguous fills passed');

assert.throws(()=>outcomeMinuteDataset(rows,{marketId:1,revision,shardSha256}),/contract/i,'an exact contract is required');
const zero=outcomeMinuteDataset([fill(0,.4,{notional_usd:0})],{marketId:1,coin:'#10',revision,shardSha256});assert.equal(zero.rows[0].facts.taker_flow_imbalance.value,null,'zero notional does not imply balanced flow');
const later=outcomeMinuteDataset([fill(1,.6),fill(3,.3)],{marketId:1,coin:'#10',revision,shardSha256:'c'.repeat(64)});
const first=outcomeMinuteDataset([fill(0,.4)],{marketId:1,coin:'#10',revision,shardSha256});
const combined=combineOutcomeDatasets([later,first]);assert.equal(combined.rows.length,3);assert.ok(Math.abs(combined.rows[0].outcome.value-50)<1e-9);assert.equal(combined.rows[1].outcome.value,null);assert.equal(combined.provenance.sha256_scope,'ordered-shard-manifest/v1');assert.equal(combined.provenance.shards.length,2);
assert.throws(()=>combineOutcomeDatasets([first,first]),/duplicate|overlap/i);
assert.throws(()=>combineOutcomeDatasets([first,{...later,provenance:{...later.provenance,coin:'#11'}}]),/contract/i);
assert.throws(()=>combineOutcomeDatasets([data,later]),/overlap/i);
const ambiguous=outcomeMinuteDataset([fill(1,.6),fill(1,.7)],{marketId:1,coin:'#10',revision,shardSha256:'d'.repeat(64)});assert.equal(combineOutcomeDatasets([first,ambiguous]).rows[0].outcome.value,null,'ambiguous boundary closes are never used as exits');
assert.equal(first.rows[0].outcome.value,null,'combining does not mutate its inputs');assert.equal(combineOutcomeDatasets([first,later]).provenance.sha256,combined.provenance.sha256,'manifest order follows observed time, not argument order');

assert.equal(data.rows[0].facts.open_trade_price.value,.2,'earliest trade is the minute open');
assert.equal(data.rows[0].facts.high_trade_price.value,.4);assert.equal(data.rows[0].facts.low_trade_price.value,.2);assert.equal(data.rows[0].facts.open_trade_price.available_at,t/1000+60);
const openingTie=outcomeMinuteDataset([fill(0,.2),fill(0,.3),fill(0,.4,{timestamp:new Date(t+2000)})],{marketId:1,coin:'#10',revision,shardSha256});assert.equal(openingTie.rows[0].facts.open_trade_price.value,null,'different prices at the first timestamp are ambiguous');assert.equal(openingTie.rows[0].facts.last_trade_price.value,.4);assert.equal(openingTie.rows[0].facts.low_trade_price.value,.2);assert.equal(openingTie.source_coverage.ambiguous_opens,1);

assert.equal(combineOutcomeDatasets([openingTie,later]).source_coverage.ambiguous_opens,1,'combined source reports ambiguous opens');

const legacy=structuredClone(first);delete legacy.source_coverage.ambiguous_opens;assert.equal(combineOutcomeDatasets([legacy,later]).source_coverage.ambiguous_opens,null,'legacy unknown open ambiguity is not reported as zero');
