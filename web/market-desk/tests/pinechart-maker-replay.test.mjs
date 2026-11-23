import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { homedir, tmpdir } from 'node:os';
import { join } from 'node:path';
import { replayPinechartRecording } from '../research/pinechart-maker-replay.mjs';

test('replay records assumptions, engine identity and source coverage using the Pinechart engine', async () => {
  const dir=await mkdtemp(join(tmpdir(),'maker-replay-'));
  try {
    const file=join(dir,'fixture.jsonl'),market={id:1,coin:'#10',target:100,title:'Fixture',expiry:1200000,quoteToken:'USDC'};
    const events=[{type:'start',time:1000,market,source:'0xArchive',archiveTradeClassification:'direction-v1'},
      {type:'book',time:10000,market,book:{bid:.4,ask:.6,timestamp:10000}},
      {type:'book',time:30000,market,book:{bid:.45,ask:.55,timestamp:30000}},
      {type:'settlement',time:1200001,market,fraction:1}];
    await writeFile(file,events.map(JSON.stringify).join('\n')+'\n');
    const options={project:process.env.PINECHART_RESEARCH_PROJECT||join(homedir(),'pinechart'),recording:file,scenarios:[{name:'base',latencyMs:100,fillFraction:.25,feeBps:10}]};
    const first=await replayPinechartRecording(options),second=await replayPinechartRecording(options);
    assert.deepEqual(first,second,'same source, engine and assumptions reproduce the result');
    assert.match(first.recording.content_sha256,/^[a-f0-9]{64}$/);
    assert.equal(first.engine.files.length,3);
    assert.equal(first.results[0].assumptions.feeBps,10);
    assert.equal(first.results[0].result.settled,true);
    assert.ok(first.results[0].result.largestBookGapMs>0,'gaps remain visible in the result');
    await writeFile(file,events.slice(0,-1).map(JSON.stringify).join('\n')+'\n');
    const unfinished=(await replayPinechartRecording(options)).results[0].result;
    assert.equal(unfinished.settled,false);
    assert.equal(unfinished.netPnl,null,'an unsettled engine mark is not a settled P&L');
    assert.equal(unfinished.grossPnl,null,'an unsettled engine mark is not a gross P&L');
    assert.equal(unfinished.holdPairs,null,'a settlement baseline is unavailable before settlement');
    await assert.rejects(()=>replayPinechartRecording({...options,scenarios:[{name:'missing fee',latencyMs:100,fillFraction:.25}]}),/explicit/);
    events[0].archiveTradeClassification=undefined;
    await writeFile(file,events.map(JSON.stringify).join('\n')+'\n');
    await assert.rejects(()=>replayPinechartRecording(options),/unclassified fills/);
  } finally {await rm(dir,{recursive:true,force:true});}
});
