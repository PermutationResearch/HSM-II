import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFileSync} from 'node:fs';
import {chromium,launchOptions} from './playwright-env.mjs';
import {researchReporting,withRetainedResearchReporting} from '../research/research-reporting.mjs';

const snapshot={id:'a'.repeat(64),product:'thelma',dataset:{rows:[{at:10},{at:20},{at:40}],provenance:{sha256:'b'.repeat(64)},outcome:{unit:'percent',description:'Synthetic raw return'},costs:{description:'Costs not modeled',source:'Synthetic fixture'}},engine:{sha256:'c'.repeat(64)}};
const payload={schema:'research-check/v1',product:'thelma',features:[{id:'x'}],snapshot:{id:snapshot.id},coverage:{input:3,outcome_eligible:2,features:{x:{available:1,missing:2,late:0,warmup:0,undefined_transform:0}},joint:{feature_complete:1},exclusion_reasons:{pending_outcome:1}},label_baseline:{samples:2,eligible:2,mean:-0.1,median:-0.1,positive_count:1,positive_rate:0.5},outcome:snapshot.dataset.outcome,costs:snapshot.dataset.costs};
const reopenedSnapshot={...snapshot,id:'d'.repeat(64)},reopenedPayload={...payload,snapshot:{id:reopenedSnapshot.id}};
const [zoom]=withRetainedResearchReporting([{name:'zoom_evidence',handler:()=>({kind:'evidence_zoom',tool:'research_workspace',path:'',value:reopenedPayload})}],{evidence:{get:()=>({payload:reopenedPayload,args:{request_json:'{"evaluated_at":30}'}})},snapshot:()=>reopenedSnapshot});
const events=[{type:'evidence',name:'research_workspace',data:{...payload,research_report:researchReporting(payload,snapshot,{evaluated_at:30})}},{type:'evidence',name:'zoom_evidence',data:await zoom.handler({evidence_id:'ev_1111111111111111'})},{type:'answer',text:'Synthetic reporting display check.'}];
const html=readFileSync(new URL('../../research/ui/local-workspace.html',import.meta.url)),chat=readFileSync(new URL('../../research/ui/chat-workspace.js',import.meta.url)),registry=readFileSync(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url));
const server=createServer(async(req,res)=>{
 if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
 if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
 if(req.url==='/mcp-app-host.js')return res.end('');
 if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
 if(req.url==='/desk-state'){res.setHeader('content-type','application/json');return res.end('{}')}
 if(req.url==='/workspace-events'){res.writeHead(200,{'content-type':'text/event-stream'});res.write(': connected\n\n');req.on('close',()=>res.end());return}
 if(req.url==='/ask'){req.resume();await new Promise(r=>req.on('end',r));res.writeHead(200,{'content-type':'application/x-ndjson'});return res.end(events.map(e=>JSON.stringify(e)).join('\n')+'\n')}
 res.setHeader('content-type','text/html');res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));const browser=await chromium.launch(launchOptions({headless:true}));
try{
 const page=await browser.newPage({viewport:{width:1280,height:1000}}),errors=[];page.on('pageerror',e=>errors.push(e.message));await page.goto('http://127.0.0.1:'+server.address().port);await page.getByLabel('Research question').fill('Show the retained study basis');await page.getByRole('button',{name:'Send',exact:true}).click();
 const panels=page.locator('.research-reporting');await panels.nth(1).waitFor();assert.equal(await panels.count(),2,'direct and reopened workspace results put their research basis beside the answer');
 for(let i=0;i<2;i++){
  const panel=panels.nth(i);await panel.locator(':scope > summary').click();const text=await panel.innerText();
  assert.match(text,/Observations\s+3/);assert.match(text,/Outcomes known\s+2/);assert.match(text,/Feature-complete\s+1/);assert.match(text,/Regimes covered\s+Not reported/);assert.match(text,/Costs not modeled/);assert.match(text,/not evidence of strategy alpha/);
 }
 const panel=panels.first();await panel.getByText('Source and exclusions',{exact:true}).click();assert.match(await panel.innerText(),new RegExp(snapshot.id));await page.setViewportSize({width:390,height:844});await panel.scrollIntoViewIfNeeded();assert.ok(await panel.evaluate(n=>n.scrollWidth<=n.clientWidth+2),'receipt hashes wrap at phone width');assert.deepEqual(errors,[]);
 console.log('Research reporting browser: custom coverage card, reopened evidence, unknowns, costs and mobile receipt wrapping PASS');
}finally{await browser.close();await new Promise(r=>server.close(r))}
