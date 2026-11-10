import assert from 'node:assert/strict';
import {mkdtempSync,rmSync,existsSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {openHarnessStore} from '../harness-store.mjs';
import {openResearchPitStore} from '../research-pit-store.mjs';
import {archiveJournalBatch,archiveJournalCatchUp} from '../research/archive-journal.mjs';
import {quoteObs,poolObs} from './harness-fixtures.mjs';
const dir=mkdtempSync(join(tmpdir(),'archive-journal-')),source=join(dir,'harness.sqlite'),archive=join(dir,'research.sqlite');let journal;
try {
 journal=openHarnessStore(source);journal.record([{...quoteObs({at:100,mid:100}),source:'robinhood/rhj/prices'},{...poolObs({at:100,mid:100}),source:'robinhood-chain/eth_call'},{...quoteObs({at:101,mid:100}),source:'private/session'}]);
 assert.equal(archiveJournalBatch({source,archive,freeBytes:()=>1,minFree:100}).status,'paused_low_disk');assert.equal(existsSync(archive),false,'no archive is created when space is low');
 const options={source,archive,freeBytes:()=>1e10,minFree:100,maxBytes:10*1024**2};const copied=archiveJournalBatch(options);assert.equal(copied.added,2);assert.equal(copied.scanned,2);
 const store=openResearchPitStore(archive);assert.equal(store.asOf('quote','NVDA',99),null);assert.ok(store.asOf('quote','NVDA',100));assert.equal(store.asOf('quote','PRIVATE',100),null);store.close();
 assert.equal(archiveJournalBatch(options).added,0,'checkpoint prevents repeated copies');
 journal.record([{...quoteObs({at:200,mid:100}),source:'robinhood/rhj/prices'}]);assert.equal(archiveJournalBatch(options).added,1,'new journal rows are archived');
 journal.record(Array.from({length:251},(_,i)=>({...quoteObs({at:300+i,mid:100}),source:'robinhood/rhj/prices'})));
 const catching=archiveJournalBatch(options);assert.equal(catching.status,'catching_up');assert.ok(catching.pending_records>0,'backlog is exposed after a successful batch');
 journal.record(Array.from({length:520},(_,i)=>({...quoteObs({at:1000+i,mid:100}),source:'robinhood/rhj/prices'})));const recovered=archiveJournalCatchUp(options);assert.ok(recovered.batches>1,'catch-up processes multiple bounded batches');assert.equal(recovered.pending_records,0,'bounded catch-up closes this backlog');assert.equal(recovered.status,'ok');
 journal.record(Array.from({length:1300},(_,i)=>({...quoteObs({at:5000+i,mid:100}),source:'robinhood/rhj/prices'})));const deepCatchup=archiveJournalCatchUp(options);assert.ok(deepCatchup.batches>4,'default catch-up uses the remaining time budget for deeper backlog');assert.equal(deepCatchup.pending_records,0,'larger backlog completes while space and time permit');
 journal.record(Array.from({length:300},(_,i)=>({...quoteObs({at:3000+i,mid:100}),source:'robinhood/rhj/prices'})));let checks=0;const paused=archiveJournalCatchUp({...options,freeBytes:()=>++checks===1?1e10:0});assert.equal(paused.status,'paused_low_disk','free space is rechecked between batches');assert.equal(paused.batches,2);assert.ok(paused.added>0,'completed batch remains recorded');assert.ok(archiveJournalCatchUp(options).added>0,'the checkpoint resumes after disk recovers');
 assert.equal(archiveJournalBatch({...options,maxBytes:1024**2}).status,'paused_size_limit','archive size guard stops writes');
 console.log('archive journal: disk guard, source boundary, point-in-time copy and checkpoint passed');
}finally{journal?.close();rmSync(dir,{recursive:true,force:true});}
