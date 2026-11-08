import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createResearchJobs} from '../research-jobs.mjs';
import {monitorPolymarketBooks} from '../research/polymarket-forward-monitor.mjs';
import {reviewPolymarketWatch} from '../research/polymarket-forward-review.mjs';
import {createMarketData} from '../../research/sources/market-data/market-data.mjs';

test('monitor requests a new book even when an earlier lookup is cached',async()=>{
 const dir=mkdtempSync(join(tmpdir(),'poly-cache-watch-'));let jobs;const original=Date.now;let time=1000000,calls=0;
 try{Date.now=()=>time;const marketData=createMarketData({now:()=>time,fetchImpl:async()=>{calls++;return new Response(JSON.stringify({asset_id:'123',bids:[{price:'.4',size:'1'}],asks:[{price:'.6',size:'1'}]}));}});
 await marketData.polymarketBook({token_id:'123'});jobs=createResearchJobs({dbPath:join(dir,'research.sqlite'),storePath:join(dir,'unused')});jobs.createPolymarketWatch({token_id:'123',name:'Threshold',threshold:.5,op:'>='});time=1002000;
 const report=await monitorPolymarketBooks(jobs,{marketData,now:1002});assert.equal(report.sampled,1);assert.equal(calls,2,'monitor bypasses the pre-watch cached response');
 }finally{Date.now=original;if(jobs)await jobs.close();rmSync(dir,{recursive:true,force:true})}
});

test('duplicate receipt timestamps are not counted as recorded samples',async()=>{
 const dir=mkdtempSync(join(tmpdir(),'poly-duplicate-'));let jobs;const clock=Date.now;
 try{Date.now=()=>1000000;jobs=createResearchJobs({dbPath:join(dir,'research.sqlite'),storePath:join(dir,'unused')});jobs.createPolymarketWatch({token_id:'123',name:'Threshold',threshold:.5,op:'>='});
 const marketData={polymarketBook:async()=>({kind:'polymarket_book',token_id:'123',observed_at:1001,best_bid:.4,best_ask:.6})};
 assert.equal((await monitorPolymarketBooks(jobs,{marketData,now:1002})).sampled,1);
 const repeated=await monitorPolymarketBooks(jobs,{marketData,now:1002});
 assert.equal(repeated.sampled,0,'a duplicate timestamp is not newly persisted');assert.equal(repeated.duplicates,1);assert.equal(repeated.status,'partial');
 assert.equal(jobs.listPolymarketWatches()[0].samples,1);
 }finally{Date.now=clock;if(jobs)await jobs.close();rmSync(dir,{recursive:true,force:true})}
});

test('failed polls interrupt forward comparisons and firing changes',async()=>{
 const dir=mkdtempSync(join(tmpdir(),'poly-failure-gap-'));let jobs;const clock=Date.now;
 try{Date.now=()=>1000000;jobs=createResearchJobs({dbPath:join(dir,'research.sqlite'),storePath:join(dir,'unused')});const watch=jobs.createPolymarketWatch({token_id:'123',name:'Threshold',threshold:.5,op:'>='});
 const book=(at,bid,ask)=>({kind:'polymarket_book',token_id:'123',observed_at:at,best_bid:bid,best_ask:ask});jobs.recordPolymarketBook(watch.id,book(1001,.6,.8));await monitorPolymarketBooks(jobs,{marketData:{polymarketBook:async()=>{throw Error('offline')}},now:1301});jobs.recordPolymarketBook(watch.id,book(1601,.2,.4));Date.now=()=>1700000;
 assert.equal(jobs.listPolymarketWatches()[0].firing_change,null,'a failed intervening poll prevents a claimed transition');const data=jobs.polymarketWatchReviewData(watch.id,1700);const result=reviewPolymarketWatch(data.watch,data.samples,{horizon_seconds:600,evaluated_at:1700});assert.equal(result.firing.eligible,0);assert.equal(result.firing.excluded_gap_or_missing,1,'a horizon cannot bridge a failed poll');
 }finally{Date.now=clock;if(jobs)await jobs.close();rmSync(dir,{recursive:true,force:true})}
});

