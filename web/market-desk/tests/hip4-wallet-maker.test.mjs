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
