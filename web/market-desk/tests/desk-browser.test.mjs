// The desk in the chat: the header line (watches, alerts, jobs, ideas) and what clicking it does, the ⌘K launcher,
// and the cards for watches, ideas, the pulse, source health, run_code receipts and pins. Fixture server; real client.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const T=1794136000,ev=(name,data)=>({type:'evidence',name,data});
let deskState={kind:'desk_state',active_watches:2,unseen_alerts:1,jobs_running:0,open_ideas:3,latest_alert:{message:'ETH funding > 0: 0.1095 (> 0)',at:T}};
const launcherQueries=[];
const events=[
  ev('watch_status',{kind:'watch_status',watch:{id:'w1',name:'BTC above 80K',kind:'price',condition:{op:'>',value:80000},alerts:1},samples:[{at:T-600,value:79000,state:false},{at:T-300,value:80500,state:true},{at:T,value:null,state:null,error:'Coinbase returned HTTP 503'}],gaps:[{at:T-300,missed_minutes:40}],note:'Every check is kept.'}),
  ev('propose_ideas',{kind:'idea_candidates',ideas:[{title:'AERO funding: Hyperliquid 10.9% vs Binance -63.0% a year',thesis:'A delta-neutral pair would collect about 73.9% a year if the gap held.',test:{tool:'get_funding'},invalidation:'The gap closes within days.'}],errors:[{scanner:'divergence',error:'Kalshi rate limit reached'}],note:'Candidates, not recommendations.'}),
  ev('market_pulse',{kind:'market_pulse',majors:[{coin:'BTC',mark:75918,change_24h_pct:-0.05,funding_annualized:0.1095,open_interest_usd:3201053648}],funding:{markets:18,positive_share:0.889,mean_annualized:0.12},prediction:[{title:'Fed decision in December',lead:'Cut',price:0.62,volume_24h:2.5e6}],desk:{active_watches:2,unseen_alerts:1,open_ideas:3},errors:[],note:'Live snapshot.'}),
  ev('source_health',{kind:'source_health',summary:{ok:19,slow:0,failed:1},sources:[{source:'desk_collector',status:'failed',ms:12,error:'The desk collector at 127.0.0.1:8123 is not answering (ECONNREFUSED)',last_ok_at:T-3600},{source:'coinbase',status:'ok',ms:140}],note:'One read per source.'}),
  ev('run_code',{kind:'code_run',ok:true,result:{corr:0.9417,n:59},logs:['n 59'],receipts:[{n:1,tool:'get_series',args:{asset:'BTC',days:60},ok:true,bytes:6886,digest:'price_series · rows: 60',evidence_id:'ev_0123456789abcdef'},{n:2,tool:'create_watch',args:{},ok:false,error:'not a read-only research tool'}],elapsed_ms:209,note:'Check the receipts.'}),
  ev('pin_evidence',{kind:'pin',pin:{id:'p1',title:'BTC funding baseline',tool:'get_funding',ran_at:'2026-11-07T10:00:00.000Z',sha256:'ab'.repeat(32),bytes:11087},note:'Frozen as returned.'}),
  {type:'answer',text:'Desk reviewed.'},{type:'done'}];
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
  if(req.url==='/desk-state'){res.setHeader('content-type','application/json');return res.end(JSON.stringify(deskState))}
  if(req.url.startsWith('/launcher?')){const q=new URL(req.url,'http://x').searchParams.get('q');launcherQueries.push(q);res.setHeader('content-type','application/json');return res.end(JSON.stringify({results:q?[{type:'tool',id:'get_funding',title:'get funding',detail:'Read perpetual funding.',action:{ask:'Use get_funding: '}},{type:'dashboard',id:'Macro',title:'Macro',detail:'3 cards',action:{}}]:[]}))}
  if(req.url==='/ask'){for await(const _ of req){}deskState={...deskState,unseen_alerts:0};res.writeHead(200,{'content-type':'application/x-ndjson'});return res.end(events.map(e=>JSON.stringify(e)).join('\n')+'\n')}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
  browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  for(const width of [1100,390]){
    deskState={...deskState,unseen_alerts:1};
    const page=await browser.newPage({viewport:{width,height:2200}});page.setDefaultTimeout(8000);await page.goto(`http://127.0.0.1:${server.address().port}/`);
    const line=page.locator('#desk-state');
    await line.waitFor();
    assert.equal(await line.textContent(),'2 watches · 1 alert · 3 ideas');
    assert.ok(await line.evaluate(e=>e.classList.contains('has-alerts')));
    await line.click();
    assert.equal(await page.getByLabel('Research question').inputValue(),'Show my unseen alerts and what triggered them','clicking fills the question, it does not send it');
    // ⌘K: search, arrow to the second hit, Enter fills the composer.
    await page.getByLabel('Research question').fill('');
    await page.keyboard.press(process.platform==='darwin'?'Meta+k':'Control+k');
    const search=page.getByRole('searchbox',{name:'Search the desk'});
    await search.fill('fund');
    await page.locator('.launcher-item').first().waitFor();
    assert.equal(await page.locator('.launcher-item').count(),2);
    await search.press('Enter');
    assert.equal(await page.getByLabel('Research question').inputValue(),'Use get_funding: ');
    assert.equal(await page.locator('.launcher').count(),0,'the launcher closes after choosing');
    await page.keyboard.press(process.platform==='darwin'?'Meta+k':'Control+k');await search.fill('macro');await page.locator('.launcher-item').nth(1).waitFor();await search.press('ArrowDown');await search.press('Enter');
    assert.equal(await page.getByLabel('Research question').inputValue(),'Show the dashboard "Macro"');
    await page.keyboard.press(process.platform==='darwin'?'Meta+k':'Control+k');await search.press('Escape');assert.equal(await page.locator('.launcher').count(),0,'Escape closes it');
    await page.getByLabel('Research question').fill('Review my desk');await page.getByRole('button',{name:'Send'}).click();
    await page.getByText('Desk reviewed.').waitFor();
    await page.waitForFunction(()=>document.querySelector('#desk-state')?.textContent==='2 watches · 3 ideas');
    await page.evaluate(()=>document.querySelectorAll('details.work-row').forEach(d=>{d.open=true}));
    const byTitle=t=>page.locator('.card').filter({has:page.getByRole('heading',{name:t})});
    assert.match(await byTitle('BTC above 80K · record').innerText(),/3 checks · 1 failed · 1 gap while the workspace was down[\s\S]*Last error: Coinbase returned HTTP 503/);
    assert.match(await page.locator('body').innerText(),/2 samples · condition > 80000 · 1 alert/,'the samples are a chart');
    assert.match(await byTitle('Ideas to look at').innerText(),/not recommendations[\s\S]*AERO funding[\s\S]*Test: get_funding · Wrong if: The gap closes within days\.[\s\S]*divergence: Kalshi rate limit reached/);
    assert.match(await byTitle('Market pulse').innerText(),/BTC\s+75,918\s+-0\.05%\s+10\.95%\s+\$3\.20B[\s\S]*88\.90% of 18 large perps/);
    const health=byTitle('Source health');
    assert.match(await health.locator('.book-top').innerText(),/19 ok · 0 slow · 1 failed/);
    assert.match(await health.innerText(),/desk collector\s+failed[\s\S]*ECONNREFUSED/);
    const code=page.locator('.code-run').filter({hasText:'Ran code'}).first();await code.locator('summary').first().click();
    assert.equal(await code.locator('.code-run-calls li.failed').count(),1,'the refused call is marked');
    assert.match(await code.locator('.code-run-calls').innerText(),/get_series[\s\S]*price_series · rows: 60/,'each tapped call shows what it returned');
    assert.equal(await code.locator('.code-run-calls li').first().getAttribute('title'),'Evidence ev_0123456789abcdef','its handle stays on the row');
    assert.match(await code.locator('.code-run-output').innerText(),/corr\s+0\.9417/,'the output reads as rows, not JSON');
    assert.match(await byTitle('Pinned · BTC funding baseline').innerText(),/get_funding from 2026-11-07 10:00 · 11\.1K bytes · SHA-256 abababababab…/);
    const overflow=await page.evaluate(()=>document.documentElement.scrollWidth-document.documentElement.clientWidth);
    assert.ok(overflow<=0,`no horizontal scroll at ${width}px (overflow ${overflow})`);
    await page.close();
  }
  console.log('desk browser: ok');
}finally{await browser?.close();server.close()}
