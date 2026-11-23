// Real chat client + agent loop + evidence store + SQLite journal. Market/model fixtures keep arithmetic deterministic.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile,mkdtemp,rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {chromium,launchOptions} from './playwright-env.mjs';
import {market,NOW,EXPIRY} from './thalex-fixture.mjs';
import {thalexTools} from '../research/thalex-options.mjs';
import {createChatMemory} from '../research/chat-memory.mjs';
import {createDurableWorkbench} from '../research/durable-workbench.mjs';
import {createInteractiveWorkbench} from '../research/interactive-workbench.mjs';
import {createEvidenceStore} from '../../research/core/evidence-store.mjs';
import {runAgentTurn} from '../../research/core/local-research-agent.mjs';
const home=await mkdtemp(join(tmpdir(),'three-workflows-'));
const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8'),chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8'),registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
let evidence=createEvidenceStore({home}),memory=createChatMemory({home,evidence,modelCall:async()=>({content:'summary'})}),offline=false,reads=0;
const payoff=thalexTools(market(),{now:()=>NOW}).find(t=>t.name==='options_payoff');
const tools=[{...payoff,handler:async args=>{assert.equal(offline,false);reads++;return payoff.handler(args)}},
 {name:'get_funding',description:'Read venue funding',inputSchema:{type:'object'},handler:async()=>{assert.equal(offline,false);reads++;return {kind:'perp_funding',venue:'bybit',symbol:'BTC',source:'Bybit deterministic fixture',interval_hours:8,mean_annualized:0.1095,observed_at:1800000000,current:{time:1800000000,rate:0.0001},history:[{time:1799971200,rate:0.0001},{time:1800000000,rate:0.0001}],coverage:{requested_from:1799400000,requested_to:1800000000,first_payment:1799971200,last_payment:1800000000,payments:2},note:'Realized payments; positive means longs pay shorts.'}}},
 {name:'get_volatility',description:'Read equity volatility',inputSchema:{type:'object'},handler:async()=>{assert.equal(offline,false);reads++;return {kind:'vlab_volatility',ticker:'NVDA:US',source:'NYU Stern V-Lab fixture',as_of:'2027-01-15',verified:false,reproduction:{status:'fail'},volatility_pct:30,forecast:{horizon_days:[1,22,63],vol:[0.4,0.3,0.2]}}}},
];
const workbench=()=>createDurableWorkbench({run:createInteractiveWorkbench({tools,evidence}),chatMemory:memory,evidence});
const server=createServer(async(req,res)=>{try{
 const json=data=>{res.writeHead(200,{'content-type':'application/json'});res.end(JSON.stringify(data))};
 if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
 if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
 if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
 if(req.url==='/threads')return json(memory.list());
 if(req.url==='/interactive-workbench'){let raw='';for await(const c of req)raw+=c;return json(await workbench()(JSON.parse(raw)))}
 if(req.url==='/ask'){
  let raw='';for await(const c of req)raw+=c;const {question,thread_id}=JSON.parse(raw),journal=memory.open(thread_id);journal.append([{kind:'user',text:question}]);res.writeHead(200,{'content-type':'application/x-ndjson'});
  const emit=e=>res.write(JSON.stringify(e)+'\n');let step=0;
  const answer=await runAgentTurn({question,tools,toolMap:false,emit,evidenceStore:evidence,threadId:thread_id,onTool:(name,args,payload)=>journal.append([{kind:'tool',text:JSON.stringify({name,args,payload})}]),modelCall:async()=>step++?{content:'Saved research results are displayed.'}:{tool_calls:[{function:{name:'options_payoff',arguments:{underlying:'BTC',strategy:'put',strike:100000,expiry:EXPIRY,quantity:2}}},{function:{name:'get_funding',arguments:{venue:'bybit',symbol:'BTC',period_hours:168}}},{function:{name:'get_volatility',arguments:{ticker:'NVDA'}}}]}});
  journal.append([{kind:'talk',text:answer}]);emit({type:'done'});return res.end();
 }
 res.setHeader('content-type','text/html');res.end(html);
 }catch(error){res.writeHead(400,{'content-type':'application/json'});res.end(JSON.stringify({error:error.message}))}});
