import assert from 'node:assert/strict';
import {composeStockTape} from '../stock-tape.mjs';
import {officialEntries} from './official-fixture.mjs';
const token='0x'+'1'.repeat(40),fake='0x'+'2'.repeat(40),now=1000;
const issuers=officialEntries([{address:token,symbol:'AAPL'}],now);
const fill={id:'one',token,symbol:'FAKE LABEL',tx:'0x'+'a'.repeat(64),origin:'live-rpc',ts:990,side:'buy',price:null,usd:null,amount:2,pool_verified:true,canonicality:'safe'};
const r=composeStockTape({issuers,now,stale:false,fills:[fill,fill,{...fill,id:'fake',token:fake,is_stock:1},{...fill,id:'provider',origin:'rhtrenches-public'},{...fill,id:'future',ts:2000}]});
assert.equal(r.rows.length,1,'exclude copied tickers/flags, cross-source rows, duplicates and future timestamps');
assert.equal(r.rows[0].symbol,'AAPL','official identity supplies the label');
assert.equal(r.rows[0].price_usd,null);assert.equal(r.rows[0].usd,null,'missing trade prices stay unknown');
const external=composeStockTape({issuers,now,source:'reference',fills:[{...fill,origin:'rhtrenches-public',handle:'trader',flags:['pile-in 3']} ]});
assert.equal(external.rows[0].canonicality,'external');assert.equal(external.rows[0].pool_verified,false,'provider trades cannot acquire local confirmation');
assert.equal(external.rows[0].activity,'unknown','provider BUY alone cannot establish a purchase or receipt');
assert.equal(external.rows[0].side,null);
const received=composeStockTape({issuers,now,source:'reference',fills:[{...fill,origin:'rhtrenches-public',price:220,usd:440}],
  activityFor:()=>({activity:'received',activity_evidence:'receipt-transfer',activity_note:'Payment not established',movement_amount:2})}).rows[0];
assert.equal(received.activity,'received');assert.equal(received.side,null);assert.equal(received.reported_side,'buy');
assert.equal(received.value_basis,'source_estimate','delivery value is not a verified purchase amount');
assert.equal(received.movement_amount,2);
assert.equal(received.recipient_count,null,'no batch context without a receipt count');
const batched=composeStockTape({issuers,now,source:'reference',fills:[{...fill,origin:'rhtrenches-public',price:220,usd:440}],
  activityFor:()=>({activity:'received',activity_evidence:'receipt-transfer',activity_note:'Payment not established',movement_amount:2,recipient_count:208})}).rows[0];
assert.equal(batched.recipient_count,208,'receipt recipient count reaches the row');
assert.equal(composeStockTape({issuers,now,source:'reference',fills:[{...fill,origin:'rhtrenches-public'}],activityFor:()=>({activity:'received',activity_evidence:'receipt-transfer',activity_note:'x',movement_amount:2,recipient_count:-1})}).rows[0].recipient_count,null,'invalid counts are dropped');
const claimedRow=composeStockTape({issuers,now,source:'reference',fills:[{...fill,origin:'rhtrenches-public',price:220,usd:440}],
  activityFor:()=>({activity:'claimed',activity_evidence:'receipt-claim',activity_note:'Claim receipt',movement_amount:2,recipient_count:58})}).rows[0];
assert.equal(claimedRow.activity,'claimed');assert.equal(claimedRow.activity_label,'Claimed');assert.equal(claimedRow.side,null);assert.equal(claimedRow.activity_evidence,'receipt-claim');assert.equal(claimedRow.recipient_count,58);
const airdropRow=composeStockTape({issuers,now,source:'reference',fills:[{...fill,origin:'rhtrenches-public',price:220,usd:440}],
  activityFor:()=>({activity:'airdrop',activity_evidence:'receipt-fanout',activity_note:'Fan-out receipt',movement_amount:2,recipient_count:208})}).rows[0];
assert.equal(airdropRow.activity,'airdrop');assert.equal(airdropRow.activity_label,'Airdrop');assert.equal(airdropRow.side,null);assert.equal(airdropRow.activity_evidence,'receipt-fanout');
const distributed=composeStockTape({issuers,now,source:'reference',fills:[{...fill,origin:'rhtrenches-public',price:220,usd:440}],
  activityFor:()=>({activity:'distributed',activity_evidence:'receipt-distribution',activity_note:'PoolManager-funded fee payout',movement_amount:2})}).rows[0];
assert.equal(distributed.activity,'distributed');assert.equal(distributed.activity_label,'Distributed');assert.equal(distributed.side,null);assert.equal(distributed.activity_evidence,'receipt-distribution');
const purchased=composeStockTape({issuers,now,fills:[{...fill,wallet:'0x'+'3'.repeat(40),wallet_source:'tx-sender',wallet_settlement_verified:true}]}).rows[0];
assert.equal(purchased.activity,'buy','confirmed pool swap with direct wallet settlement qualifies as buy');
assert.equal(purchased.recipient_count,null,'verified swaps carry no batch context');
for(const override of [{pool_verified:false},{wallet_settlement_verified:false},{wallet_source:'inferred'},{canonicality:'unconfirmed'}]){
  const row=composeStockTape({issuers,now,fills:[{...fill,wallet:'0x'+'3'.repeat(40),wallet_source:'tx-sender',wallet_settlement_verified:true,...override}]}).rows[0];
  assert.equal(row.activity,'unknown','incomplete purchase evidence must not become BUY');
}
assert.equal(composeStockTape({issuers,now:now+86401,fills:[fill]}).rows.length,0,'expired issuer testimony stops tape admission');
console.log('stock tape: exact issuer admission, source isolation, canonical labels, deduplication and unknown prices passed');
