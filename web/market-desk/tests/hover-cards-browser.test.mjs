// Hover cards in answers (2026-11-08, option 02). A market, a ticker and a cited figure each open a card drawn from the
// turn's own tool results the moment they are hovered or focused. A Polymarket market's price line is the one request
// (hover-line), made once per outcome, and a Kalshi market's by ticker; a failed line, an empty one and a workspace
// server that is gone each say so in their own words, and the line names the span it covers. The card is titled by an
// event's leading market, so its end date, volume and liquidity are that market's own, never the event's. A hovered
// market title gets a fine dotted underline. A cited figure's card says what the figure is, shows the
// figures around it in the same result and its line, and a click shows the source card. The answer streams with its
// numbers held as placeholders, and the checked answer takes the draft's place. Desktop and phone width. Real client.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium,launchOptions} from './playwright-env.mjs';

const html=await readFile(new URL('../../research/ui/local-workspace.html',import.meta.url),'utf8');
const chat=await readFile(new URL('../../research/ui/chat-workspace.js',import.meta.url),'utf8');
const registry=await readFile(new URL('../../research/core/json-runtime/research-registry.bundle.js',import.meta.url),'utf8');
const now=Math.floor(Date.now()/1000);
const top={kind:'prediction_top',observed_at:now-180,note:'Fixture.',partial:[{venue:'kalshi',reason:'Kalshi did not answer within 8 s; its list is still loading, so ask again shortly'}],polymarket:{venue:'polymarket',unit:'USD traded in 24 h',events:[
  {rank:1,title:'Bitcoin price on Nov 13',liquidity:9000000,end_date:'2026-12-31T20:29:00Z',volume_24h:4200000,markets:7,lead:{question:'BTC above $76,000 on Nov 13?',outcome:'Yes',price:0.495,token_id:'111',end_date:'2026-11-13T22:00:00Z',volume_24h:1830000,liquidity:412000}},
  {rank:2,title:'Fed decision in December',volume_24h:410000,lead:{question:'Fed cuts rates in December 2026?',outcome:'Yes',price:0.31,token_id:'999'}},
  // A result recorded before the leading market carried its own fields: the event's date and totals are not borrowed.
  {rank:3,title:'Ceasefire continues through...?',liquidity:647016,end_date:'2026-12-31T20:29:00Z',volume_24h:879157,markets:7,lead:{question:'Ceasefire continues through November 15?',outcome:'Yes',price:0.935,token_id:'222'}},
  {rank:4,title:'Shutdown ends by...?',volume_24h:300000,markets:3,lead:{question:'Shutdown ends by November 20?',outcome:'Yes',price:0.2,token_id:'333'}}]}};
const kalshiTop={kind:'prediction_top',observed_at:now-120,note:'Fixture.',polymarket:null,kalshi:{venue:'kalshi',unit:'contracts traded in 24 h',observed_at:now-120,events:[
  {rank:1,event_ticker:'KXSB-27',title:'Pro Football Champion 2027',volume_24h:52000,markets:32,lead:{ticker:'KXSB-27-GB',title:'Will Green Bay win the 2027 Pro Football Championship?',outcome:'Green Bay',volume_24h:52000,yes_bid:0.11,yes_ask:0.12,last_price:0.115,close_time:'2027-02-08T20:00:00Z'}}]}};
