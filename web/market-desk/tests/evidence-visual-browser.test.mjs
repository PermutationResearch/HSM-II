import {test} from 'node:test';
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';
import {runAgentTurn} from '../../research/core/local-research-agent.mjs';
import {codexStreamingModelCall} from '../../research/models/streaming-models.mjs';

test('evidence-selected visual streams into the research conversation',async()=>{
 const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8'),js=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8'),registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
 const result={schema:'research-sensitivity/v1',product:'fixture',axes:[{id:'spread',op:'<=',thresholds:[1,2]}],cells:[[{samples:3,mean:.2},{samples:0,mean:null}]],outcome:{unit:'pct'},provenance:{source:'fixture'}};
 const live=process.env.RESEARCH_LIVE_CODEX==='1',calls=[],events=[];
 const question=live?'For this integration test, call research_workspace, then call present_evidence_visual on its first suggested view even if the table is already displayed. The study is a synthetic fixture.':'Show the evidence';
 let finishTurn;const completed=new Promise(resolve=>{finishTurn=resolve});
 const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(js)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
  if(req.url==='/ask'){let body='';for await(const chunk of req)body+=chunk;res.writeHead(200,{'content-type':'application/x-ndjson'});let turn=0;const tool={name:'research_workspace',description:'Fixture',inputSchema:{type:'object',properties:{}},handler:()=>result};
   try{const request=JSON.parse(body);assert.equal(request.question,question);await runAgentTurn({question:request.question,tools:[tool],emit:event=>{if(['error','answer','step'].includes(event.type))events.push(event);res.write(JSON.stringify(event)+'\n')},onTool:name=>calls.push(name),modelCall:live?codexStreamingModelCall:async({messages})=>{if(turn++===0)return {tool_calls:[{function:{name:'research_workspace',arguments:{}}}]};if(turn===2){const data=JSON.parse(messages.at(-1).content);return {tool_calls:[{function:{name:'present_evidence_visual',arguments:{evidence_id:data.presentation_hints.evidence_id,visual_index:0}}}]}}return {content:'Here is the evidence.'}}});res.end(JSON.stringify({type:'done'})+'\n')}catch(error){events.push({type:'error',text:error.message});res.end(JSON.stringify({type:'error',text:error.message})+'\n')}finally{finishTurn()}return;
  }
  res.setHeader('content-type','text/html');res.end(html);
 });
 await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));let browser;
 try{browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});const page=await browser.newPage();await page.goto(`http://127.0.0.1:${server.address().port}/`);await page.getByLabel('Research question').fill(question);await page.getByRole('button',{name:'Send'}).click();const visual=page.getByRole('article').filter({has:page.getByRole('heading',{name:'Training sensitivity'})});try{await Promise.race([visual.waitFor({timeout:live?90000:5000}),completed.then(()=>visual.waitFor({timeout:3000}))])}catch(error){throw Error(`${error.message}\nRecorded calls and events: ${JSON.stringify({calls,events})}`)}assert.ok(await visual.getByText('0.2',{exact:true}).count());assert.ok(await visual.getByText('—',{exact:true}).count(),'missing value is not rendered as zero');assert.deepEqual(calls.slice(0,2),['research_workspace','present_evidence_visual']);}
 finally{await browser?.close();await new Promise(resolve=>server.close(resolve))}
});