test('a failed poll that cannot be recorded reports the write failure',async()=>{
 const dir=mkdtempSync(join(tmpdir(),'poly-failure-write-'));let jobs;const clock=Date.now;
 try{Date.now=()=>1000000;jobs=createResearchJobs({dbPath:join(dir,'research.sqlite'),storePath:join(dir,'unused')});jobs.createPolymarketWatch({token_id:'123',name:'Threshold',threshold:.5,op:'>='});const result=await monitorPolymarketBooks(jobs,{marketData:{polymarketBook:async()=>{throw Error('offline')}},now:1000});assert.match(result.errors[0].error,/offline/);assert.match(result.errors[0].record_error,/after watch creation/);assert.equal(jobs.listPolymarketWatches()[0].samples,0);
 }finally{Date.now=clock;if(jobs)await jobs.close();rmSync(dir,{recursive:true,force:true})}
});

test('opt-in watches retain only post-creation book observations and report unavailable and errors',async()=>{
 const dir=mkdtempSync(join(tmpdir(),'poly-forward-'));let jobs;const clock=Date.now;
 try{Date.now=()=>1000000;jobs=createResearchJobs({dbPath:join(dir,'research.sqlite'),storePath:join(dir,'unused')});const watch=jobs.createPolymarketWatch({token_id:'123',name:'Above half',threshold:.5,op:'>='});assert.equal(watch.frozen_at,1000);let book={kind:'polymarket_book',token_id:'123',observed_at:1001,midpoint:.6,best_bid:.5,best_ask:.7};const marketData={polymarketBook:async()=>book};let result=await monitorPolymarketBooks(jobs,{marketData,now:1002});assert.equal(result.status,'ok');assert.equal(jobs.listPolymarketWatches()[0].latest.firing,true);book={...book,observed_at:1003,midpoint:null,best_ask:null};result=await monitorPolymarketBooks(jobs,{marketData,now:1004});assert.equal(jobs.listPolymarketWatches()[0].latest.firing,null,'missing midpoint is unavailable');assert.equal(result.status,'partial');const prior=jobs.listPolymarketWatches()[0].samples;result=await monitorPolymarketBooks(jobs,{marketData:{polymarketBook:async()=>{throw Error('offline')}},now:1005});assert.equal(result.status,'partial');assert.equal(jobs.listPolymarketWatches()[0].samples,prior+1,'a failed fetch leaves an unavailable observation');assert.equal(jobs.listPolymarketWatches()[0].latest.firing,null);assert.equal(jobs.listPolymarketWatches()[0].latest.availability,'fetch_failed');assert.match(result.errors[0].error,/offline/);jobs.close();jobs=createResearchJobs({dbPath:join(dir,'research.sqlite'),storePath:join(dir,'unused')});assert.equal(jobs.listPolymarketWatches()[0].samples,3,'samples survive restart');assert.throws(()=>jobs.recordPolymarketBook(watch.id,{...book,token_id:'999'}),/match/i);assert.throws(()=>jobs.recordPolymarketBook(watch.id,{...book,observed_at:1000}),/creation/i);
 }finally{Date.now=clock;if(jobs)await jobs.close();rmSync(dir,{recursive:true,force:true})}
});

test('watch tools expose recorded samples and retirement preserves history',async()=>{
 const {researchTools}=await import('../research-mcp.mjs');const {handleMcpMessage}=await import('../agent-mcp.mjs');const dir=mkdtempSync(join(tmpdir(),'poly-watch-mcp-'));let jobs;const clock=Date.now;
 try{Date.now=()=>1000000;jobs=createResearchJobs({dbPath:join(dir,'research.sqlite'),storePath:join(dir,'unused')});let calls=0;const marketData={polymarketBook:async({token_id})=>(calls++,{kind:'polymarket_book',token_id,observed_at:1001,best_bid:.4,best_ask:.6})};const server={tools:researchTools(jobs,{}, {marketData}),serverInfo:{name:'test',version:'1'}};const call=async(name,args={})=>{const r=await handleMcpMessage({jsonrpc:'2.0',id:1,method:'tools/call',params:{name,arguments:args}},server);assert.equal(r.result?.isError,false,JSON.stringify(r));return r.result.structuredContent};const empty=await monitorPolymarketBooks(jobs,{marketData,now:1002});assert.equal(empty.status,'no_saved_watches');assert.equal(calls,0);const watch=await call('start_polymarket_watch',{token_id:'123',name:'Midpoint',threshold:.5,op:'>='});await monitorPolymarketBooks(jobs,{marketData,now:1002});assert.equal((await call('list_polymarket_watches')).watches[0].latest.firing,true);assert.equal((await call('list_polymarket_watch_samples',{id:watch.id})).samples[0].midpoint,.5);assert.equal((await call('retire_polymarket_watch',{id:watch.id})).retired,true);await monitorPolymarketBooks(jobs,{marketData,now:1003});assert.equal(calls,1,'retired watches are not polled');assert.equal((await call('list_polymarket_watch_samples',{id:watch.id})).samples.length,1);
 }finally{Date.now=clock;if(jobs)await jobs.close();rmSync(dir,{recursive:true,force:true})}
});

