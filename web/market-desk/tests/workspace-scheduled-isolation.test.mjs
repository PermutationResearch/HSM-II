import {test} from 'node:test';
import assert from 'node:assert/strict';
import {runScheduledReview} from '../research/workspace-monitor.mjs';

test('a failed book collection records an error and still reviews rules and shadow',async()=>{
 const calls=[],recorded=[];const jobs={recordMonitor:(...args)=>recorded.push(args)};
 const result=await runScheduledReview(jobs,{}, {now:1700000000,collectThelma:()=>({status:'not_configured'}),reviewProducts:()=>({checked_at:1700000000,products:[{product:'trenches',status:'ok'}]}),collectBooks:async()=>{calls.push('books');throw Error('book collector failed')},reviewRules:()=>{calls.push('rules');return {status:'ok'}},reviewShadow:async()=>{calls.push('shadow');return {status:'ok'}}});
 assert.deepEqual(calls,['books','rules','shadow']);assert.deepEqual(recorded,[['workspace','ok',null,null,1700000000],['polymarket','error',null,'book collector failed',1700000000]]);assert.deepEqual(result.products.map(x=>[x.product,x.status]),[['trenches','ok'],['thelma_collector','not_configured'],['polymarket','error'],['polymarket_watch_rules','ok'],['pinechart_shadow_history','ok']]);
});


test('a failed product review is recorded and a later successful review clears it',async()=>{
 const recorded=[],jobs={recordMonitor:(...args)=>recorded.push(args)},options={now:1700000000,collectThelma:()=>({status:'ok'}),reviewProducts:()=>{throw Error('review failed')},collectBooks:async()=>({status:'ok'}),reviewRules:()=>({status:'ok'}),reviewShadow:async()=>({status:'ok'})};
 const failed=await runScheduledReview(jobs,{},options);assert.deepEqual(failed.products[0],{product:'workspace',status:'error'});assert.deepEqual(recorded[0],['workspace','error',null,'review failed',1700000000]);
 await runScheduledReview(jobs,{}, {...options,now:1700000300,reviewProducts:()=>({checked_at:1700000300,products:[]})});assert.deepEqual(recorded[1],['workspace','ok',null,null,1700000300]);
});
