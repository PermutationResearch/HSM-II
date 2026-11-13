// Factor grid (owner, 2026-11-12): one small chart per factor, each header with exposure, contribution and the proxy's
// rho and TE against Fama-French; a failed reference is flagged. Fixture server; real client.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium,launchOptions} from './playwright-env.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const dates=Array.from({length:20},(_,i)=>`2026-10-${String(i+1).padStart(2,'0')}`),ser=k=>dates.map((_,i)=>Math.round(Math.sin(i/3+k)*100)/100);
const data={kind:'factor_breakdown',symbol:'NVDA',asset_class:'equity',window_days:90,as_of:'2026-11-12',from:'2026-08-14',days:63,total_return_pct:-27.94,asset_specific_pct:-10.25,variance_share:{factors:0.667,asset_specific:0.333},
  factors:[['market','SPY',0.143,-0.28,0.993,1.6,'pass'],['size','IWM minus SPY',0.6,-3.89,0.8,6.52,'pass'],['value','IWD minus IWF',-2.521,-22.55,0.41,14.2,'fail'],['momentum','MTUM minus SPY',-0.909,9.03,0.817,11.76,'pass']]
    .map(([name,proxy,exposure,contribution_pct,rho,te,status])=>({name,proxy,exposure,contribution_pct,reference_check:{rho,te_annual_pct:te,status}})),
  chart:{dates,cumulative_pct:{market:ser(0),size:ser(1),value:ser(2),momentum:ser(3)}}};
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
  if(req.url==='/ask'){for await(const c of req);res.writeHead(200,{'content-type':'application/x-ndjson'});for(const e of [{type:'evidence',name:'factor_breakdown',data},{type:'answer',text:'Mostly value.'},{type:'done'}])res.write(JSON.stringify(e)+'\n');return res.end()}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
  browser=await chromium.launch(launchOptions({headless:true}));
  const page=await browser.newPage({viewport:{width:1100,height:900}});const errors=[];page.on('pageerror',e=>errors.push(e.message));
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await page.getByLabel('Research question').fill('Break NVDA into factors');await page.getByRole('button',{name:'Send'}).click();
  const cells=page.locator('.factor-cell');await cells.nth(3).waitFor();
  assert.equal(await cells.count(),4,'one small chart per factor');
  assert.match(await cells.nth(0).innerText(),/Market · β 0\.143 · -0\.28%[\s\S]*ρ 0\.993 · TE 1\.6% vs Fama-French/);
  assert.match(await cells.nth(2).innerText(),/ρ 0\.41 · TE 14\.2% vs Fama-French · unverified/);
  assert.equal(await page.locator('.factor-unverified').count(),1,'the failed reference is flagged');
  assert.equal(await cells.nth(0).locator('svg').count()>0,true,'each cell draws its chart');
  assert.match(await page.locator('.card').filter({hasText:'Factor breakdown · NVDA'}).innerText(),/63 trading days to 2026-11-12 · total -27\.94% · asset-specific -10\.25% · factors 67% of variance/);
  assert.deepEqual(errors,[]);
  console.log('factor grid browser: ok');
}finally{await browser?.close();server.close()}
