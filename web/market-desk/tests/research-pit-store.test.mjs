import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { spawnSync } from 'node:child_process';
import { openResearchPitStore } from '../research-pit-store.mjs';
import { poolObs, quoteObs } from './harness-fixtures.mjs';
import { loadDataset } from '../research/common-data.mjs';
import { checkData, reviewForward } from '../research/common-engine.mjs';
const dir = mkdtempSync(join(tmpdir(), 'research-pit-')), path = join(dir, 'archive.sqlite');
const store = openResearchPitStore(path);
try {
  const first = { ...quoteObs({ at: 100, mid: 100 }), source: 'robinhood/rhj/prices' };
  const changed = { ...quoteObs({ at: 100, fetchedAt: 110, mid: 105 }), source: 'robinhood/rhj/prices' };
  assert.equal(store.record([first, first]).added, 1, 'unchanged observations are not repeated');
  assert.equal(store.record([changed]).added, 1, 'later revisions are retained');
  assert.equal(store.asOf('quote', 'NVDA', 105).value.mid, 100, 'later correction is unavailable earlier');
  assert.equal(store.asOf('quote', 'NVDA', 110).value.mid, 105);
  assert.equal(store.record([{ ...first, source: 'private/session', key: 'PRIVATE' }]).unsupported, 1, 'only the public source allowlist is accepted');
  const start = 1000, rows = [];
  for (let i=0; i<70; i++) {
    const at=start+i*7200, mid=100+i*.1;
    rows.push({ ...poolObs({at,mid}), source:'robinhood-chain/eth_call' }, { ...poolObs({at:at+3600,mid:mid*1.01}), source:'robinhood-chain/eth_call' }, { ...quoteObs({at,mid:mid*1.001}), source:'robinhood/rhj/prices' });
  }
  store.record(rows);
  const cli=spawnSync(process.execPath,['research-cli.mjs',path,'NVDA',String(start),String(start+70*7200)],{cwd:new URL('..',import.meta.url),encoding:'utf8'});
  assert.equal(cli.status,0,cli.stderr);
  assert.ok(JSON.parse(cli.stdout).coverage.training_samples >= 10, 'research worker can read the durable archive');
  const dataset=loadDataset('trenches',{symbol:'NVDA',from:start,to:start+70*7200},{trenches:path});
  assert.ok(checkData(dataset,[{id:'pool_quote_gap_bps'}],start+70*7200).coverage.outcome_eligible>=60, 'common research adapter replays the point-in-time archive');
  const liveAt=start+70*7200+100;
  store.record([{...poolObs({at:liveAt-100,mid:100}),source:'robinhood-chain/eth_call'},{...quoteObs({at:liveAt-100,mid:100.1}),source:'robinhood/rhj/prices'}]);
  store.record([{...poolObs({at:liveAt,mid:100}),source:'robinhood-chain/eth_call'},{...quoteObs({at:liveAt,mid:100.1}),source:'robinhood/rhj/prices'}]);
  const live=loadDataset('trenches',{symbol:'NVDA',from:start,to:liveAt+60,observe_after:liveAt-1},{trenches:path});
  const forward=reviewForward(live,{features:[{id:'pool_quote_gap_bps'}],rule:[{id:'pool_quote_gap_bps',op:'<=',value:0}],frozen_at:liveAt-1,evaluated_at:liveAt+60});
  assert.equal(forward.latest?.at,liveAt,'a fresh firing observation is available before its paper exit matures');
  store.record([{...poolObs({at:liveAt+3600,mid:101}),source:'robinhood-chain/eth_call'}]);
  const matured=loadDataset('trenches',{symbol:'NVDA',from:start,to:liveAt+3610,observe_after:liveAt-1},{trenches:path});
  const outcome=reviewForward(matured,{features:[{id:'pool_quote_gap_bps'}],rule:[{id:'pool_quote_gap_bps',op:'<=',value:0}],frozen_at:liveAt-1,evaluated_at:liveAt+3610});
  assert.equal(outcome.forward.samples,1,'a pre-freeze sample must not delay the first eligible forward outcome');
  console.log('research PIT archive: revision boundaries, source isolation and replay passed');
} finally { store.close(); rmSync(dir,{recursive:true,force:true}); }
