// Cited figures and candles (2026-11-09, live reruns): cited values between 1 and 1,000 showed four decimals
// ("17.5400 days", "-3.6400 vol points", "$162.2600"); they now drop trailing zeros, and marks, premiums and
// strikes read as prices. Hyperliquid candles drew a generic card titled after the tool and the model redrew them;
// they now draw a candlestick chart that names the period high and low. Fixture server; real client.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const t0=Date.UTC(2026,9,10)/1000,rows=Array.from({length:30},(_,i)=>({time:t0+i*86400,open:80000+i*10,high:i===11?84850:81000,low:i===29?73457:79000,close:80000+i*5}));
const candles={kind:'hyperliquid_candles',source:'Hyperliquid public candles',coin:'BTC',interval:'1d',observed_at:t0+30*86400,period_high:84850,period_high_at:'2026-10-21',period_low:73457,period_low_at:'2026-11-08',first_open:80000,last_close:80145,change_pct:0.18,rows,note:'Perpetual trade-price candles.'};
const text='The 30-day risk reversal is 3.64 (vol_skew: tenors[2].risk_reversal_pts) vol points, at 17.54 (vol_term_structure: rows[4].days) days, for a premium of $162.26 (options_payoff: net_premium) and a call mark of $69.29 (options_payoff: legs[0].mark). Ratio 2.5 (series_backtest: ratio_value). Win rate 0.25 (series_backtest: win_rate)% over the holdout. SOL returned 9.89 (get_series: summary.change_pct) and BTC 16.99 (get_series: summary.change_pct) percent. Daily volatility was 0.023567782708043956 (run_code: result.sample_daily_volatility), NVDA\'s estimate 1.0911 (get_volatility: volatility), and BTC\'s 0.45026 (run_code: result.annualized_volatility)% annualized. BTC open interest was about $2129282862 (market_pulse: majors[0].open_interest_usd). The formula is \\(s\\sqrt{365}\\). The trade was $11334.28 (large_trades: rows[0].usd).';
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
  if(req.url==='/ask'){for await(const c of req);res.writeHead(200,{'content-type':'application/x-ndjson'});for(const e of [{type:'evidence',name:'get_hyperliquid_candles',data:candles},{type:'answer',text},{type:'done'}])res.write(JSON.stringify(e)+'\n');return res.end()}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
  browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  const page=await browser.newPage({viewport:{width:1100,height:1000},locale:'en-US'});page.setDefaultTimeout(6000);
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await page.getByLabel('Research question').fill('Chart BTC over 30 days with the high and low');await page.getByLabel('Research question').press('Enter');
  const answer=page.locator('#messages .answer').last();await answer.getByText(/risk reversal/).waitFor();
  const shown=await answer.locator('.cited').allInnerTexts();
  assert.deepEqual(shown,['3.64','17.54','162.26','69.29','2.50','25%','9.89%','16.99','2.4%','109.1%','45%','2.13B','11,334.28'],`cited figures read without trailing zeros: ${shown}`);
  // A volatility stored as a fraction reads as a percent, above 100% too, and once when the model typed % (2026-11-21:
  // "the sample daily realized volatility is unavailable in percent").
  assert.match(await answer.innerText(),/Daily volatility was 2\.4%, NVDA's estimate 109\.1%, and BTC's 45% annualized\./);
  // Open interest is not an open price (2026-11-21: "BTC open interest was about $2129282862").
  assert.match(await answer.innerText(),/BTC open interest was about \$2\.13B\./);
  // LaTeX shows as plain math (2026-11-21: "\\(s\\sqrt{40}\\)"), and dollars from 1,000 up carry separators.
  assert.match(await answer.innerText(),/The formula is s√365\. The trade was \$11,334\.28\./);
  // A fraction the model followed with "%" (2026-11-11: a 25% win rate read "0.25%") shows as a percent, once.
  assert.match(await answer.innerText(),/Win rate 25% over the holdout/);
  // A percent field cited bare reads as a percent (2026-11-11: "SOL returned 9.89"), and once when the text says so.
  assert.match(await answer.innerText(),/SOL returned 9\.89% and BTC 16\.99 percent\./);
  assert.equal(await page.getByText(/^Get hyperliquid candles$/).count(),0,'no generic card titled after the tool');
  assert.ok(await page.getByText('BTC · 1d candles · Hyperliquid').isVisible(),'candles draw a titled candlestick chart');
  assert.ok(await page.getByText(/High 84,850 on 2026-10-21 · low 73,457 on 2026-11-08/).isVisible(),'the chart names the period high and low');
}finally{await browser?.close();server.close()}
