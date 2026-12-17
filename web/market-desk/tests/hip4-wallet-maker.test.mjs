import test from 'node:test';
import assert from 'node:assert/strict';
import { replayWalletMaker, trainWalletSignals } from '../research/hip4-wallet-maker.mjs';

test('wallet cohort uses only outcomes completed before the split', () => {
  const events=[{type:'book',at:1000,bid:.4,ask:.6},{type:'trade',at:1100,side:'buy',wallet:'w'},{type:'book',at:2000,bid:.5,ask:.7}];
  assert.deepEqual(trainWalletSignals(events,{split:2000,horizonMs:900,minSamples:1}).wallets,[]);
  assert.deepEqual(trainWalletSignals(events,{split:2001,horizonMs:900,minSamples:1}).wallets,['w']);
  assert.deepEqual(trainWalletSignals(events,{split:2001,horizonMs:900,minSamples:1,availabilityDelayMs:1}).wallets,[]);
});

test('wallet training cannot use a book at the same timestamp as the trade', () => {
  const events=[{type:'book',at:1000,bid:.4,ask:.6},{type:'trade',at:1000,side:'buy',wallet:'w'},{type:'book',at:2000,bid:.5,ask:.7}];
  assert.equal(trainWalletSignals(events,{split:2001,horizonMs:1000,minSamples:1}).samples,0);
});

test('wallet observation can affect only later quote updates', () => {
  const events=[{type:'book',at:1000,bid:.4,ask:.6},{type:'book',at:1150,bid:.4,ask:.6},{type:'trade',at:1200,side:'buy',price:.7,size:2,wallet:'w'},{type:'trade',at:1275,side:'buy',price:.7,size:2,wallet:'x'},{type:'book',at:1400,bid:.4,ask:.6},{type:'trade',at:1600,side:'buy',price:.7,size:2,wallet:'x'}];
  const r=replayWalletMaker(events,{start:1000,end:2000,settlement:1,signalWallets:['w'],dataLatencyMs:100,orderLatencyMs:0,signalTtlMs:500,feeBps:0});
  assert.equal(r.baseline.fills,3);
  assert.equal(r.wallet_aware.fills,2);
});

test('stale books cannot generate simulated fills', () => {
  const events=[{type:'book',at:1000,bid:.4,ask:.6},{type:'trade',at:17001,side:'buy',price:.7,size:2,wallet:'w'}];
  const r=replayWalletMaker(events,{start:1000,end:20000,settlement:1,signalWallets:['w'],dataLatencyMs:0,orderLatencyMs:0,signalTtlMs:1000,feeBps:0});
  assert.equal(r.baseline.fills,0);
});

test('queue scenarios consume displayed depth before a modeled fill', () => {
  const events=[{type:'book',at:1000,bid:.4,ask:.6,bidSize:5,askSize:5},{type:'trade',at:1100,side:'buy',price:.7,size:7,wallet:'x'}];
  const args={start:1000,end:2000,settlement:1,signalWallets:[],dataLatencyMs:0,orderLatencyMs:0,signalTtlMs:1000,feeBps:0};
  const optimistic=replayWalletMaker(events,args),queued=replayWalletMaker(events,{...args,queueAheadFraction:1});
  assert.ok(Math.abs(optimistic.baseline.settled_pnl+2.8)<1e-9);
  assert.ok(Math.abs(queued.baseline.settled_pnl+0.8)<1e-9);
});

test('two same-side wallet signals cancel a quote after order latency', () => {
  const events=[{type:'book',at:1000,bid:.4,ask:.6,bidSize:0,askSize:0},{type:'trade',at:1100,side:'buy',price:.5,size:1,wallet:'w'},{type:'trade',at:1200,side:'buy',price:.5,size:1,wallet:'w'},{type:'trade',at:1250,side:'buy',price:.7,size:1,wallet:'x'},{type:'trade',at:1350,side:'buy',price:.7,size:1,wallet:'x'}];
  const r=replayWalletMaker(events,{start:1000,end:2000,settlement:1,signalWallets:['w'],dataLatencyMs:0,orderLatencyMs:100,signalTtlMs:500,feeBps:0,confirmations:2,cancelOnSignal:true});
  assert.equal(r.baseline.fills,1);
  assert.equal(r.wallet_aware.fills,1); // the first crossing trade arrives before the cancellation
  const later=events.filter(e=>e.at!==1250);
  const r2=replayWalletMaker(later,{start:1000,end:2000,settlement:1,signalWallets:['w'],dataLatencyMs:0,orderLatencyMs:100,signalTtlMs:500,feeBps:0,confirmations:2,cancelOnSignal:true});
  assert.equal(r2.baseline.fills,1);assert.equal(r2.wallet_aware.fills,0);
});

