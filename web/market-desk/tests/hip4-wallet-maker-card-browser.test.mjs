import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium,launchOptions} from './playwright-env.mjs';

const [html,script,registry]=await Promise.all([
  readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8'),
  readFile(process.env.RESEARCH_CHAT_SCRIPT || new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8'),
  readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8'),
]);
const data={schema:'hip4-wallet-maker/v1',baseline:{settled_pnl:-30.905222,fills:52,fees:.592,withheld_quotes:0},wallet_aware:{settled_pnl:-29.866656,fills:39,fees:.457,withheld_quotes:454},coverage:{joined_trades:1195,book_observations:14900,book_gaps_over_15s:25},assumptions:{data_latency_ms:1000,order_latency_ms:1000,signal_ttl_ms:30000,fee_bps:10,fill_fraction:1},provenance:{coin:'#106090'},note:'Modeled paper outcomes, not observed fills. Recorded book gaps are not filled.'};
const server=createServer(async(req,res)=>{
 if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(script)}
 if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
 if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
 if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
 if(req.url==='/desk-state'){res.setHeader('content-type','application/json');return res.end('{}')}
 if(req.url==='/ask'){
  for await(const _ of req){};
  const events=[{type:'tool_progress',id:'maker',tool:'research_hip4_wallet_maker',label:'Replaying wallet-aware maker',status:'running'},{type:'tool_progress',id:'maker',label:'Replaying wallet-aware maker',status:'completed'},{type:'evidence',name:'research_hip4_wallet_maker',data},{type:'answer',text:'A matched modeled comparison.'},{type:'done'}];
  res.writeHead(200,{'content-type':'application/x-ndjson'});return res.end(events.map(x=>JSON.stringify(x)).join('\n')+'\n')
 }
 res.setHeader('content-type','text/html');return res.end(html)
});
await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));let browser;
try{
 browser=await chromium.launch(launchOptions({headless:true}));const page=await browser.newPage({viewport:{width:1200,height:900}});page.setDefaultTimeout(6000);
 await page.goto(`http://127.0.0.1:${server.address().port}/`);await page.getByLabel('Research question').fill('Compare the maker replay');await page.getByRole('button',{name:'Send',exact:true}).click();
 const card=page.locator('#messages .evidence-card').filter({has:page.getByRole('heading',{name:'Wallet-aware maker replay'})});await card.waitFor({state:'visible'});
 const rows=card.locator('tr');assert.match(await rows.nth(1).innerText(),/Settled P&L\s+-30\.91\s+-29\.87/);assert.match(await rows.nth(2).innerText(),/Fills\s+52\s+39/);
 assert.match(await card.innerText(),/1,195 trades joined.*25 gaps over 15 s/);assert.match(await card.innerText(),/Data latency: 1,000 ms/);assert.match(await card.innerText(),/Modeled paper outcomes, not observed fills/);
 console.log('Wallet maker card renders real-shaped comparison, assumptions and limitations inline');
}finally{await browser?.close();await new Promise(resolve=>server.close(resolve))}
