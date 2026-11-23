import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const js=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const address='ARwi1S4DaiTG5DX7S4M4ZsrXqpMD1MrTmbu9ue2tpmEq';
const data={kind:'meteora_pool',source:'Meteora DLMM Data API',observed_at:1700000000,pool:{address,name:'USDC-USDT',token_x:{symbol:'USDC'},token_y:{symbol:'USDT'},current_price:1.01,tvl:500,volume_24h:null,dynamic_fee_pct:0.02},note:'Provider-indexed snapshot, not an executable quote.'};
const event={type:'evidence',name:'get_meteora_dlmm_pool',data};
const server=createServer(async(req,res)=>{
 if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(js)}
 if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end(JSON.stringify({threads:[{id:'49e85248-1950-46f7-8f2f-6603bdbe129f',title:'Saved Meteora pool',turns:[{question:'Saved Meteora pool',events:[event,{type:'answer',text:'Pool snapshot.'}]}]}],errors:[]}))}
 if(req.url==='/ask'){for await(const _ of req){}res.writeHead(200,{'content-type':'application/x-ndjson'});return res.end([event,{type:'answer',text:'Pool snapshot.'},{type:'done'}].map(e=>JSON.stringify(e)).join('\n')+'\n')}
 res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));let browser;
try{
 browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
 const page=await browser.newPage({viewport:{width:390,height:844}});await page.goto(`http://127.0.0.1:${server.address().port}/`);
 await page.getByLabel('Research question').fill('Show the pool');await page.getByRole('button',{name:'Send'}).click();
 const card=page.getByRole('article').filter({has:page.getByRole('heading',{name:'Meteora DLMM pool'})});await card.waitFor({timeout:3000});
 assert.match(await card.innerText(),/USDC-USDT/);assert.match(await card.innerText(),/Meteora DLMM Data API/);assert.match(await card.innerText(),/24h volume\s*—/);assert.match(await card.innerText(),/not an executable quote/);assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),'long address fits on mobile');
 const fresh=await browser.newContext();const restored=await fresh.newPage();await restored.goto(`http://127.0.0.1:${server.address().port}/`);await restored.getByRole('button',{name:'Saved Meteora pool'}).click();assert.equal(await restored.getByRole('heading',{name:'Meteora DLMM pool'}).count(),1,'saved evidence reopens as a pool view');await fresh.close();
 console.log('Meteora chat: attributed snapshot, missing fields, mobile and restoration passed');
}finally{await browser?.close();await new Promise(resolve=>server.close(resolve))}
