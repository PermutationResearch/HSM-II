// These turns check which tools the agent is authorized to use by reading the full tool list, so the tool map
// (which shows only loaded groups) is off here; tests/tool-map.test.mjs checks permission with the map on.
import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp,rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createResearchJobs} from '../research-jobs.mjs';
import {researchTools} from '../research-mcp.mjs';
import {handleMcpMessage} from '../agent-mcp.mjs';
import {runAgentTurn} from '../../research/core/local-research-agent.mjs';
import {DatabaseSync} from 'node:sqlite';
import {presentationHints} from '../../research/core/presentation-hints.mjs';
import {validateVisual} from '../../research/core/json-runtime/visual-catalog.mjs';

test('retirement preserves research and restoration starts a new monitoring period',async()=>{
 const dir=await mkdtemp(join(tmpdir(),'workspace-lifecycle-'));let jobs;const originalNow=Date.now;
 try{
  Date.now=()=>1000*1000;jobs=createResearchJobs({dbPath:join(dir,'research.sqlite'),storePath:join(dir,'unused')});
  const saved=jobs.saveWorkspace({product:'pinechart_shadow_history',name:'Rule',record:{selection:{rule:[{id:'midpoint',op:'>',value:.5}]}}});
  jobs.recordWorkspaceObservations(saved.id,[{entity:'#1',at:1001,firing:true}],{entity:'#1',at:1001,firing:true});jobs.recordMonitor('pinechart_shadow_history','ok',{signals:[{id:saved.id}]},null,1002);
  const call=async(name,args)=>{const reply=await handleMcpMessage({jsonrpc:'2.0',id:1,method:'tools/call',params:{name,arguments:args}},{tools:researchTools(jobs,{})});assert.equal(reply.result.isError,false,JSON.stringify(reply));return reply.result.structuredContent;};
  Date.now=()=>1100*1000;assert.equal((await call('set_workspace_signal_retired',{product:'pinechart_shadow_history',id:saved.id,retired:true})).retired,true);
  assert.equal(jobs.listWorkspace('pinechart_shadow_history').length,0);assert.equal(jobs.monitorStatus().some(row=>row.product==='pinechart_shadow_history'),false);
  assert.equal((await call('get_workspace_signal',{product:'pinechart_shadow_history',id:saved.id})).retired,true);
  Date.now=()=>1200*1000;const restored=await call('set_workspace_signal_retired',{product:'pinechart_shadow_history',id:saved.id,retired:false});assert.equal(restored.monitor_from,1200);
  const entry=jobs.listWorkspace('pinechart_shadow_history')[0];assert.equal(entry.frozen_at,1000);assert.equal(entry.monitor_from,1200);assert.equal(entry.last_observation,null);assert.deepEqual(entry.record.selection.rule,saved.selection.rule);
  const events=jobs.recordWorkspaceObservations(saved.id,[{entity:'#1',at:1201,firing:false}],{entity:'#1',at:1201,firing:false});assert.deepEqual(events.map(event=>event.at),[1201]);
  const db=new DatabaseSync(join(dir,'research.sqlite'));assert.equal(db.prepare('SELECT count(*) AS n FROM workspace_signal_events WHERE catalog_id=?').get(saved.id).n,2,'prior monitoring events are preserved');db.close();
  await jobs.close();jobs=createResearchJobs({dbPath:join(dir,'research.sqlite'),storePath:join(dir,'unused')});assert.equal(jobs.listWorkspace('pinechart_shadow_history')[0].monitor_from,1200);
 }finally{Date.now=originalNow;await jobs?.close();await rm(dir,{recursive:true,force:true});}
});

test('the chat offers lifecycle writes only on an explicit request',async()=>{
 const tool={name:'set_workspace_signal_retired',inputSchema:{type:'object'},handler:()=>({})};
 for(const [question,expected] of [['Show my saved rules',false],['Retire this signal',true],['Restore this rule',true]]){
  let offered;await runAgentTurn({toolMap:false,question,tools:[tool],emit:()=>{},modelCall:async({tools})=>{offered=tools.some(item=>(item.function?.name??item.name)===tool.name);return {content:'Done.'}}});assert.equal(offered,expected,question);
 }
});

