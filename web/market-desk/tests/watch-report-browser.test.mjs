// Watch report card in the chat (2026-11-11): a desk-note layout with a headline score, notes, tiles and one row per
// item with a marked intraday line. Built through the real resolver from a fake evidence store, drawn by the real
// client at desktop and phone width: every row keeps its line, the high and low are labelled, nothing scrolls sideways.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';
import {resolveWatch} from '../../research/core/json-runtime/watch-report.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const T0=1794400200,COINS=[['BTC','Bitcoin',73800],['ETH','Ether',2050],['SOL','Solana',152],['HYPE','Hyperliquid',38.4],['XRP','XRP',2.31]];
const store={ev_00000000000000aa:{tool:'get_macro_board',payload:{quotes:[{name:'Nasdaq',price:25065.88,change_pct:-0.74},{name:'S&P 500',price:7520.93,change_pct:-0.38}],hit:0.8}}};
COINS.forEach(([sym,,base],i)=>{const candles=Array.from({length:78},(_,k)=>({time:T0+k*300,close:base*(1+Math.sin(k/9+i)*0.03+(k===40?0.06:0))}));store[`ev_00000000000000b${i}`]={tool:'get_hyperliquid_candles',payload:{coin:sym,candles,last_close:candles.at(-1).close,change_pct:(candles.at(-1).close/base-1)*100,funding_pct:0.0125*(i-2)}}});
const ref=(id,path,format)=>({evidence_id:id,path,...(format?{format}:{})});
const report=resolveWatch({title:'Crypto watch · this session',subtitle:'Hyperliquid perpetuals, five-minute closes',score:{label:'win rate',detail:'rules that held',value:ref('ev_00000000000000aa','hit','ratio')},
  notes:[{label:'Reflection',text:'A soft Nasdaq tape weighed on the majors.'},{label:'Next',text:'Watch whether the morning low holds into the close.'}],
  tiles:[{label:'Nasdaq',value:ref('ev_00000000000000aa','quotes.0.price'),change:ref('ev_00000000000000aa','quotes.0.change_pct','pct')},{label:'S&P 500',value:ref('ev_00000000000000aa','quotes.1.price'),change:ref('ev_00000000000000aa','quotes.1.change_pct','pct')}],
  rows:COINS.map(([sym,name],i)=>({label:sym,sublabel:name,status:i===1?'miss':'hit',value:ref(`ev_00000000000000b${i}`,'last_close','usd'),change:ref(`ev_00000000000000b${i}`,'change_pct','pct'),facts:[{label:'Funding',value:ref(`ev_00000000000000b${i}`,'funding_pct','pct')}],series:{evidence_id:`ev_00000000000000b${i}`,path:'candles',relative:true},threshold:{value:ref(`ev_00000000000000b${i}`,'candles.0.close'),label:'Open'}})),
  footnote:'Mechanical selections from public data, not recommendations.'},id=>store[id]);
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
  if(req.url==='/ask'){for await(const c of req);res.writeHead(200,{'content-type':'application/x-ndjson'});for(const e of [{type:'evidence',name:'present_watch',data:report},{type:'answer',text:'Here is the watch.'},{type:'done'}])res.write(JSON.stringify(e)+'\n');return res.end()}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
  browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  for(const width of [1100,390]){
    const page=await browser.newPage({viewport:{width,height:1200}});page.setDefaultTimeout(8000);const errors=[];page.on('pageerror',e=>errors.push(e.message));
    await page.goto(`http://127.0.0.1:${server.address().port}/`);
    await page.getByLabel('Research question').fill('watch the majors');await page.getByRole('button',{name:'Send'}).click();
    const card=page.locator('.watch-report');await card.waitFor();
    assert.equal(await card.locator('.watch-row').count(),5,'one row per item');
    assert.equal(await card.locator('.watch-row svg.watch-chart').count(),5,'every row keeps its line');
    assert.equal(await card.locator('.watch-mark-label').count(),10,'a high and a low on each line');
    assert.equal(await card.locator('.watch-big').textContent(),'80%','a hit rate fraction reads as percent');
    assert.equal(await card.locator('.watch-tile').count(),2);
    assert.equal(await card.locator('.watch-status.miss').count(),1);
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth>window.innerWidth+1),false,`no sideways scroll at ${width}`);
    if(process.env.WATCH_SHOT)await card.screenshot({path:`${process.env.WATCH_SHOT}-${width}.png`});
    assert.deepEqual(errors,[]);
    await page.close();
  }
  console.log('watch report browser: ok');
}finally{await browser?.close();server.close()}