const series={kind:'price_series',symbol:'NVDA',name:'NVIDIA',venue:'yahoo',source:'Yahoo chart',observed_at:now-60,summary:{change_pct:2.31,points:4},rows:[{time:now-3*86400,close:178},{time:now-2*86400,close:181},{time:now-86400,close:183},{time:now,close:186.42}]};
const backtest={kind:'backtest',strategy:'BTC momentum',start:'2024-01-01',end:'2026-11-01',total_return_pct:-22.14,max_drawdown_pct:-31.5,sharpe:-0.41,win_rate_pct:43.2,trades:58,buy_and_hold_return_pct:61.3,run_id:'bt_9',equity_curve:[100,104,97,92,88,95,83,77.86]};
// Markets from a result that names no venue (2026-11-09): a Polymarket game whose outcomes carry their token ids (the
// shape a background task_result returned), one with nothing to ask a price line by, one with a Kalshi ticker, and one
// that carries its own series. None may be left saying "Loading price line…".
const games={kind:'game_markets',observed_at:now-90,markets:[
  {question:'Grizzlies vs. Raptors',slug:'nba-mem-tor-2026-11-09',end_date:'2026-11-10T00:30:00Z',volume_24h:2498354.6,liquidity:1031071.9,best_bid:0.999,best_ask:1,outcomes:[{outcome:'Grizzlies',price:0.9995,token_id:'13022157493267360807479915968073255707103551764586903852482308683663473631322'},{outcome:'Raptors',price:0.0005,token_id:'92660607599983807354001504899447457994322509993339281528816408702304365377364'}]},
  {title:'Heat vs. Pelicans tonight',price:0.55,close_time:'2026-11-09T23:00:00Z',volume_24h:2500000,liquidity:1030},
  {title:'Celtics vs. Knicks',ticker:'KXNBAGAME-26NOV10BOSNYK-BOS',price:0.6,close_time:'2026-11-10T23:00:00Z',volume_24h:900000},
  {title:'Lakers vs. Timberwolves',price:0.4,volume_24h:700000,rows:[{price:0.3},{price:0.35},{price:0.4}]}]};
const text=['The market BTC above $76,000 on Nov 13? trades near even odds, while `NVDA` held its gain.',
  'The leading market priced Yes at 0.495 (top_prediction_markets: polymarket.events[0].lead.price), against **Fed cuts rates in December 2026?**.',
  'An older reading was 0.52 (top_prediction_markets: polymarket.events[1].lead.price).',
  'The momentum backtest returned -22.14 (series_backtest: total_return_pct).',
  'Tonight Grizzlies vs. Raptors has settled, Heat vs. Pelicans tonight is close, Celtics vs. Knicks is open and Lakers vs. Timberwolves tips off late.'].join('\n\n');