test('an existing workspace catalog opens with its original rule active',async()=>{
 const dir=await mkdtemp(join(tmpdir(),'workspace-legacy-'));let jobs;
 try{
  const path=join(dir,'research.sqlite'),db=new DatabaseSync(path);db.exec('CREATE TABLE workspace_catalog (id TEXT PRIMARY KEY, product TEXT NOT NULL, name TEXT NOT NULL, frozen_at INTEGER NOT NULL, record TEXT NOT NULL, last_observation TEXT)');db.prepare('INSERT INTO workspace_catalog VALUES (?,?,?,?,?,?)').run('legacy','thelma','Existing rule',100,JSON.stringify({selection:{rule:[{id:'x',op:'>',value:0}]}}),null);db.close();
  jobs=createResearchJobs({dbPath:path,storePath:join(dir,'unused')});const entry=jobs.listWorkspace('thelma')[0];assert.equal(entry.id,'legacy');assert.equal(entry.retired,false);assert.equal(entry.monitor_from,100);
 }finally{await jobs?.close();await rm(dir,{recursive:true,force:true});}
});

test('the catalog offers a bounded visual with exact rules and lifecycle states',()=>{
 const signal={id:'one',name:'Midpoint rule',retired:false,frozen_at:1000,monitor_from:1200,rule:[{id:'midpoint',op:'>',value:.5}]};
 const hints=presentationHints('list_workspace_signals',{product:'pinechart_shadow_history',signals:[signal,{...signal,id:'two',retired:true}]});
 const visual=hints.available[0].visual;assert.ok(validateVisual(visual));assert.equal(visual.grid.records[0].condition,'midpoint > 0.5');assert.equal(visual.grid.records[0].status,'Active');assert.equal(visual.grid.records[1].status,'Retired');assert.equal(visual.grid.records[0].monitor_from,'1970-01-01T00:20:00.000Z');
 const large=presentationHints('list_workspace_signals',{product:'thelma',signals:Array.from({length:105},(_,i)=>({...signal,id:String(i)}))}).available[0].visual;assert.equal(large.grid.records.length,100);assert.match(large.summary,/100 of 105/);assert.ok(validateVisual(large));
});

test('a chat turn can render the saved catalog evidence',async()=>{
 const tool={name:'list_workspace_signals',inputSchema:{type:'object'},handler:()=>({product:'thelma',signals:[{id:'rule-one',name:'Rule',retired:true,frozen_at:1000,monitor_from:1000,rule:[{id:'x',op:'>',value:0}]}]})},events=[];let turn=0;
 await runAgentTurn({toolMap:false,question:'Show my saved rules',tools:[tool],emit:event=>events.push(event),modelCall:async({messages})=>{if(turn++===0)return {tool_calls:[{function:{name:tool.name,arguments:{}}}]};if(turn===2){const hints=JSON.parse(messages.at(-1).content).presentation_hints;return {tool_calls:[{function:{name:'present_evidence_visual',arguments:{evidence_id:hints.evidence_id,visual_index:0}}}]};}return {content:'The saved catalog is shown.'};}});
 const visual=events.filter(event=>event.type==='ui_spec'&&!event.partial).at(-1)?.spec.elements.root.props;assert.equal(visual.title,'Saved research rules');assert.equal(visual.grid.records[0].status,'Retired');assert.equal(visual.grid.records[0].condition,'x > 0');
});

test('catalog pages retain a stable snapshot and disclose their range',async()=>{
 const dir=await mkdtemp(join(tmpdir(),'workspace-pages-'));let jobs;
 try{
  jobs=createResearchJobs({dbPath:join(dir,'research.sqlite'),storePath:join(dir,'unused')});
  for(let i=0;i<5;i++)jobs.saveWorkspace({product:'thelma',name:`Rule ${i}`,record:{selection:{rule:[{id:'x',op:'>',value:i}]}}});
  const call=async args=>(await handleMcpMessage({jsonrpc:'2.0',id:1,method:'tools/call',params:{name:'list_workspace_signals',arguments:args}},{tools:researchTools(jobs,{})}));
  const first=(await call({product:'thelma',limit:2})).result.structuredContent;assert.equal(first.signals.length,2);assert.equal(first.total_signals,5);assert.equal(first.next_offset,2);assert.match(first.source_sha256,/^[a-f0-9]{64}$/);
  const second=(await call({product:'thelma',limit:2,offset:2,expected_source_sha256:first.source_sha256})).result.structuredContent;assert.equal(second.signals.length,2);assert.equal(second.next_offset,4);assert.notEqual(first.signals[0].id,second.signals[0].id);
  const visual=presentationHints('list_workspace_signals',second).available[0].visual;assert.match(visual.summary,/3–4 of 5/);assert.ok(validateVisual(visual));
  const missing=await call({product:'thelma',offset:2});assert.ok(missing.error||missing.result?.isError,'later pages require the original snapshot');
  jobs.setWorkspaceRetired('thelma',first.signals[0].id,true);const changed=await call({product:'thelma',offset:2,expected_source_sha256:first.source_sha256});assert.ok(changed.error||changed.result?.isError,'a changed catalog cannot be paged as the old snapshot');
 }finally{await jobs?.close();await rm(dir,{recursive:true,force:true});}
});
