import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { chromium, launchOptions } from './playwright-env.mjs';
import { createFundingComparison } from '../research/funding-comparison.mjs';
const ids=['ev_0000000000000001','ev_0000000000000002'];
const retained=new Map(ids.map((id,i)=>[id,{tool:'get_funding',args:{symbol:'BTC',venue:i?'binance':'bybit'},payload:{kind:'perp_funding',venue:i?'binance':'bybit',symbol:'BTCUSDT',source:'Synthetic direct venue fixture',unit:'decimal per payment',rate_type:'realized',observed_at:1794874753,current:{time:1794873600,rate:i?-.0002:.0003},interval_hours:8,mean_per_payment:i?-.0001:.00015,coverage:{payments:3,partial:false}}}]));
const data=createFundingComparison({evidence:{get:id=>retained.get(id)}}).handler({evidence_ids:ids,venues:['hyperliquid','bybit','binance'],symbol:'BTC',side:'long',notional_usd:10000,hold_hours:24});
const events=[{type:'evidence',name:'compare_funding',data},{type:'evidence_ref',name:'compare_funding',evidence_id:'ev_00000000000000aa'},{type:'answer',text:'Synthetic retained comparison; Hyperliquid is unavailable.'}];
const html=readFileSync(new URL('../../research/ui/local-workspace.html',import.meta.url)),chat=readFileSync(new URL('../../research/ui/chat-workspace.js',import.meta.url)),registry=readFileSync(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url));
let thread=null,requestCount=0;
const server=createServer(async(req,res)=>{
 if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
 if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
 if(req.url==='/mcp-app-host.js')return res.end('');
 if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end(JSON.stringify({threads:thread?[thread]:[],errors:[]}))}
 if(req.url==='/desk-state'){res.setHeader('content-type','application/json');return res.end('{}')}
 if(req.url==='/workspace-events'){res.writeHead(200,{'content-type':'text/event-stream'});res.write(': connected\n\n');req.on('close',()=>res.end());return}
 if(req.url==='/ask'){let body='';for await(const b of req)body+=b;const request=JSON.parse(body);requestCount++;thread={id:request.thread_id,title:'Saved partial funding',turns:[{question:request.question,events:structuredClone(events)}]};res.writeHead(200,{'content-type':'application/x-ndjson'});return res.end(events.map(x=>JSON.stringify(x)).join('\n')+'\n')}
 res.setHeader('content-type','text/html');res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));const browser=await chromium.launch(launchOptions({headless:true}));let context=await browser.newContext({viewport:{width:1280,height:1000}});
try{
 let page=await context.newPage();const errors=[];page.on('pageerror',e=>errors.push(e.message));await page.goto('http://127.0.0.1:'+server.address().port);await page.getByLabel('Research question').fill('Compare retained BTC funding for a hypothetical long');await page.getByRole('button',{name:'Send',exact:true}).click();
 async function check(){const view=page.locator('.shape-view').first();await view.waitFor();assert.equal(await view.getAttribute('data-shape'),'table','missing venues default to a table');for(const venue of ['hyperliquid','bybit','binance'])await view.getByRole('cell',{name:venue,exact:true}).waitFor();const missing=view.getByRole('row').filter({has:page.getByRole('cell',{name:'hyperliquid',exact:true})});assert.match(await missing.innerText(),/Unavailable/);assert.doesNotMatch(await missing.innerText(),/\b0\b/,'missing values are not zero');assert.match(await page.locator('#messages').innerText(),/total cost is unavailable, not zero/);assert.equal(await page.locator('.shape-view').count(),1,'comparison is visible without a second visual request');assert.equal(await page.getByText('Cost simulator',{exact:true}).count(),0);}
 await check();await context.close();context=await browser.newContext({viewport:{width:1280,height:1000}});page=await context.newPage();page.on('pageerror',e=>errors.push(e.message));await page.goto('http://127.0.0.1:'+server.address().port);await page.getByRole('button',{name:'Saved partial funding',exact:true}).click();await check();assert.equal(requestCount,1,'clean-browser reopening does not request another model turn');assert.deepEqual(errors,[]);console.log('Funding comparison browser PASS: missing row, nulls, assumptions, automatic table and clean-context reopen');
}finally{await context.close();await browser.close();await new Promise(r=>server.close(r))}
