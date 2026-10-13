import assert from 'node:assert/strict';
import { coverageDimensions } from '../coverage.mjs';
const input={capture:{backend:'sqlite-wal',writer:{queued:0,in_flight:0}},history:{from:100,to:101,next_missing:null},prices:[{block:100,timestamp:1000}],head:100,now:1001};
assert.equal(coverageDimensions(input).history.complete,true);
assert.equal(coverageDimensions({...input,history:{...input.history,reorg_pending:true}}).history.complete,false,'rollback in flight cannot claim complete canonical history');
assert.equal(coverageDimensions({...input,now:1200}).prices.state,'stale','prices expire even if the chain height stops advancing');
assert.equal(coverageDimensions({...input,prices:[{block:101,timestamp:1000}]}).prices.state,'stale','future-block price is not available at current head');
console.log('coverage: independent history, reorg, wall-clock staleness and future-block price checks passed');

const paused = coverageDimensions({...input,capture:{...input.capture,storage:{paused:true,reason:'low disk space'}}}).history;
assert.equal(paused.complete,false,'a storage pause cannot claim complete history');
assert.equal(paused.state,'capture-paused');
assert.equal(paused.storage.reason,'low disk space');
