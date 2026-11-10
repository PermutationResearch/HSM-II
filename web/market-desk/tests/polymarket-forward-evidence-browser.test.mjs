import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const js=await readFile(process.env.RESEARCH_CHAT_SCRIPT||new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const group={observations:1,eligible:1,mean_change:.2,positive:1,pending:0,excluded_gap_or_missing:0,no_exit:0};
const result={schema:'polymarket-watch-forward/v1',watch:{id:'watch-1',name:'BTC outcome'},horizon_seconds:600,evaluated_at:2601,source_sha256:'a'.repeat(64),coverage:{samples:2,truncated:false},firing:group,not_firing:{...group,eligible:0,mean_change:null},note:'Recorded midpoints, not fills.'};
const requests=[];
const server=createServer(async(req,res)=>{
 if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(js)}
 if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
 if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
 if(req.url==='/ask'){for await(const _ of req){}res.setHeader('content-type','application/x-ndjson');return res.end(JSON.stringify({type:'evidence',name:'review_polymarket_watch',data:result})+'\n{"type":"done"}\n')}
 if(req.url==='/polymarket-watch-outcomes'){let body='';for await(const chunk of req)body+=chunk;const request=JSON.parse(body);requests.push(request);res.setHeader('content-type','application/json');return res.end(JSON.stringify({...result,observations:request.offset?[{observed_at:1301,midpoint:.6,firing:true,status:'pending',target_at:1901}]:[{observed_at:1001,midpoint:.5,firing:true,status:'eligible',exit_at:1601,exit_midpoint:.7,change:.2}],next_offset:request.offset?null:1}))}
 res.setHeader('content-type','text/html');res.end(html);
});
await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));let browser;
try{
 browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});const page=await browser.newPage({viewport:{width:390,height:844}});await page.goto(`http://127.0.0.1:${server.address().port}/`);
 await page.getByLabel('Research question').fill('Review my watch');await page.getByRole('button',{name:'Send'}).click();
 await page.getByRole('button',{name:'Inspect observations'}).click();await page.getByText('Eligible',{exact:true}).waitFor();
 await page.getByRole('button',{name:'Load more observations'}).click();await page.getByText('Pending',{exact:true}).last().waitFor();
 assert.deepEqual(requests.map(({id,horizon_seconds,evaluated_at,offset,expected_source_sha256})=>({id,horizon_seconds,evaluated_at,offset,expected_source_sha256})),[{id:'watch-1',horizon_seconds:600,evaluated_at:2601,offset:0,expected_source_sha256:'a'.repeat(64)},{id:'watch-1',horizon_seconds:600,evaluated_at:2601,offset:1,expected_source_sha256:'a'.repeat(64)}]);
 assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),'the evidence fits the mobile page');
}finally{await browser?.close();await new Promise(resolve=>server.close(resolve));}
