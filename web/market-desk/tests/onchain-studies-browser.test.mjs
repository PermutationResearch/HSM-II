// On-chain, equities and series studies in the chat: protocol, transfers, holders, swaps, activity, a Solana token,
// earnings, THELMA, base rates, a rule search, a backtest chart, regimes, correlation and hypotheses. Fixture server;
// real client and registry.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const T=1794135000,D=86400,ev=(name,data)=>({type:'evidence',name,data}),A='0x8366a39cc670b4001a1121b8f6a443a643e40951';
const stat=(n,h,m,extra={})=>({n,hit_rate:h,mean_pct:m,...extra});
const events=[
  ev('protocol_state',{kind:'protocol_state',name:'Aave V3',category:'Lending',tvl:15.8e9,borrowed:11.2e9,change_1d_pct:-0.35,change_7d_pct:2.1,market_cap:0,chains:[{chain:'Ethereum',tvl:13.2e9},{chain:'Base',tvl:5.2e8}],fees:{h24:1171849,d7:9905608,d30:38738802},revenue:null,fees_scope:'the aave family',note:'DefiLlama figures.'}),
  ev('chain_transfers',{kind:'chain_transfers',token:'0xd0601ce157db5bdc3162bbac2a2c8af5320d9eec',symbol:'NVDA',hours:1,count:1204,volume:1762.97,minted:0,burned:0,unique_senders:224,unique_receivers:230,largest:[{block:109170220,from:A,to:'0x'+'22'.repeat(20),amount:120.5}],recent:[],note:'Movement, not trades.'}),
  ev('token_holders',{kind:'token_holders',token:'0xd0601ce157db5bdc3162bbac2a2c8af5320d9eec',symbol:'NVDA',total_supply:93815.35,addresses_seen:1603,checked:60,holders:[{address:A,balance:23916.24,share:0.2549}],top_share:0.4469,note:'Not a full holder list.'}),
  ev('chain_swaps',{kind:'chain_swaps',filter:'NVDA',rows:[{time:T,side:'buy',symbol:'NVDA',usd:12.5,price_usd:187.76},{time:T-5,side:'sell',symbol:'NVDA',usd:4.5,price_usd:187.7}],buy_usd:12.5,sell_usd:4.5,wallets:2,note:'Estimates.'}),
  ev('onchain_metrics',{kind:'onchain_metrics',asset:'btc',metrics:{AdrActCnt:'active addresses',TxCnt:'transactions'},summary:{AdrActCnt:{latest:612493,mean_7d:668610,change_pct:5.75},TxCnt:{latest:608678,mean_7d:535633,change_pct:-25.2}},rows:[],note:'Community data.'}),
  ev('solana_token',{kind:'solana_token',mint:'JUPyiwrYJFskUPiHa7hkeR8VUtAeFoSYbKedZNsDvCN',supply:6861485697.5,decimals:6,mint_authority:null,freeze_authority:null,largest_accounts:null,top10_share:null,largest_error:'the public Solana RPC rate-limited getTokenLargestAccounts',market:{pairs:[{base:'JUP',quote:'SOL',dex:'orca',price_usd:0.2393,liquidity_usd:651850,volume_24h:838779}],total_pairs:30},note:'Provider figures.'}),
  ev('earnings_calendar',{kind:'earnings_calendar',from:'2026-11-09',to:'2026-11-12',total:987,reports:[{date:'2026-11-09',symbol:'KKR',name:'KKR & Co. Inc.',time:'before open',eps_forecast:1.41,last_year_eps:1.18}],note:'Nasdaq dates.'}),
  ev('get_thelma_panel',{kind:'thelma_panel',symbol:'NVDA',as_of:'2026-09-28',age_days:41,targets:[{symbol:'NVDA',bucket:'Semis & AI Hardware',expected_return_pct:5.64,verdict:'study',sizing_verdict:'No Trade',company_score:75.61,sector_score:36.99,evidence_score:100,constraints:['valuation_support_weak','flow_headwind']}],note:'41 days old.'}),
  ev('get_thelma_panel',{kind:'thelma_panel',as_of:'2026-11-13',age_days:1,universe:64,source:'THELMA',targets:[{symbol:'AAPL',expected_return_pct:21.41},{symbol:'GME',expected_return_pct:-8.47}],note:'Model estimates, not measured returns.'}),
  ev('series_label_stats',{kind:'series_label_stats',symbol:'BTC-USD',rows:1500,from:T-1500*D,to:T,horizon:5,threshold_pct:0,direction:'up',all:stat(1495,0.5184,0.602),train:stat(1050,0.55,0.9),holdout:stat(445,0.4494,-0.34),note:'Base rate.'}),
  ev('series_rule_search',{kind:'series_rule_search',symbol:'BTC-USD',horizon:5,trials:106,base:{holdout:{hit_rate:0.4494}},rules:[{text:'dist_ma_50 <= -7.115 and drawdown_60 <= -17.482',train:{lift:1.48},holdout:{lift:1.025,n:102}},{text:'ret_5 <= -5.204 and dist_ma_20 <= -4.97',train:{lift:1.467},holdout:{lift:0.933,n:31}}],note:'106 rules tried.'}),
  ev('series_backtest',{kind:'series_backtest',symbol:'BTC-USD',text:'rsi_14 <= 30',side:'long',hold:10,fee_bps:10,trades:34,win_rate:0.5294,total_return_pct:2.91,cagr_pct:0.7,max_drawdown_pct:-30.95,exposure:0.23,buy_hold_return_pct:292.39,buy_hold_cagr_pct:39.4,curve:[{time:T-1500*D,equity:1},{time:T-700*D,equity:0.8},{time:T,equity:1.029}],recent_trades:[],note:'Paper only.'}),
  ev('series_regimes',{kind:'series_regimes',symbol:'SPY',horizon:5,current:'downtrend, high vol',regimes:[{name:'uptrend, low vol',share:0.443,hit_rate:0.5839,mean_pct:0.217}],note:'Descriptive.'}),
  ev('correlation_study',{kind:'correlation_study',a:{symbol:'BTC-USD',source:'Coinbase'},b:{symbol:'SPY',source:'Yahoo'},window:60,shared_points:499,correlation:0.429,beta:1.08,rolling:[{time:T-2*D,corr:0.5},{time:T-D,corr:0.52},{time:T,corr:0.534}],lead_lag:[{lag:-1,corr:-0.01},{lag:0,corr:0.429},{lag:1,corr:-0.092}],note:'Not causation.'}),
  ev('freeze_hypothesis',{kind:'hypothesis',id:'h1',statement:'BTC rises over 10 days after RSI falls under 30',series_id:'crypto:coinbase:BTC-USD:1d',rule:'rsi_14 <= 30',in_sample:{train:stat(78,0.5897,3.599,{lift:1.037}),holdout:stat(57,0.5263,-0.777,{lift:1.164})},note:'Frozen as written.'}),
  ev('grade_hypothesis',{kind:'hypothesis_grade',id:'h1',statement:'BTC rises over 10 days after RSI falls under 30',series_id:'crypto:coinbase:BTC-USD:1d',rule:'rsi_14 <= 30',status:'pending',out_of_sample:{bars:0,fires:0,hit_rate:null,base_rate:null,z:null},note:'After the freeze only.'}),
  {type:'answer',text:'Done.'},{type:'done'}];
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
  if(req.url==='/ask'){for await(const _ of req){}res.writeHead(200,{'content-type':'application/x-ndjson'});return res.end(events.map(e=>JSON.stringify(e)).join('\n')+'\n')}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
  browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  for(const width of [1100,390]){
    const page=await browser.newPage({viewport:{width,height:3000}});page.setDefaultTimeout(8000);await page.goto(`http://127.0.0.1:${server.address().port}/`);
    await page.getByLabel('Research question').fill('Everything on-chain');await page.getByRole('button',{name:'Send'}).click();
    await page.getByText('Done.',{exact:true}).waitFor();
    await page.evaluate(()=>document.querySelectorAll('details.work-row').forEach(d=>{d.open=true}));
    const byTitle=t=>page.locator('.card').filter({has:page.getByRole('heading',{name:t})});
    assert.match(await byTitle('Aave V3 · Lending').innerText(),/TVL \$15\.80B · borrowed \$11\.20B · -0\.35% 1 d · \+2\.10% 7 d[\s\S]*Fees\s+\$1\.17M\s+\$9\.91M\s+\$38\.74M[\s\S]*Fees cover the aave family/);
    assert.doesNotMatch(await byTitle('Aave V3 · Lending').innerText(),/market cap/,'a zero market cap is not shown');
    assert.match(await byTitle('NVDA transfers · last 1 h').innerText(),/1\.2K transfers · 1\.8K NVDA moved · 224 senders[\s\S]*0x8366…0951/);
    assert.match(await byTitle('NVDA largest holders seen').innerText(),/60 of 1\.6K receiving addresses checked · top 10 hold 44\.69%[\s\S]*25\.49%/);
    assert.match(await byTitle('Robinhood Chain swaps · NVDA').locator('.flow-split').innerText(),/Buys \$12\.5[\s\S]*Sells \$4\.5/);
    assert.match(await byTitle('BTC on-chain activity').innerText(),/transactions\s+608\.7K\s+535\.6K\s+-25\.20%/);
    const sol=byTitle(/Solana token JUPyiw/);
    assert.match(await sol.innerText(),/mint authority renounced · freeze authority none[\s\S]*Holder concentration unavailable: the public Solana RPC rate-limited/);
    assert.match(await byTitle('Earnings 2026-11-09 to 2026-11-12').innerText(),/987 reports, largest 1 shown[\s\S]*11-09\s+KKR · KKR & Co\. Inc\./);
    const ranking=byTitle('THELMA model targets');
    assert.match(await ranking.innerText(),/2 of 2 returned targets · 64 covered stocks/);
    assert.equal(await ranking.getByRole('heading',{name:'THELMA · expected returns'}).count(),1);
    assert.match(await ranking.innerText(),/21\.41%/);
    assert.match(await ranking.innerText(),/-8\.47%/);
    const thelma=byTitle('THELMA · NVDA');
    assert.match(await thelma.locator('.quality-warnings').innerText(),/As of 2026-09-28 · 41 days old/);
    assert.match(await thelma.innerText(),/Constraints: valuation support weak, flow headwind/);
    assert.match(await byTitle('BTC-USD · rises over 5 bars').innerText(),/Holdout\s+445\s+44\.94%\s+-0\.34%\s+—/);
    const search=byTitle('BTC-USD rule search · 5 bars');
    assert.match(await search.innerText(),/106 rules tried · base rate 44\.94% on holdout/);
    assert.equal(await search.locator('.flow-row.muted').count(),1,'a rule that fails on holdout is dimmed');
    assert.match(await page.locator('body').innerText(),/34 trades · \+2\.91% vs buy and hold \+292\.39% · max drawdown -30\.95%/);
    assert.match(await byTitle('SPY regimes').innerText(),/Now: downtrend, high vol/);
    assert.match(await byTitle('Lead and lag').innerText(),/1 d before A\s+-0\.092/);
    assert.match(await byTitle('Hypothesis frozen').innerText(),/Holdout\s+57\s+52\.63%\s+-0\.78%\s+1\.16×/);
    assert.match(await byTitle('Hypothesis graded').locator('.hypothesis-pending').innerText(),/^pending · 0 fires on 0 bars after the freeze/);
    const overflow=await page.evaluate(()=>document.documentElement.scrollWidth-document.documentElement.clientWidth);
    assert.ok(overflow<=0,`no horizontal scroll at ${width}px (overflow ${overflow})`);
    await page.close();
  }
  console.log('on-chain and studies browser: ok');
}finally{await browser?.close();server.close()}