const lines=[];
const server=createServer(async(req,res)=>{
  if(req.url==='/chat.js'){res.setHeader('content-type','text/javascript');return res.end(chat)}
  if(req.url==='/research-registry.js'){res.setHeader('content-type','text/javascript');return res.end(registry)}
  if(req.url==='/mcp-app-host.js'){res.setHeader('content-type','text/javascript');return res.end('')}
  if(req.url==='/threads'){res.setHeader('content-type','application/json');return res.end('{"threads":[],"errors":[]}')}
  if(req.url==='/hover-line'){let b='';for await(const c of req)b+=c;const {token_id,ticker}=JSON.parse(b);lines.push(token_id??ticker);
    if(token_id==='13022157493267360807479915968073255707103551764586903852482308683663473631322'){res.setHeader('content-type','application/json');return res.end(JSON.stringify({token_id,rows:[.55,.62,.8,.97,.9995].map((price,i)=>({time:now-(5-i)*3600,price}))}))}
    if(ticker==='KXNBAGAME-26NOV10BOSNYK-BOS'){res.setHeader('content-type','application/json');return res.end(JSON.stringify({ticker,rows:[.5,.55,.6].map((price,i)=>({time:now-(3-i)*3600,price}))}))}
    if(ticker==='KXSB-27-GB'){res.setHeader('content-type','application/json');return res.end(JSON.stringify({ticker,rows:[.09,.1,.12,.11,.13,.12,.115].map((price,i)=>({time:now-(7-i)*3600,price}))}))}
    if(token_id==='222'){res.setHeader('content-type','application/json');return res.end(JSON.stringify({token_id,rows:[{time:now-3600,price:.93}]}))}
    if(token_id!=='111'){res.writeHead(502,{'content-type':'application/json'});return res.end('{"error":"provider down"}')}
    res.setHeader('content-type','application/json');return res.end(JSON.stringify({token_id,rows:[.36,.4,.385,.28,.23,.31,.42,.495].map((price,i)=>({time:now-(7-i)*86400,price}))}))}
  if(req.url==='/ask'){for await(const c of req);res.writeHead(200,{'content-type':'application/x-ndjson'});
    for(const e of [{type:'trace',id:'trace-1'},{type:'gate',decision:'answer'},{type:'evidence',name:'top_prediction_markets',data:top},{type:'evidence_ref',name:'top_prediction_markets',evidence_id:'ev_7f3a91'},{type:'evidence',name:'top_prediction_markets',data:kalshiTop},{type:'evidence',name:'get_price_series',data:series},{type:'evidence',name:'series_backtest',data:backtest},{type:'evidence',name:'get_game_markets',data:games},{type:'answer_preview',text:'The market BTC above $\uE000 trades near even odds'},{type:'answer',text},{type:'done'}])res.write(JSON.stringify(e)+'\n');return res.end()}
  res.writeHead(200,{'content-type':'text/html'});res.end(html);
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));let browser;
try{
  browser=await chromium.launch(launchOptions({headless:true}));
  for(const width of [1000,390]){
    lines.length=0;
    const page=await browser.newPage({viewport:{width,height:900}});page.setDefaultTimeout(8000);const errors=[];page.on('pageerror',e=>errors.push(e.message));
    // One outcome's request never reaches a server, as on a page left open after its workspace server stopped.
    await page.route('**/hover-line',route=>(route.request().postData()||'').includes('"333"')?route.abort():route.continue());
    await page.goto(`http://127.0.0.1:${server.address().port}/`);
    await page.getByLabel('Research question').fill('Hottest markets?');await page.getByRole('button',{name:'Send'}).click();
    const answer=page.locator('.answer').last();await answer.getByText('trades near even odds',{exact:false}).waitFor();
    assert.equal(await page.locator('.partial-venue').innerText(),'Kalshi left out: Kalshi did not answer within 8 s; its list is still loading, so ask again shortly','the card names the venue left out');
    const card=page.locator('#research-hover-card'),cardText=async()=>(await card.innerText()).replace(/\s+/g,' ');
    // Each target comes into view and the scroll settles before the pointer moves: a scroll closes an open card, by design.
    const hoverOn=async node=>{if(width<=850){const inEvidence=await node.evaluate(n=>Boolean(n.closest('.desk-evidence')));await page.getByRole('button',inEvidence?{name:/^Evidence ·/}:{name:'Conversation',exact:true}).click()}await node.scrollIntoViewIfNeeded();await page.evaluate(()=>new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r))));await node.hover()};
    const inView=async()=>{const r=await card.boundingBox();return r.x>=0&&r.y>=0&&r.x+r.width<=width+0.5&&r.y+r.height<=900+0.5};

    // A market named in running text: odds, volume and source at once, then its price line from one request.
    const market=answer.locator('.hover-entity',{hasText:'BTC above $76,000 on Nov 13'});
    await hoverOn(market);await card.waitFor({state:'visible'});
    const marketText=await cardText();
    for(const part of ['BTC above $76,000 on Nov 13?','Polymarket · ends Nov 13','Yes 49.5¢','24 h volume $1.83M','From top_prediction_markets'])assert.ok(marketText.includes(part),`market card shows "${part}": ${marketText}`);
    await card.locator('svg.hover-spark').waitFor();
    assert.deepEqual(await card.locator('.hover-axis').allInnerTexts(),['49.5¢','23¢'],'the chart labels its high and low');
    assert.equal(await card.getByText('Past week').count(),1,'the line says what span it covers');
    assert.ok(await inView(),`market card stays inside the ${width}px viewport`);
    await page.mouse.move(1,1);await card.waitFor({state:'hidden'});
    await hoverOn(market);await card.locator('svg.hover-spark').waitFor();
    assert.deepEqual(lines,['111'],'the price line is fetched once per outcome');

    // A ticker in code, by keyboard: last price, signed change in the up color, and the turn's own series.
    await page.keyboard.press('Escape');await answer.locator('code.hover-entity',{hasText:'NVDA'}).focus();
    await card.waitFor({state:'visible'});const tickerText=await cardText();
    for(const part of ['NVDA','NVIDIA','186.42','+2.31%','From get_price_series'])assert.ok(tickerText.includes(part),`ticker card shows "${part}": ${tickerText}`);
    assert.equal(await card.locator('.hover-up').innerText(),'+2.31%');
    await card.locator('svg.hover-spark').waitFor();assert.deepEqual(lines,['111'],'a ticker with a series in the turn makes no request');
    await page.keyboard.press('Escape');await card.waitFor({state:'hidden'});

    // The checked answer took the draft's place: one answer, no placeholder left behind.
    assert.equal(await page.locator('.answer').count(),1,'the draft became the answer');assert.equal(await page.locator('.draft-num').count(),0);
    // A cited backtest figure: what it is, the figures around it, its equity line, and no bookkeeping.
    const backtestFigure=answer.locator('.cited[data-tool="series_backtest"]');assert.equal(await backtestFigure.getAttribute('title'),null,'the native tooltip gives way to the card');
    await hoverOn(backtestFigure);await card.locator('svg.hover-spark').waitFor();const backtestText=await cardText();
    for(const part of ['Series backtest · Jan 2024 – Nov 2026','Total return · BTC momentum','-22.14%','Buy and hold return +61.30%','Max drawdown -31.50%','Sharpe -0.41','Win rate 43.20%','Trades 58','From series_backtest'])assert.ok(backtestText.includes(part),`backtest card shows "${part}": ${backtestText}`);
    for(const gone of ['verified','Field','Evidence','Run id'])assert.ok(!backtestText.includes(gone),`no "${gone}" in the card: ${backtestText}`);
    assert.equal(await card.locator('.hover-big.hover-down').count(),1,'a loss reads in the down color');assert.ok(await inView(),'the backtest card stays in the viewport');
    // A cited market price names its market and points to its source card; a click shows that card.
    const cited=answer.locator('.cited').first();await hoverOn(cited);await card.getByText('Click for source').waitFor();
    assert.ok((await cardText()).includes('Price · BTC above $76,000 on Nov 13?'));
    if(width>700){await cited.click();await page.waitForFunction(()=>document.querySelector('.cited-source')?.textContent.includes('Most traded prediction markets'));}

    // A bold market whose price line fails says so instead of spinning.
    await hoverOn(answer.locator('strong.hover-entity'));await card.getByText('Price line unavailable').waitFor();
    const bold=await cardText();assert.ok(bold.includes('Yes 31¢'));assert.ok(!bold.includes('$410K'),`a market named in the answer does not take its event's volume: ${bold}`);
    // A market with one price so far has no line yet, and its card does not borrow the event's date or totals.
    await page.mouse.move(1,1);await card.waitFor({state:'hidden'});await hoverOn(page.locator('.top-title',{hasText:'Ceasefire continues through...?'}));await card.getByText('No price history yet').waitFor();
    const young=await cardText();assert.ok(young.includes('Ceasefire continues through November 15?')&&young.includes('Yes 93.5¢'),young);
    for(const borrowed of ['ends Dec 31','$879.2K','$647K','Price line unavailable'])assert.ok(!young.includes(borrowed),`the card shows nothing of the event's ("${borrowed}"): ${young}`);
    // A request that reaches no server names the workspace server instead of blaming the price line.
    await page.mouse.move(1,1);await card.waitFor({state:'hidden'});await hoverOn(page.locator('.top-title',{hasText:'Shutdown ends by...?'}));await card.getByText('Server not reachable').waitFor();
    assert.ok(!(await cardText()).includes('Price line unavailable'));
    // A market title in the card opens the same hover card; the title stays plain text, and the price line is cached.
    await page.mouse.move(1,1);await card.waitFor({state:'hidden'});const fetchedBefore=lines.length,title=page.locator('.top-title',{hasText:'Bitcoin price on Nov 13'});
    assert.equal(await title.evaluate(n=>getComputedStyle(n).borderBottomStyle+' '+getComputedStyle(n).textDecorationLine),'none none','the title is not restyled at rest');
    await hoverOn(title);assert.equal(await title.evaluate(n=>{const s=getComputedStyle(n);return `${s.textDecorationLine} ${s.textDecorationStyle} ${s.textDecorationThickness}`}),'underline dotted 1px','the hovered title gets a fine dotted underline');await card.locator('svg.hover-spark').waitFor();const titleCard=await cardText();
    for(const part of ['BTC above $76,000 on Nov 13?','Polymarket · ends Nov 13','Yes 49.5¢','24 h volume $1.83M','Liquidity $412K','From top_prediction_markets'])assert.ok(titleCard.includes(part),`title card shows "${part}": ${titleCard}`);
    assert.equal(lines.length,fetchedBefore,'the card reuses the cached price line');assert.ok(await inView(),'the title card stays in the viewport');
    await page.mouse.move(1,1);await card.waitFor({state:'hidden'});
    // A Kalshi title loads its own line by ticker instead of waiting forever.
    const kalshiTitle=page.locator('.top-title',{hasText:'Pro Football Champion 2027'});await hoverOn(kalshiTitle);await card.locator('svg.hover-spark').waitFor();const kalshiCard=await cardText();
    for(const part of ['Kalshi · ends Feb 8','Will Green Bay win the 2027 Pro Football Championship?','Green Bay 11.5¢','52K contracts','Past 6 hours'])assert.ok(kalshiCard.includes(part),`Kalshi card shows "${part}": ${kalshiCard}`);
    assert.equal(lines.at(-1),'KXSB-27-GB','the Kalshi line is asked for by ticker');assert.equal(await card.getByText('Loading price line').count(),0);
    await page.mouse.move(1,1);await card.waitFor({state:'hidden'});
    // A Polymarket game from a result that names no venue: its outcome token says where it trades, so the card asks for
    // that outcome's line, names the outcome, and shows its volume in dollars.
    await hoverOn(answer.locator('.hover-entity',{hasText:'Grizzlies vs. Raptors'}));await card.locator('svg.hover-spark').waitFor();
    const game=await cardText();for(const part of ['Polymarket · ends','Grizzlies 100¢','24 h volume $2.5M','Liquidity $1.03M'])assert.ok(game.includes(part),`venue-less Polymarket card shows "${part}": ${game}`);
    assert.equal(lines.at(-1),'13022157493267360807479915968073255707103551764586903852482308683663473631322','the line is asked for by the outcome token');
    await page.mouse.move(1,1);await card.waitFor({state:'hidden'});
    // A market with no venue and nothing to ask by shows its odds without a price line, and asks for none.
    const asked=lines.length;await hoverOn(answer.locator('.hover-entity',{hasText:'Heat vs. Pelicans tonight'}));await card.getByText('Heat vs. Pelicans tonight').waitFor();
    const settled=await cardText();assert.ok(settled.includes('Yes 55¢')&&settled.includes('2.5M contracts'),settled);
    assert.equal(await card.getByText('Loading price line').count(),0,`a market with no price line to ask for does not wait for one: ${settled}`);assert.equal(lines.length,asked,'and makes no request');
    // One that carries its own series draws it at once, with no request.
    await page.mouse.move(1,1);await card.waitFor({state:'hidden'});await hoverOn(answer.locator('.hover-entity',{hasText:'Lakers vs. Timberwolves'}));await card.locator('svg.hover-spark').waitFor();
    assert.equal(await card.getByText('Loading price line').count(),0,'a market with its own series shows it');assert.equal(lines.length,asked,'the series makes no request');
    // A ticker with no venue named is asked of Kalshi.
    await page.mouse.move(1,1);await card.waitFor({state:'hidden'});await hoverOn(answer.locator('.hover-entity',{hasText:'Celtics vs. Knicks'}));await card.locator('svg.hover-spark').waitFor();
    assert.equal(lines.at(-1),'KXNBAGAME-26NOV10BOSNYK-BOS','a venue-less ticker is asked for as a Kalshi market');assert.equal(await card.getByText('Loading price line').count(),0);
    await page.mouse.move(1,1);await card.waitFor({state:'hidden'});
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth>window.innerWidth+1),false,`no sideways scroll at ${width}`);
    assert.deepEqual(errors,[]);
    await page.close();
  }
  console.log('hover cards browser: ok');
}finally{await browser?.close();server.close()}
