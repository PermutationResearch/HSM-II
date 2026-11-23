// The chat sends what it shows with the next question: saved cards with their ids, other cards with the evidence
// handle the agent reported for them, in order. Fixture server records each /ask body; real client.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const bodies=[];
const first=[{type:'evidence',name:'get_funding',data:{kind:'perp_funding',venue:'hyperliquid',symbol:'BTC',history:[],current:{time:1794136000,rate:0.0000125},predicted:[],note:'n'}},{type:'evidence_ref',name:'get_funding',evidence_id:'ev_0123456789abcdef'},
  {type:'evidence',name:'create_card',data:{kind:'research_card',card:{id:'card-7',version:1,title:'BTC price',source:'crypto_price',source_label:'Coin Metrics',view:'line',refresh:{policy:'frozen'},dashboard:'Morning',status:'frozen',observed_at:1794136000},visual:null,book:null}},
  {type:'answer',text:'Here they are.'},{type:'done'}];
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
  if(req.url==='/ask'){let body='';for await(const c of req)body+=c;bodies.push(JSON.parse(body));res.writeHead(200,{'content-type':'application/x-ndjson'});return res.end((bodies.length===1?first:[{type:'answer',text:'Done again.'},{type:'done'}]).map(e=>JSON.stringify(e)).join('\n')+'\n')}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
  browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  const page=await browser.newPage({viewport:{width:1000,height:1400}});page.setDefaultTimeout(8000);await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await page.getByLabel('Research question').fill('Show BTC funding and save a price card');await page.getByRole('button',{name:'Send'}).click();
  await page.getByText('Here they are.').waitFor();
  assert.equal(bodies[0].ui_state,null,'nothing on screen before the first answer');
  await page.getByLabel('Research question').fill('remove the second one');await page.getByRole('button',{name:'Send'}).click();
  await page.getByText('Done again.').waitFor();
  const items=bodies[1].ui_state.items;
  assert.deepEqual(items.map(i=>[i.kind,i.tool,i.card_id,i.evidence_id,i.turn]),[['perp_funding','get_funding',null,'ev_0123456789abcdef',1],['research_card','create_card','card-7',null,1]]);
  assert.equal(items[1].title,'BTC price');
  assert.equal(items[1].dashboard,'Morning');
  assert.equal(await page.locator('text=evidence_ref').count(),0,'the reference is bookkeeping, not a card');
  console.log('ui-state browser: ok');
}finally{await browser?.close();server.close()}
