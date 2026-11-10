import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, writeFileSync, appendFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { readShadowObservations } from '../research/pinechart-shadow-observations.mjs';
import { shadowBookDataset } from '../research/pinechart-shadow-research.mjs';
import { researchTools } from '../research-mcp.mjs';
import { handleMcpMessage } from '../agent-mcp.mjs';

test('shadow books retain local receipt time and never join connections or markets', async () => {
  const dir=mkdtempSync(join(tmpdir(),'shadow-source-'));
  try {
    const book=(time,coin,bid,ask)=>({type:'book',time,coin,data:{coin,time:time-100,levels:[[{px:String(bid),sz:'20'}],[{px:String(ask),sz:'30'}]]}});
    const events=[{type:'start',time:1000,coin:'#10',target:100,expiry:99999999},book(2000,'#10',.4,.5),
      {type:'disconnect',time:3000,coin:'#10'},book(4000,'#10',.1,.2),
      {type:'start',time:5000,coin:'#20',target:200,expiry:99999999},book(6000,'#10',.1,.2),book(7000,'#20',.6,.7)];
    writeFileSync(join(dir,'shadow-123.jsonl'),events.map(x=>JSON.stringify(x)).join('\n')+'\n');
    const result=await readShadowObservations(dir);
    assert.equal(result.market.coin,'#20');assert.equal(result.rows.length,1);
    assert.equal(result.rows[0].received_at,7);assert.equal(result.rows[0].provider_time,6.9);
    assert.equal(result.rows[0].bid,.6);assert.equal(result.rows[0].ask,.7);
    assert.equal(result.status,'observed');assert.match(result.note,/not.*fill/i);
    const server={tools:researchTools({}, {pineShadow:dir}),serverInfo:{name:'test',version:'1'}};
    const response=await handleMcpMessage({jsonrpc:'2.0',id:1,method:'tools/call',params:{name:'get_pinechart_shadow_book',arguments:{}}},server);
    assert.equal(response.result.isError,false);assert.deepEqual(response.result.structuredContent.rows,result.rows,'MCP exposes the same recorded observations');
    await assert.rejects(readShadowObservations(dir,{maxBytes:2}),/size limit/);
  } finally { rmSync(dir,{recursive:true,force:true}); }
});

test('latest connection reports how many sampled books were omitted from its bounded history', async () => {
  const dir=mkdtempSync(join(tmpdir(),'shadow-coverage-'));
  try {
    const start={type:'start',time:1000,coin:'#10',target:100,expiry:9999999999999};
    const books=Array.from({length:1003},(_,i)=>({type:'book',time:300000*(i+1),coin:'#10',data:{coin:'#10',levels:[[{px:'.4'}],[{px:'.5'}]]}}));
    writeFileSync(join(dir,'shadow-1.jsonl'),[start,...books].map(JSON.stringify).join('\n')+'\n');
    const result=await readShadowObservations(dir);
    assert.equal(result.rows.length,1000);
    assert.equal(result.coverage.sampled_observations,1003);
    assert.equal(result.coverage.omitted_observations,3);
    assert.equal(result.coverage.truncated,true);
    assert.deepEqual(shadowBookDataset(result).source_coverage.retention,result.coverage);
    appendFileSync(join(dir,'shadow-1.jsonl'),JSON.stringify({...start,time:400000000})+'\n');
    const restarted=await readShadowObservations(dir);
    assert.deepEqual(restarted.coverage,{sampled_observations:0,retained_observations:0,omitted_observations:0,truncated:false});
  } finally {rmSync(dir,{recursive:true,force:true});}
});

test('large shadow recordings retain the latest connection without the old default size failure', async () => {
  const dir=mkdtempSync(join(tmpdir(),'shadow-large-')),path=join(dir,'shadow-1.jsonl');
  try {
    writeFileSync(path,JSON.stringify({type:'start',time:1000,coin:'#10',target:100,expiry:999999999})+'\n');
    const chunk=Buffer.from('{"type":"heartbeat"}\n'.repeat(50000));
    for(let i=0;i<33;i++)appendFileSync(path,chunk);
    appendFileSync(path,[{type:'start',time:5000,coin:'#20',target:200,expiry:999999999},{type:'book',time:6000,coin:'#20',data:{coin:'#20',levels:[[{px:'.4'}],[{px:'.5'}]]}}].map(JSON.stringify).join('\n')+'\n');
    const result=await readShadowObservations(dir);
    assert.equal(result.market.coin,'#20');assert.equal(result.market.connection_started_at,5);
    assert.equal(result.rows.length,1);assert.equal(result.rows[0].received_at,6);
    await assert.rejects(readShadowObservations(dir,{maxBytes:1024}),/size limit/);
  } finally {rmSync(dir,{recursive:true,force:true});}
});