test('watch review distinguishes stale observations and changes between known samples',async()=>{
 const dir=mkdtempSync(join(tmpdir(),'poly-fresh-'));let jobs;const clock=Date.now;
 try{Date.now=()=>1000000;jobs=createResearchJobs({dbPath:join(dir,'research.sqlite'),storePath:join(dir,'unused')});const watch=jobs.createPolymarketWatch({token_id:'123',name:'Threshold',threshold:.5,op:'>='});const book=(at,bid,ask)=>({kind:'polymarket_book',token_id:'123',observed_at:at,best_bid:bid,best_ask:ask});jobs.recordPolymarketBook(watch.id,book(1001,.2,.4));jobs.recordPolymarketBook(watch.id,book(1002,.6,.8));Date.now=()=>1003000;let current=jobs.listPolymarketWatches()[0];assert.equal(current.freshness.status,'fresh');assert.equal(current.firing_change,'started');Date.now=()=>2000000;current=jobs.listPolymarketWatches()[0];assert.equal(current.freshness.status,'stale');jobs.recordPolymarketBook(watch.id,book(1004,.6,null));jobs.recordPolymarketBook(watch.id,book(1005,.2,.4));current=jobs.listPolymarketWatches()[0];assert.equal(current.firing_change,null,'unavailable intervening observation cannot imply a change');Date.now=()=>1004000;assert.equal(jobs.listPolymarketWatches()[0].freshness.status,'future');
 }finally{Date.now=clock;if(jobs)await jobs.close();rmSync(dir,{recursive:true,force:true})}
});

test('watch firing changes are unknown after a monitoring gap',async()=>{
 const dir=mkdtempSync(join(tmpdir(),'poly-gap-transition-'));let jobs;const clock=Date.now;
 try{Date.now=()=>1000000;jobs=createResearchJobs({dbPath:join(dir,'research.sqlite'),storePath:join(dir,'unused')});const watch=jobs.createPolymarketWatch({token_id:'123',name:'Threshold',threshold:.5,op:'>='});
 const book=(at,bid,ask)=>({kind:'polymarket_book',token_id:'123',observed_at:at,best_bid:bid,best_ask:ask});
 jobs.recordPolymarketBook(watch.id,book(1001,.2,.4));jobs.recordPolymarketBook(watch.id,book(1901,.6,.8));Date.now=()=>1902000;
 assert.equal(jobs.listPolymarketWatches()[0].firing_change,'started','the 15-minute boundary remains comparable');
 jobs.recordPolymarketBook(watch.id,book(2802,.2,.4));Date.now=()=>2803000;
 assert.equal(jobs.listPolymarketWatches()[0].firing_change,null,'an outage does not establish when the signal changed');
 }finally{Date.now=clock;if(jobs)await jobs.close();rmSync(dir,{recursive:true,force:true})}
});

test('fresh failed polls do not present unavailable quotes as fresh',async()=>{
 const dir=mkdtempSync(join(tmpdir(),'poly-availability-'));let jobs;const clock=Date.now;
 try{Date.now=()=>1000000;jobs=createResearchJobs({dbPath:join(dir,'research.sqlite'),storePath:join(dir,'unused')});const watch=jobs.createPolymarketWatch({token_id:'123',name:'Threshold',threshold:.5,op:'>='});const book=(at,bid,ask)=>({kind:'polymarket_book',token_id:'123',observed_at:at,best_bid:bid,best_ask:ask});jobs.recordPolymarketBook(watch.id,book(1001,.3,.5));jobs.recordPolymarketBook(watch.id,book(1301,null,null));Date.now=()=>1400000;let current=jobs.listPolymarketWatches()[0];assert.equal(current.freshness.status,'unavailable');assert.equal(current.freshness.last_attempt_at,1301);assert.equal(current.freshness.last_available_at,1001);assert.equal(current.freshness.available_age_seconds,399);assert.equal(current.latest.firing,null);jobs.recordPolymarketBook(watch.id,book(1401,.5,.7));Date.now=()=>1402000;current=jobs.listPolymarketWatches()[0];assert.equal(current.freshness.status,'fresh');assert.equal(current.freshness.last_available_at,1401);assert.equal(current.freshness.available_age_seconds,1);
 }finally{Date.now=clock;if(jobs)await jobs.close();rmSync(dir,{recursive:true,force:true})}
});