await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));let browser;
try{
 browser=await chromium.launch(launchOptions({headless:true}));let context=await browser.newContext(),page=await context.newPage();page.setDefaultTimeout(7000);const errors=[];page.on('pageerror',e=>errors.push(e.message));
 const url=`http://127.0.0.1:${server.address().port}/`;await page.goto(url);
 await page.getByLabel('Research question').fill('Price two BTC puts, compare BTC funding and study NVDA volatility');await page.getByRole('button',{name:'Send'}).click();await page.getByText('Saved research results are displayed.',{exact:true}).waitFor();
 const options=page.locator('.strategy-workbench').first();await options.locator('.workbench-array-row').first().getByLabel('Quantity').fill('3');await options.locator('.workbench-array-row').first().getByLabel('Quantity').dispatchEvent('change');await options.getByText(/Updated result · evidence/).waitFor();
 const forecast=page.getByText('Explore volatility forecast',{exact:true}).locator('..');await forecast.getByLabel('Forecast horizon').selectOption('22');await forecast.getByLabel('Hypothetical reference price').fill('150');await forecast.getByLabel('Hypothetical reference price').dispatchEvent('change');await forecast.getByText(/Saved to conversation/).waitFor();
 const before=memory.list().threads[0],events=before.turns[0].events,position=events.find(e=>e.workbench);assert.equal(position.data.legs[0].quantity,3);assert.equal(position.data.profit_unbounded,false);assert.equal(position.data.loss_unbounded,false);
 const funding=events.find(e=>e.name==='get_funding'),vol=events.find(e=>e.name==='get_volatility');assert.deepEqual(vol.scenario,{kind:'volatility_forecast',horizon:22,price:150});
 await context.close();for(const session of [memory.open(before.id)])await session.settle();memory.close();evidence.close();offline=true;const priorReads=reads;
 evidence=createEvidenceStore({home});memory=createChatMemory({home,evidence,modelCall:async()=>{throw Error('provider disabled')}});
 context=await browser.newContext();page=await context.newPage();page.on('pageerror',e=>errors.push(e.message));await page.goto(url);await page.getByRole('button',{name:before.title,exact:true}).click();
 const restored=page.locator('.strategy-workbench').first();await restored.locator('.workbench-array-row').first().getByLabel('Quantity').waitFor();assert.equal(await restored.locator('.workbench-array-row').first().getByLabel('Quantity').inputValue(),'3');
 const restoredForecast=page.getByText('Explore volatility forecast',{exact:true}).locator('..');assert.equal(await restoredForecast.getByLabel('Forecast horizon').inputValue(),'22');assert.equal(await restoredForecast.getByLabel('Hypothetical reference price').inputValue(),'150');assert.match(await restoredForecast.innerText(),/±8\.86%/);
 assert.match(await page.locator('.funding-card').innerText(),/Bybit deterministic fixture[\s\S]*8 hours|8 hours[\s\S]*Bybit deterministic fixture/);assert.match(await page.locator('.funding-card').innerText(),/observed payments/);
 assert.equal(await page.locator('.options-legs').count(),1);assert.equal(await page.locator('.workbench-original-answer').count(),1);assert.equal(reads,priorReads,'reopening needs no market reads');
 const after=memory.list().threads[0].turns[0].events;assert.deepEqual(after.find(e=>e.evidence_id===funding.evidence_id).data,funding.data);assert.deepEqual(after.find(e=>e.evidence_id===position.evidence_id).data,position.data);assert.match(await page.getByRole('heading',{name:'Volatility · NVDA:US',exact:true}).locator('..').innerText(),/Parameter reproduction: FAILED/);
 const cardChecks=await page.evaluate(()=>{const unavailable=window.researchUI.render({kind:'vlab_volatility',symbol:'NVDA',source:'NYU Stern V-Lab',status:'unavailable',reason:'Sign-in expired',next_step:'Sign in and rerun',sign_in_path:'vlab/sign-in'}),cost=window.researchUI.render({kind:'true_cost',coin:'BTC',side:'long',notional_usd:10000,hold_hours:24,total_usd:null,total_bps:null,fees:{usd:9,taker_fee_bps:4.5},book:{usd:null},funding:{usd:null,basis:'unavailable'},incomplete_reasons:['Funding observations are unavailable'],note:'Modeled'});const monthly=window.researchUI.render({kind:'vlab_volatility',ticker:'NVDA',volatility_pct:30,expected_move_pct:{day:1,month:5},expected_move_horizons:{month:21},reproduction:{status:'reproduced'}});return {unavailable:unavailable.textContent,link:unavailable.querySelector('a')?.getAttribute('href'),cost:cost.textContent,monthly:monthly.textContent}});
 assert.match(cardChecks.monthly,/21 trading days ±5.00%/);assert.match(cardChecks.monthly,/Parameter reproduction: passed/);assert.match(cardChecks.unavailable,/Current volatility unavailable.*Sign-in expired.*Sign in and rerun/);assert.match(cardChecks.link,/vlab\/sign-in$/);assert.match(cardChecks.cost,/Total unavailable: Funding observations are unavailable/);assert.match(cardChecks.cost,/Funding unavailable/);assert.doesNotMatch(cardChecks.cost,/NaN|Funding paid\$0/);
 assert.deepEqual(errors,[]);console.log('three workflows server-only reopen browser: PASS');
}finally{await browser?.close();await new Promise(resolve=>server.close(resolve));memory.close();evidence.close();await rm(home,{recursive:true,force:true})}
