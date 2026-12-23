import {test} from 'node:test';
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';
import {runAgentTurn} from '../../research/core/local-research-agent.mjs';
import {codexStreamingModelCall} from '../../research/models/streaming-models.mjs';
import {normalizeDataset,optimize} from '../research/common-engine.mjs';
import {presentationHints} from '../../research/core/presentation-hints.mjs';

test('ranked training and selected holdout evidence appear separately in chat',async()=>{
 const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8'),js=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8'),registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
 const base=1577836800,iso=n=>new Date(n*1000).toISOString();
 const dataset=normalizeDataset('thelma',{decisions:Array.from({length:8},(_,i)=>({symbol:'SYNTHETIC',decision_at:iso(base+i*100),factors:{x:{value:i,available_at:iso(base+i*100),source:'synthetic fixture'}},outcome:{return_pct:i,benchmark_return_pct:0,horizon_end:iso(base+i*100+20),observed_at:iso(base+i*100+20),benchmark_observed_at:iso(base+i*100+20)}}))});
 const result=optimize(dataset,{features:[{id:'x'}],folds:[{start:base+300,end:base+500}],train_start:base+100,holdout_start:base+600,holdout_end:base+900,embargo_seconds:20,evaluated_at:base+1000,seed:2,trials:10,min_samples:1});
 assert.ok(result.selection,'the synthetic dataset produces an actual optimization result');
 const legacy=structuredClone(result);delete legacy.candidates[0].train.eligible;delete legacy.candidates[0].train.positive_count;
 const legacyRow=presentationHints('research_workspace',legacy).available[0].visual.grid.records[0];assert.equal(legacyRow.train_eligible,null);assert.equal(legacyRow.train_positive,null,'missing saved counts stay unavailable');
 const live=process.env.RESEARCH_LIVE_CODEX==='1',calls=[],events=[];
 const question='For this synthetic fixture, call research_workspace and then present_evidence_visual for all three suggested views, indices 0, 1 and 2, even if already displayed. Show ranked rules, the selected rule holdout, and validation fold rules separately.';
 let finishTurn;const completed=new Promise(resolve=>{finishTurn=resolve});
 const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(js)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
  if(req.url==='/ask'){let body='';for await(const chunk of req)body+=chunk;res.writeHead(200,{'content-type':'application/x-ndjson'});let turn=0,evidenceId;const tool={name:'research_workspace',description:'Returns a synthetic optimization fixture',inputSchema:{type:'object',properties:{}},handler:()=>result};
   try{const request=JSON.parse(body);assert.equal(request.question,question);await runAgentTurn({question:request.question,tools:[tool],emit:event=>{if(['error','answer','step'].includes(event.type))events.push(event);res.write(JSON.stringify(event)+'\n')},onTool:(name,args)=>calls.push({name,args}),modelCall:live?codexStreamingModelCall:async({messages})=>{if(turn++===0)return {tool_calls:[{function:{name:'research_workspace',arguments:{}}}]};if(turn===2){evidenceId=JSON.parse(messages.at(-1).content).presentation_hints.evidence_id;return {tool_calls:[0,1,2].map(visual_index=>({function:{name:'present_evidence_visual',arguments:{evidence_id:evidenceId,visual_index}}}))}}return {content:'Here is the synthetic evidence.'}}});res.end(JSON.stringify({type:'done'})+'\n')}catch(error){events.push({type:'error',text:error.message});res.end(JSON.stringify({type:'error',text:error.message})+'\n')}finally{finishTurn()}return;
  }
  res.setHeader('content-type','text/html');res.end(html);
 });
 await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));let browser;
 try{browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});const page=await browser.newPage();await page.goto(`http://127.0.0.1:${server.address().port}/`);await page.getByLabel('Research question').fill(question);await page.getByRole('button',{name:'Send'}).click();
  const ranked=page.getByRole('article').filter({has:page.getByRole('heading',{name:'Ranked threshold rules'})}),holdout=page.getByRole('article').filter({has:page.getByRole('heading',{name:'Selected rule · holdout'})}),folds=page.getByRole('article').filter({has:page.getByRole('heading',{name:'Validation fold rules'})});
  try{await Promise.race([Promise.all([ranked.waitFor({timeout:live?90000:5000}),holdout.waitFor({timeout:live?90000:5000}),folds.waitFor({timeout:live?90000:5000})]),completed.then(()=>Promise.all([ranked.waitFor({timeout:3000}),holdout.waitFor({timeout:3000}),folds.waitFor({timeout:3000})]))])}catch(error){throw Error(`${error.message}\nRecorded calls and events: ${JSON.stringify({calls,events})}`)}
  assert.ok(await ranked.getByText('Mean validation outcome',{exact:true}).count());assert.ok(await holdout.getByText('Mean outcome',{exact:true}).count());
  assert.ok(await ranked.getByText('Training eligible outcomes',{exact:true}).count(),'the denominator is identified');
  assert.ok(await ranked.getByText('Positive training outcomes',{exact:true}).count(),'the positive count is identified');
  const first=result.candidates[0].train;assert.ok(await ranked.getByRole('cell',{name:String(first.eligible),exact:true}).count(),'eligible count comes from the optimizer');
  assert.ok(await holdout.getByText(String(result.selection.holdout.samples),{exact:true}).count(),'holdout sample count comes from the optimizer');
  assert.ok((await holdout.innerText()).includes(`Holdout end ${iso(base+900)}`),'holdout view shows its recorded end');assert.ok((await folds.innerText()).includes('Embargo 20 seconds'),'validation view shows its recorded embargo');
  assert.ok(await folds.getByText('Fold rule',{exact:true}).count());
  assert.deepEqual(calls.filter(call=>call.name==='present_evidence_visual').map(call=>call.args.visual_index).sort(),[0,1,2]);
 }finally{await browser?.close();await new Promise(resolve=>server.close(resolve))}
});