test('persistent queues preserve priority at an unchanged price across book updates', () => {
  const events=[{type:'book',at:1000,bid:.4,ask:.6,bidSize:10,askSize:10},{type:'trade',at:1100,side:'buy',price:.6,size:7,wallet:'x'},{type:'book',at:1200,bid:.4,ask:.6,bidSize:3,askSize:3},{type:'trade',at:1300,side:'buy',price:.6,size:5,wallet:'x'}];
  const r=replayWalletMaker(events,{start:1000,end:2000,settlement:1,signalWallets:[],dataLatencyMs:0,orderLatencyMs:0,signalTtlMs:1000,feeBps:0,queueAheadFraction:1,queueMode:'persistent'});
  assert.equal(r.baseline.fills,1);assert.ok(Math.abs(r.baseline.settled_pnl+.8)<1e-9);
});

test('L4 queues follow orders already ahead and do not count later same-price orders ahead', () => {
  const events=[{type:'book',at:1000,bid:.4,ask:.6,bidSize:10,askSize:10},{type:'trade',at:1200,side:'buy',price:.6,size:5,wallet:'x'},{type:'trade',at:1400,side:'buy',price:.6,size:4,wallet:'x'},{type:'trade',at:2100,side:'buy',price:.7,size:20,wallet:'x'}];
  const l4Intervals=[{start:1000,end:2000,orders:[{oid:1,side:'B',price:.4,size:10},{oid:2,side:'A',price:.6,size:10}],diffs:[{at:1250,oid:2,diff_type:'update',side:'A',price:.6,new_size:3},{at:1300,oid:3,diff_type:'new',side:'A',price:.6,new_size:100}]}];
  const args={start:1000,end:3000,settlement:1,signalWallets:[],dataLatencyMs:0,orderLatencyMs:0,signalTtlMs:1000,feeBps:0,queueMode:'l4',l4Intervals};
  const r=replayWalletMaker(events,args);assert.equal(r.baseline.fills,1);assert.ok(Math.abs(r.baseline.settled_pnl+.4)<1e-9);
});

test('same-timestamp L4 removals cannot anticipate a trade', () => {
  const events=[{type:'book',at:1000,bid:.4,ask:.6,bidSize:10,askSize:10},{type:'trade',at:1200,side:'buy',price:.6,size:10,wallet:'x'},{type:'trade',at:1300,side:'buy',price:.6,size:1,wallet:'x'}];
  const l4Intervals=[{start:1000,end:2000,orders:[{oid:1,side:'B',price:.4,size:10},{oid:2,side:'A',price:.6,size:10}],diffs:[{at:1200,oid:2,diff_type:'remove'}]}];
  const r=replayWalletMaker(events,{start:1000,end:2000,settlement:1,signalWallets:[],dataLatencyMs:0,orderLatencyMs:0,signalTtlMs:1000,feeBps:0,queueMode:'l4',l4Intervals});
  assert.equal(r.baseline.fills,1);assert.ok(Math.abs(r.baseline.settled_pnl+.4)<1e-9);
});

test('L4 maker orders cannot rest through the actual opposite book at arrival', () => {
  const events=[{type:'book',at:1000,bid:.4,ask:.6,bidSize:10,askSize:10},{type:'trade',at:1200,side:'sell',price:.35,size:1,wallet:'x'}];
  const l4Intervals=[{start:1000,end:2000,orders:[{oid:1,side:'B',price:.4,size:10},{oid:2,side:'A',price:.6,size:10}],diffs:[{at:1010,oid:1,diff_type:'remove'},{at:1011,oid:3,diff_type:'new',side:'B',price:.3,new_size:10},{at:1012,oid:4,diff_type:'new',side:'A',price:.39,new_size:10}]}];
  const r=replayWalletMaker(events,{start:1000,end:2000,settlement:1,signalWallets:[],dataLatencyMs:0,orderLatencyMs:100,signalTtlMs:1000,feeBps:0,queueMode:'l4',l4Intervals});
  assert.equal(r.baseline.fills,0);
});
