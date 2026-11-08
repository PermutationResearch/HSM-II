// Flow cards in the real client: flow_state (taker split, metrics, CVD chart, value area, footprint or its absence,
// firing presets), flow_screen (crossings with each trigger's record) and trigger_reputation, at desktop and phone
// width with no sideways scroll. Fixture server; real client and registry.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const server=createServer((req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
const T=1794158400;
const state={kind:'flow_state',symbol:'BTCUSDT',interval:'5m',source:'pinechart_core',engine:'e'.repeat(64),observed_at:T+300,
  metrics:{time:T,close:75747.3,delta:213596.97,delta_z:3.42,delta_share:0.31,volume:1057860,volume_z:0.056,trades:2986,price_change_24:-0.004,cvd_share_24:-0.18},
  triggers:[{name:'delta_surge_buy',label:'taker-buy surge',fires:true,crossing:true,value:3.42,direction:1,key:'flow-v1:delta_surge_buy:5m'},{name:'value_area_break_up',label:'close above the value area',fires:false,crossing:false,value:-0.004,direction:1,key:'k'}],
  profile:{step:10,poc_price:76035,value_area_low_price:75900,value_area_high_price:76090,buy_share:0.45,exact:true},
  footprint:{time:T,row_size:2.5,rows:24,poc_price:75718.75,buy_imbalances:5,sell_imbalances:12,stacked_buy:[],stacked_sell:[{from:75745,to:75760}]},
  rows:Array.from({length:48},(_,i)=>({time:T-(47-i)*300,close:75700+i,delta:1000*Math.sin(i),cvd:5000*Math.sin(i/6),volume:1e6,trades:2000})),note:'Computed by Pinechart.'};
const fallback={...state,source:'binance_klines',profile:{...state.profile,exact:false},footprint:{available:false,reason:'no Pinechart core (not asked); start it with npm run core'},triggers:state.triggers.map(t=>({...t,fires:false,crossing:false}))};
const screen={kind:'flow_screen',mode:'recent',interval:'5m',hours:2,running:true,last_run:{bar_time:T,screened:250,ok:250,failed:0,crossings:2},
  crossings:[{symbol:'FETUSDT',name:'delta_surge_sell',label:'taker-sell surge',value:-9.136,direction:-1,bar_time:T,price:0.4321,reputation:{graded:30,hit:18,hit_rate:0.6,base_rate:0.42}},{symbol:'1000CATUSDT',name:'value_area_break_up',label:'close above the value area',value:0.0077,direction:1,bar_time:T,price:0.00612,reputation:{graded:0,pending:1}}],note:'Crossings.'};
const rep={kind:'trigger_reputation',triggers:[{trigger:'flow-v1:delta_surge_sell:5m',graded:30,hit:18,hit_rate:0.6,interval_95:[0.42,0.75],base_rate:0.42,lift:1.43,pending:3},{trigger:'watch:price:>',graded:0,hit:0,hit_rate:null,interval_95:null,base_rate:null,lift:null,pending:1}],note:'Graded after the horizon.'};
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
  browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  for(const width of [1100,390]){
    const page=await browser.newPage({viewport:{width,height:900}});page.setDefaultTimeout(8000);const errors=[];page.on('pageerror',e=>errors.push(e.message));
    await page.goto(`http://127.0.0.1:${server.address().port}/`);
    const r=await page.evaluate(async({state,fallback,screen,rep})=>{
      const host=document.createElement('div');host.style.maxWidth='100%';document.body.append(host);
      const out={};
      const nodes=Object.entries({state,fallback,screen,rep}).map(([k,p])=>{const node=researchUI.render(p);host.append(node);return [k,node]});
      await new Promise(r=>setTimeout(r,600));
      for(const [k,node] of nodes)out[k]={title:node.querySelector('h3')?.textContent,text:node.textContent,visual:node.querySelectorAll('svg path, svg polyline, svg line').length>0};
      out.overflow=document.documentElement.scrollWidth>window.innerWidth+1;
      return out;
    },{state,fallback,screen,rep});
    assert.deepEqual(errors,[],`no page errors at ${width}`);
    assert.equal(r.state.title,'BTCUSDT order flow · 5m');
    assert.match(r.state.text,/Pinechart core/);
    assert.match(r.state.text,/Taker buys/);
    assert.match(r.state.text,/Value area 75,900–76,090 · POC 76,035 · from footprint/);
    assert.match(r.state.text,/5 buy and 12 sell imbalances · stacked sells 75,745–75,760/);
    assert.match(r.state.text,/Firing: taker-buy surge \(new this bar\)/);
    assert.ok(r.state.visual,`the CVD chart renders at ${width}`);
    assert.match(r.fallback.text,/Binance klines/);
    assert.match(r.fallback.text,/No footprint: no Pinechart core/);
    assert.match(r.fallback.text,/spread over bar ranges/);
    assert.match(r.fallback.text,/No flow-v1 preset fires on the last bar/);
    assert.equal(r.screen.title,'Flow screener · last 2 h');
    assert.match(r.screen.text,/250 of 250 pairs read · 2 crossings/);
    assert.match(r.screen.text,/FET · .*taker-sell surge.*18\/30 · 60% vs 42%/);
    assert.match(r.screen.text,/1000CAT · .*not graded yet/);
    assert.equal(r.rep.title,'Trigger records');
    assert.match(r.rep.text,/flow-v1:delta_surge_sell:5m.*30.*60%.*42%–75%/);
    assert.equal(r.overflow,false,`no sideways scroll at ${width}`);
    await page.close();
  }
  console.log('flow cards: ok');
}finally{await browser?.close();server.close()}
