// Sextant swap quote card (2026-11-09): the amounts as the headline, effective price both ways, price impact, the
// minimum at the stated slippage, the split between pools as one bar with a row per route, and the certificate in
// words. The solver-status card says plainly when nothing runs and how to start it. Fixture server; real client and
// the real reader fed a response in the solver's own shape.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';
import {createSextant,sextantTools} from '../../research/sources/sextant/sextant.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const body={chain:'robinhood',chainId:4663,liquiditySource:'amm',slippageBps:50,block:102900000,blockTimestamp:1794200000,amountIn:'250000000000000000000',amountOutGross:'12400000000000000000',amountOutNet:'12345678900000000000',minAmountOutNet:'12283950000000000000',feeBps:0,priceImpactBps:41,midAmountOut:'12396000000000000000',
  route:[{shareBps:7000,amountIn:'175000000000000000000',amountOut:'8640000000000000000',hops:[{protocol:'uniswap_v3',venue:'uniswap',pool:'0x'+'1'.repeat(40),feePpm:3000}]},{shareBps:3000,amountIn:'75000000000000000000',amountOut:'3705678900000000000',hops:[{protocol:'uniswap_v2',venue:'sushiswap',pool:'0x'+'2'.repeat(40),feeBps:30}]}],
  certificate:{mode:'dual',scope:'graph',status:'certified',gapWei:'1200000000000000',boundWei:'12347000000000000000',gapBps:'0.9720'}};
const [tool]=sextantTools(createSextant({fetchImpl:async()=>new Response(JSON.stringify(body),{status:200})}),{resolve:async()=>'0x'+'a'.repeat(40),meta:async()=>({decimals:18,symbol:'NVDA'})});
const quote=await tool.handler({token_in:'NVDA',token_out:'ETH',amount:'250'});
const health=await createSextant({fetchImpl:async()=>{throw new TypeError('fetch failed')}}).health();
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
  if(req.url==='/ask'){for await(const c of req);res.writeHead(200,{'content-type':'application/x-ndjson'});for(const e of [{type:'evidence',name:'get_swap_quote',data:quote},{type:'evidence',name:'get_sextant_health',data:health},{type:'answer',text:'Quoted.'},{type:'done'}])res.write(JSON.stringify(e)+'\n');return res.end()}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
  browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  const page=await browser.newPage({viewport:{width:1000,height:1000},locale:'en-US'});page.setDefaultTimeout(6000);
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await page.getByLabel('Research question').fill('What does 250 NVDA get in ETH on Robinhood Chain?');await page.getByLabel('Research question').press('Enter');
  const card=page.locator('.swap-quote');await card.waitFor();
  assert.equal((await card.locator('.swap-title').innerText()).replace(/\s+/g,' '),'250 NVDA → 12.3457 ETH','the amounts are the headline');
  assert.equal(await card.locator('.market-kicker').innerText(),'SWAP QUOTE · ROBINHOOD CHAIN','the chain is named');
  assert.deepEqual(await card.locator('.swap-fact strong').allInnerTexts(),['1 NVDA = 0.049382 ETH','1 ETH = 20.2503 NVDA','0.41%','12.284 ETH'],'price both ways, impact and the minimum at slippage');
  assert.equal(await card.locator('.swap-fact span').last().innerText(),'Minimum at 0.5% slippage');
  const widths=await card.locator('.swap-bar i').evaluateAll(es=>es.map(e=>e.getBoundingClientRect().width));assert.equal(widths.length,2,'one segment per route');assert.ok(Math.abs(widths[0]/widths[1]-7/3)<0.1,`segments follow the split (${widths.map(Math.round)})`);
  assert.deepEqual(await card.locator('.swap-leg strong').allInnerTexts(),['70%','30%']);
  assert.match(await card.locator('.swap-leg span').first().innerText(),/^uniswap · uniswap v3 0\.3% fee$/,'each route names its pool and fee');
  assert.equal(await card.locator('.swap-cert').innerText(),'Certified: this split is within 0.97 bp of the best split over the same pools.','the certificate reads in words');
  assert.equal(await card.getByText(/^\{/).count(),0,'no raw JSON on the card');
  const status=page.locator('.card',{hasText:'Sextant solver'});
  assert.equal(await status.locator('.swap-status strong').innerText(),'Not running');
  assert.match(await status.innerText(),/Nothing answers at http:\/\/127\.0\.0\.1:8899\. Start the solver/,'it says how to start the solver');
}finally{await browser?.close();server.close()}
