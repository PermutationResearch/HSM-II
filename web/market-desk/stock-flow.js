// Money flow dashboard: where dollars are going in official Robinhood stock tokens.
import {finite,money,signedMoney,count,time,pct,nice,plotWidth,svg,label,el,swatch,table,legend,createTooltip,shortAddress,link} from './stock-viz.mjs';
const $=id=>document.getElementById(id);
const view=$('stock-flow-view'),status=$('stock-flow-status'),message=$('stock-flow-message'),tip=createTooltip($('stock-flow-tooltip'));
const BUY='#2a78d6',SELL='#e34948',NEUTRAL='#8a8987';
let current=null,hours=6,pending=false,controller=null,lastError=null,requestId=0;
const empty=(node,text)=>node.replaceChildren(el('p','pulse-empty',text));
function tiles(d){const t=d.totals,u=t.unverified||null,wrap=$('stock-flow-tiles');wrap.replaceChildren();
  const hero=el('div','pulse-tile pulse-hero');hero.append(el('span','pulse-tile-label','Live stock flow · estimated in / out'),el('strong','pulse-tile-value',u?`${money(t.buy_usd+u.in_usd)} / ${money(t.sell_usd+u.out_usd)}`:'—'),el('span','pulse-tile-note',`${count(t.trades+(u?.legs||0))} observed swap legs · ${count(t.trades)} fully verified · sampled chain activity`));wrap.append(hero);
  const issued=t.mints+t.burns,issuancePriced=!(t.issuance_unpriced>0);
  for(const [name,value,note] of [['Verified net flow',t.trades?signedMoney(t.net_usd):'None yet',`${money(t.buy_usd)} bought − ${money(t.sell_usd)} sold · verified swaps only`],['Bought',t.buys?money(t.buy_usd):'None yet',`${count(t.buys)} verified buy legs · ${count(t.buyers)} buyers`],['Sold',t.sells?money(t.sell_usd):'None yet',`${count(t.sells)} verified sell legs · ${count(t.sellers)} sellers`],['Buy share of volume',finite(t.buy_share_pct)?`${t.buy_share_pct.toFixed(0)}%`:'—',`${money(t.volume_usd)} verified volume in ${count(t.stocks_traded)} stocks`],['Verified swaps',count(t.trades),'pool and wallet settlement both verified'],
    ['Pending in / out legs',u?`${count(u.in_legs)} / ${count(u.out_legs)}`:'—',u?`${count(u.unpriced)} unpriced · not counted in verified bought / sold`:'unavailable from this server'],
    ['Issuance',issued?(issuancePriced?signedMoney(t.minted_usd-t.burned_usd):'—'):'none observed',issued?`${count(t.mints)} mints · ${count(t.burns)} burns${issuancePriced?'':` · ${count(t.issuance_unpriced)} unpriced, so no USD total`}`:'no mints or burns in this window']]){
    const tile=el('div','pulse-tile');tile.append(el('span','pulse-tile-label',name),el('strong','pulse-tile-value',value),el('span','pulse-tile-note',note));wrap.append(tile);}}
function rebucket(d){const observedFrom=Math.max(d.window.since,d.window.from??d.window.since),size=d.generated_at-observedFrom<=7200?300:hours<=6?900:3600,since=Math.floor(observedFrom/size)*size,end=Math.floor(d.generated_at/size)*size,out=new Map();
  for(let ts=since;ts<=end;ts+=size)out.set(ts,{ts,buy_usd:0,sell_usd:0,trades:0,unpriced:0,unverified_in_usd:0,unverified_out_usd:0,unverified_legs:0,unverified_unpriced:0});
  for(const b of d.buckets){const t=out.get(Math.floor(b.ts/size)*size);if(!t)continue;t.buy_usd+=b.buy_usd;t.sell_usd+=b.sell_usd;t.trades+=b.trades;t.unpriced+=b.unpriced;t.unverified_in_usd+=b.unverified_in_usd||0;t.unverified_out_usd+=b.unverified_out_usd||0;t.unverified_legs+=b.unverified_legs||0;t.unverified_unpriced+=b.unverified_unpriced||0;}
  return {size,buckets:[...out.values()]};}
function observedTime(d){const {size,buckets}=rebucket(d),plot=$('flow-observed-plot'),u=d.totals.unverified,liveIn=b=>b.buy_usd+b.unverified_in_usd,liveOut=b=>b.sell_usd+b.unverified_out_usd,legs=b=>b.trades+b.unverified_legs;
  legend($('flow-observed-legend'),[['Observed in',BUY,money(d.totals.buy_usd+u.in_usd)],['Observed out',SELL,money(d.totals.sell_usd+u.out_usd)]]);
  table($('flow-observed-table'),['Interval start',{text:'Observed in',cls:'num'},{text:'Observed out',cls:'num'},{text:'Legs',cls:'num'}],buckets.filter(b=>legs(b)).map(b=>[time(b.ts),money(liveIn(b)),money(liveOut(b)),`${count(legs(b))}${b.unverified_unpriced+b.unpriced?` (${count(b.unverified_unpriced+b.unpriced)} unpriced)`:''}`]));
  if(!(d.totals.legs_observed??(d.totals.trades+u.legs))){empty(plot,'No stock swap legs observed in this window.');return;}
  const W=plotWidth(plot),H=220,L=56,R=10,T=18,B=32,plotW=W-L-R,plotH=H-T-B,root=svg('svg',{viewBox:`0 0 ${W} ${H}`,width:W,height:H,class:'pulse-svg',role:'img','aria-label':'Estimated stock swap legs into and out of stock tokens per interval'});
  const max=Math.max(1,...buckets.map(b=>Math.max(liveIn(b),liveOut(b)))),step=nice(max/3),top=Math.ceil(max/step)*step,mid=T+plotH/2,y=v=>mid-(v/top)*(plotH/2);
  for(let v=-top;v<=top;v+=step){svg('line',{x1:L,x2:W-R,y1:y(v),y2:y(v),class:v===0?'pulse-axis-line':'pulse-grid'},root);label(root,L-6,y(v)+4,v<0?`−${money(-v)}`:money(v),'pulse-axis','end');}
  const col=plotW/buckets.length,bar=Math.max(3,Math.min(34,col*0.78));
  buckets.forEach((b,i)=>{const x=L+i*col+(col-bar)/2;
    if(liveIn(b)>0)svg('rect',{x,y:y(liveIn(b)),width:bar,height:Math.max(0.5,mid-y(liveIn(b))-1),fill:BUY,rx:1},root);
    if(liveOut(b)>0)svg('rect',{x,y:mid+1,width:bar,height:Math.max(0.5,y(-liveOut(b))-mid-1),fill:SELL,rx:1},root);
    const g=svg('rect',{x:L+i*col,y:T,width:col,height:plotH,fill:'transparent',class:'pulse-hit'},root);
    tip.hit(g,[[`${time(b.ts)} – ${time(b.ts+size)}`,'interval'],[money(liveIn(b)),'observed in',BUY],[money(liveOut(b)),'observed out',SELL],[count(legs(b)),`observed legs · ${count(b.trades)} verified`]],`${time(b.ts)}: observed in ${money(liveIn(b))}, out ${money(liveOut(b))}; ${count(b.trades)} verified legs`);});
  const ticks=Math.max(2,Math.min(Math.floor(plotW/110),buckets.length));for(let t=0;t<ticks;t++){const i=Math.round(t*(buckets.length-1)/Math.max(1,ticks-1));label(root,L+i*col+col/2,H-10,time(buckets[i].ts),'pulse-axis','middle');}
  plot.replaceChildren(root);}
function observedStocks(d){const plot=$('flow-observed-stocks-plot'),rows=d.stocks.map(s=>({...s,unverified_in_usd:s.unverified_in_usd||0,unverified_out_usd:s.unverified_out_usd||0,unverified_legs:s.unverified_legs||0})).filter(s=>s.trades+s.unverified_legs).sort((a,b)=>(b.buy_usd+b.sell_usd+b.unverified_in_usd+b.unverified_out_usd)-(a.buy_usd+a.sell_usd+a.unverified_in_usd+a.unverified_out_usd)).slice(0,10);
  if(!rows.length){empty(plot,'No stock activity to rank in this window.');return;}
  const W=plotWidth(plot),rowH=34,H=rows.length*rowH+6,L=72,R=180,available=Math.max(50,W-L-R),max=Math.max(1,...rows.map(s=>s.buy_usd+s.sell_usd+s.unverified_in_usd+s.unverified_out_usd)),root=svg('svg',{viewBox:`0 0 ${W} ${H}`,width:W,height:H,class:'pulse-svg',role:'img','aria-label':'Stocks ranked by observed swap activity'});
  rows.forEach((s,i)=>{const y=4+i*rowH,inUsd=s.buy_usd+s.unverified_in_usd,outUsd=s.sell_usd+s.unverified_out_usd,total=inUsd+outUsd,scale=available/max;label(root,L-8,y+18,s.symbol,'pulse-axis pulse-strong','end');
    if(inUsd)svg('rect',{x:L,y:y+7,width:Math.max(1,inUsd*scale),height:15,fill:BUY,rx:1},root);
    if(outUsd)svg('rect',{x:L+inUsd*scale,y:y+7,width:Math.max(1,outUsd*scale),height:15,fill:SELL,rx:1},root);
    label(root,L+Math.max(3,total*scale)+6,y+18,`${money(total)} · ${count(s.trades+s.unverified_legs)} legs`,'pulse-value');
    const hit=svg('rect',{x:0,y,width:W,height:rowH,fill:'transparent',class:'pulse-hit'},root);tip.hit(hit,[[money(inUsd),'observed in',BUY],[money(outUsd),'observed out',SELL],[count(s.trades+s.unverified_legs),`observed legs · ${count(s.trades)} verified`]],`${s.symbol}: ${money(total)} observed activity`);});plot.replaceChildren(root);}
function overTime(d){const {size,buckets}=rebucket(d),plot=$('flow-time-plot');
  legend($('flow-time-legend'),[['Bought',BUY,money(d.totals.buy_usd)],['Sold',SELL,money(d.totals.sell_usd)]]);
  table($('flow-time-table'),['Interval start',{text:'Bought',cls:'num'},{text:'Sold',cls:'num'},{text:'Net',cls:'num'},{text:'Trades',cls:'num'}],buckets.filter(b=>b.trades).map(b=>[time(b.ts),money(b.buy_usd),money(b.sell_usd),signedMoney(b.buy_usd-b.sell_usd),count(b.trades)]));
  if(!d.totals.trades){empty(plot,d.totals.unverified?.legs?'No verified stock swaps in this window yet; unverified swap legs are not charted.':'No observed stock swaps in this window yet.');return;}
  const W=plotWidth(plot),H=280,L=56,R=10,T=18,B=32,plotW=W-L-R,plotH=H-T-B,root=svg('svg',{viewBox:`0 0 ${W} ${H}`,width:W,height:H,class:'pulse-svg',role:'img','aria-label':'Columns of USD bought above and sold below the baseline per interval'});
  const max=Math.max(1,...buckets.map(b=>Math.max(b.buy_usd,b.sell_usd))),step=nice(max/3),top=Math.ceil(max/step)*step,mid=T+plotH/2,y=v=>mid-(v/top)*(plotH/2);
  for(let v=-top;v<=top;v+=step){svg('line',{x1:L,x2:W-R,y1:y(v),y2:y(v),class:v===0?'pulse-axis-line':'pulse-grid'},root);label(root,L-6,y(v)+4,v<0?`−${money(-v)}`:money(v),'pulse-axis','end');}
  const col=plotW/buckets.length,bar=Math.max(3,Math.min(34,col*0.78)),ranked=[...buckets].sort((a,b)=>Math.abs(b.buy_usd-b.sell_usd)-Math.abs(a.buy_usd-a.sell_usd)).slice(0,3);
  buckets.forEach((b,i)=>{const x=L+i*col+(col-bar)/2;
    if(b.buy_usd>0)svg('rect',{x,y:y(b.buy_usd),width:bar,height:Math.max(0.5,mid-y(b.buy_usd)-1),fill:BUY,rx:1},root);
    if(b.sell_usd>0)svg('rect',{x,y:mid+1,width:bar,height:Math.max(0.5,y(-b.sell_usd)-mid-1),fill:SELL,rx:1},root);
    const net=b.buy_usd-b.sell_usd;if(b.trades&&ranked.includes(b))label(root,x+bar/2,net>=0?y(b.buy_usd)-4:y(-b.sell_usd)+12,signedMoney(net),'pulse-value','middle');
    const g=svg('rect',{x:L+i*col,y:T,width:col,height:plotH,fill:'transparent',class:'pulse-hit'},root);
    tip.hit(g,[[`${time(b.ts)} – ${time(b.ts+size)}`,'interval'],[money(b.buy_usd),'bought',BUY],[money(b.sell_usd),'sold',SELL],[signedMoney(net),'net'],[count(b.trades),`trades${b.unpriced?` · ${count(b.unpriced)} unpriced`:''}`]],`${time(b.ts)}: bought ${money(b.buy_usd)}, sold ${money(b.sell_usd)}`);});
  const ticks=Math.max(2,Math.min(Math.floor(plotW/110),buckets.length));for(let t=0;t<ticks;t++){const i=Math.round(t*(buckets.length-1)/Math.max(1,ticks-1));label(root,L+i*col+col/2,H-10,time(buckets[i].ts),'pulse-axis','middle');}
  plot.replaceChildren(root);}
function ranked(plotId,rows,key,color,noun){const plot=$(plotId);if(!rows.length){empty(plot,`No observed ${noun} in this window yet.`);return;}
  const rowH=26,W=plotWidth(plot),L=58,R=118,H=rows.length*rowH+8,plotW=W-L-R,max=Math.max(1,...rows.map(r=>r[key])),root=svg('svg',{viewBox:`0 0 ${W} ${H}`,width:W,height:H,class:'pulse-svg',role:'img','aria-label':`Horizontal bars of USD ${noun} per stock`});
  rows.forEach((r,i)=>{const yy=4+i*rowH,w=Math.max(3,plotW*r[key]/max);label(root,L-8,yy+17,r.symbol,'pulse-axis pulse-strong','end');svg('rect',{x:L,y:yy+5,width:w,height:16,fill:color,rx:1},root);
    label(root,L+w+6,yy+17,`${money(r[key])} · ${count(r.observed_legs)} legs`,'pulse-value');
    const g=svg('rect',{x:0,y:yy,width:W,height:rowH,fill:'transparent',class:'pulse-hit'},root);
    tip.hit(g,[[money(r[key]),`${r.symbol} observed ${noun}`,color],[count(r.observed_legs),'observed legs'],[signedMoney(r.net_usd),'estimated imbalance']],`${r.symbol}: ${money(r[key])} observed ${noun}`);});
  plot.replaceChildren(root);}
function netDelta(rows){const plot=$('flow-net-plot');
  legend($('flow-net-legend'),[['Estimated net in',BUY],['Estimated net out',SELL]]);
  if(!rows.length){empty(plot,'No priced stock swaps in this window yet.');return;}
  const rowH=26,W=plotWidth(plot),H=rows.length*rowH+8,center=Math.round(W/2),half=Math.round(W/2)-140,max=Math.max(1,...rows.map(r=>Math.abs(r.net_usd))),root=svg('svg',{viewBox:`0 0 ${W} ${H}`,width:W,height:H,class:'pulse-svg',role:'img','aria-label':'Diverging bars of net USD flow per stock'});
  svg('line',{x1:center,x2:center,y1:0,y2:H,class:'pulse-axis-line'},root);
  rows.forEach((r,i)=>{const yy=4+i*rowH,w=Math.max(3,half*Math.abs(r.net_usd)/max),pos=r.net_usd>0;
    svg('rect',{x:pos?center+1:center-1-w,y:yy+5,width:w,height:16,fill:pos?BUY:SELL,rx:1},root);
    label(root,pos?center-8:center+8,yy+17,r.symbol,'pulse-axis pulse-strong',pos?'end':'start');
    label(root,pos?center+w+8:center-w-8,yy+17,signedMoney(r.net_usd),'pulse-value',pos?'start':'end');
    const g=svg('rect',{x:0,y:yy,width:W,height:rowH,fill:'transparent',class:'pulse-hit'},root);
    tip.hit(g,[[signedMoney(r.net_usd),`${r.symbol} estimated imbalance`,pos?BUY:SELL],[money(r.buy_usd),'observed in',BUY],[money(r.sell_usd),'observed out',SELL],[count(r.observed_legs),'observed legs']],`${r.symbol}: estimated imbalance ${signedMoney(r.net_usd)}`);});
  plot.replaceChildren(root);}
const BOARD_SORTS={m5:s=>Math.abs(s.live.m5.net_usd),m15:s=>Math.abs(s.live.m15.net_usd),h1:s=>Math.abs(s.live.h1.net_usd),accel:s=>Math.abs(s.live.m15.net_usd-s.live.prev_m15.net_usd),legs:s=>s.live.m15.legs};
let boardSort='m15',boardActive=true;const seen=new Map();
function ago(ts,now=Date.now()/1000){if(!finite(ts))return '—';const s=Math.max(0,Math.round(now-ts));return s<60?`${s}s ago`:s<3600?`${Math.floor(s/60)}m ago`:time(ts);}
function heat(td,v,max){if(!(max>0)||!v)return;td.style.backgroundColor=`${v>0?'rgba(42,120,214,':'rgba(227,73,72,'}${(0.06+0.26*Math.min(1,Math.abs(v)/max)).toFixed(3)})`;}
function signed(v,priced=true){return priced?el('span',v>0?'positive':v<0?'negative':'',signedMoney(v)):el('span','','—');}
function pressure(w){const total=w.in_usd+w.out_usd;if(!(total>0))return el('span','flow-muted','—');const share=w.in_usd/total*100,wrap=el('span','flow-pressure'),bar=el('span','flow-pressure-bar'),fill=el('span','flow-pressure-in');
  fill.style.width=`${share.toFixed(1)}%`;bar.append(fill);wrap.append(bar,el('span','flow-pressure-label',`${share.toFixed(0)}% in`));wrap.title=`${money(w.in_usd)} in / ${money(w.out_usd)} out, last 15 minutes`;return wrap;}
function spark(series,symbol){const W=120,H=28,mid=H/2,col=W/series.length,max=Math.max(1,...series.map(b=>Math.abs(b.net_usd))),root=svg('svg',{viewBox:`0 0 ${W} ${H}`,width:W,height:H,class:'flow-spark',role:'img','aria-label':`${symbol} estimated net per five minutes over two hours: ${series.filter(b=>b.legs).map(b=>`${time(b.ts)} ${signedMoney(b.net_usd)}`).join(', ')||'no legs'}`});
  svg('line',{x1:0,x2:W,y1:mid,y2:mid,class:'pulse-axis-line'},root);
  series.forEach((b,i)=>{if(!b.legs)return;const h=b.net_usd?Math.max(1,Math.abs(b.net_usd)/max*(mid-1)):1;svg('rect',{x:i*col+0.5,y:b.net_usd>=0?mid-h:mid,width:Math.max(1,col-1),height:h,fill:b.net_usd>0?BUY:b.net_usd<0?SELL:NEUTRAL},root);});return root;}
function liveBoard(d){const node=$('flow-stocks-table'),caption=node.querySelector('caption'),now=d.generated_at,withLive=d.stocks.filter(s=>s.live),rows=d.live?(boardActive?withLive.filter(s=>s.live.h1.legs):d.stocks).slice():[];
  const key=BOARD_SORTS[boardSort];rows.sort((a,b)=>(b.live?key(b):-1)-(a.live?key(a):-1)||(b.last_observed_ts??0)-(a.last_observed_ts??0)||a.symbol.localeCompare(b.symbol));
  const head=[['Stock',''],['Net 5m','num'],['Net 15m','num'],['Net 1h','num'],['Buy pressure 15m',''],['Last 2h',''],['Δ vs prior 15m','num'],['Legs · wallets 15m','num'],['Largest 15m','num'],['Last leg',''],['Verified net','num']];
  const sortCol={m5:1,m15:2,h1:3,accel:6,legs:7}[boardSort],thead=el('thead'),tr=el('tr');
  head.forEach(([text,cls],i)=>{const th=el('th',cls,text);th.scope='col';if(i===sortCol)th.setAttribute('aria-sort','descending');tr.append(th);});thead.append(tr);
  const max=k=>Math.max(0,...rows.filter(s=>s.live).map(s=>Math.abs(s.live[k].net_usd))),maxes={m5:max('m5'),m15:max('m15'),h1:max('h1')},tbody=el('tbody');
  if(!rows.length){const r=el('tr'),td=el('td','stock-empty',!d.live&&d.stocks.length?'This server does not send live 5m / 15m / 1h flow yet; restart it to load the board. Window totals remain in the charts below.':d.stocks.length?'No stock swap legs in the last hour. Untick “Active in the last hour only” to see the whole window.':'No stock swap legs observed in this window yet.');td.colSpan=head.length;r.append(td);tbody.append(r);}
  for(const s of rows){const L=s.live,r=el('tr'),cell=(content,cls='')=>{const td=el('td',cls);if(content instanceof Node)td.append(content);else td.textContent=content;r.append(td);return td;};
    const sym=el('span');sym.append(link(s.symbol,`/verify/${s.token}`,false));cell(sym);
    for(const k of ['m5','m15','h1']){const w=L?.[k],td=cell(w?signed(w.net_usd,w.legs>w.unpriced):'—','num');if(w){heat(td,w.net_usd,maxes[k]);td.title=`${money(w.in_usd)} in − ${money(w.out_usd)} out · ${count(w.legs)} legs${w.unpriced?` · ${count(w.unpriced)} unpriced`:''}`;}}
    cell(L?pressure(L.m15):'—');
    cell(L?spark(L.series,s.symbol):'—');
    const change=L&&(L.m15.legs||L.prev_m15.legs)?L.m15.net_usd-L.prev_m15.net_usd:null,changeCell=cell(change===null?'—':el('span',change>0?'positive':change<0?'negative':'',`${change>0?'▲':change<0?'▼':''} ${signedMoney(change)}`.trim()),'num');
    if(change!==null)changeCell.title=`Net last 15m ${signedMoney(L.m15.net_usd)} vs 15–30m ago ${signedMoney(L.prev_m15.net_usd)}`;
    cell(L?`${count(L.m15.legs)} · ${count(L.m15.wallets)}`:'—','num');
    const big=L?.largest_m15;if(big){const a=big.tx?link(`${money(big.usd)} ${big.side==='buy'?'in':'out'}`,`https://robinhoodchain.blockscout.com/tx/${big.tx}`):el('span','',`${money(big.usd)} ${big.side==='buy'?'in':'out'}`);a.classList.add(big.side==='buy'?'positive':'negative');a.title=`${big.verified?'Verified':'Pending verification'} · ${time(big.ts)}`;cell(a,'num');}else cell('—','num');
    const last=cell(ago(s.last_observed_ts,now),'flow-ago');last.dataset.ts=s.last_observed_ts??'';
    cell(s.trades?signed(s.net_usd):'None yet','num');
    const previous=seen.get(s.token);if(previous!==undefined&&(s.last_observed_ts??0)>previous)r.classList.add('flow-new');seen.set(s.token,s.last_observed_ts??0);
    tbody.append(r);}
  node.replaceChildren(...(caption?[caption]:[]),thead,tbody);}
function tickAgo(){if(view.hidden||document.hidden)return;const now=Date.now()/1000;for(const td of document.querySelectorAll('#flow-stocks-table td.flow-ago[data-ts]'))if(td.dataset.ts)td.textContent=ago(Number(td.dataset.ts),now);}
function wallets(d){const address=w=>{const a=el('span','stock-buyer-wallet');a.append(link(shortAddress(w.wallet),`https://robinhoodchain.blockscout.com/address/${w.wallet}`));a.title=w.wallet;return a;},
  net=v=>el('span',v>0?'positive':v<0?'negative':'',signedMoney(v)),legs=w=>`${count(w.legs)}${w.unpriced?` (${count(w.unpriced)} unpriced)`:''}`;
  if(Array.isArray(d.top_observed_in)&&Array.isArray(d.top_observed_out)){
    // Every observed leg ranks a wallet; the verified count says how much of it is proven.
    const rows=(list,key)=>list.map(w=>[address(w),money(w[key]),net(w.net_usd),legs(w),w.verified_legs?`${count(w.verified_legs)} of ${count(w.legs)}`:'None yet',w.stocks.join(', '),ago(w.last_ts)]);
    const head=name=>['Wallet',{text:name,cls:'num'},{text:'Estimated net',cls:'num'},{text:'Legs',cls:'num'},{text:'Verified',cls:'num'},'Stocks','Last leg'];
    table($('flow-buyers-table'),head('Observed in'),rows(d.top_observed_in,'in_usd'),{empty:'No wallet swap legs into stocks in this window.'});
    table($('flow-sellers-table'),head('Observed out'),rows(d.top_observed_out,'out_usd'),{empty:'No wallet swap legs out of stocks in this window.'});return;}
  const rows=(list,key)=>list.map(w=>[address(w),money(w[key]),net(w.net_usd),count(w.trades),w.stocks.join(', '),time(w.last_ts)]);
  table($('flow-buyers-table'),['Wallet',{text:'Bought',cls:'num'},{text:'Net',cls:'num'},{text:'Trades',cls:'num'},'Stocks','Last trade'],rows(d.top_buyers,'buy_usd'),{empty:'No verified buyers in this window.'});
  table($('flow-sellers-table'),['Wallet',{text:'Sold',cls:'num'},{text:'Net',cls:'num'},{text:'Trades',cls:'num'},'Stocks','Last trade'],rows(d.top_sellers,'sell_usd'),{empty:'No verified sellers in this window.'});}
function liveRows(d){return d.stocks.map(s=>{const buy_usd=s.buy_usd+(s.unverified_in_usd||0),sell_usd=s.sell_usd+(s.unverified_out_usd||0);return {...s,buy_usd,sell_usd,net_usd:buy_usd-sell_usd,observed_legs:s.trades+(s.unverified_legs||0)};});}
function render(){if(!current)return;const d=current,u=d.totals.unverified||{legs:0,in_usd:0,out_usd:0},rows=liveRows(d);
  $('stock-flow-evidence').textContent=`Live flow: ${count(d.totals.trades+u.legs)} observed stock swap legs in this window · ${count(d.totals.trades)} fully verified. In/out direction and USD values are estimates from sampled chain activity; unverified legs are not confirmed buys or sells.`;
  tiles(d);observedTime(d);observedStocks(d);ranked('flow-bought-plot',rows.filter(s=>s.buy_usd>0).sort((a,b)=>b.buy_usd-a.buy_usd).slice(0,10),'buy_usd',BUY,'inflow');ranked('flow-sold-plot',rows.filter(s=>s.sell_usd>0).sort((a,b)=>b.sell_usd-a.sell_usd).slice(0,10),'sell_usd',SELL,'outflow');netDelta(rows.filter(s=>s.net_usd!==0).sort((a,b)=>Math.abs(b.net_usd)-Math.abs(a.net_usd)).slice(0,12));liveBoard(d);overTime(d);wallets(d);
  status.textContent=`${lastError?'Delayed':'Updating every 15s'} · window ${hours}h · ${count(d.totals.trades+u.legs)} observed stock legs · ${count(d.totals.trades)} fully verified${d.window.collecting_since?` · collecting since ${time(d.window.collecting_since)}`:''} · updated ${time(d.generated_at)}${lastError?` · ${lastError}`:''}`;
  $('stock-flow-note').textContent=d.note;}
async function load(force=false){if(view.hidden||document.hidden||pending&&!force)return;if(force)controller?.abort();const id=++requestId;controller=new AbortController();pending=true;const active=controller;const timeout=setTimeout(()=>active.abort(),12000);
  try{const r=await fetch(`/api/stocks/flow?hours=${hours}`,{cache:'no-store',signal:active.signal});if(!r.ok)throw Error(`Flow request failed (${r.status})`);const data=await r.json();
    if(data.schema!=='stock-flow/v1'||data.chain_id!==4663||!data.totals||!Array.isArray(data.buckets)||!Array.isArray(data.stocks)||!Array.isArray(data.most_bought)||!Array.isArray(data.most_sold)||!Array.isArray(data.net_delta)||!Array.isArray(data.top_buyers)||!Array.isArray(data.top_sellers))throw Error('Invalid flow data');
    if(id!==requestId)return;current=data;lastError=null;message.hidden=true;render();}
  catch(error){if(id!==requestId)return;lastError=error.name==='AbortError'?'Request timed out':error.message;message.hidden=false;message.textContent=`${lastError}. ${current?'Showing the last successful data.':'The money flow view could not be loaded.'}`;if(current)render();else status.textContent='Money flow unavailable';}
  finally{clearTimeout(timeout);if(id===requestId)pending=false;}}
for(const button of view.querySelectorAll('.pulse-range [data-hours]'))button.addEventListener('click',()=>{hours=Number(button.dataset.hours);for(const b of view.querySelectorAll('.pulse-range [data-hours]'))b.setAttribute('aria-pressed',String(b===button));void load(true);});
$('stock-flow-refresh').addEventListener('click',()=>void load(true));
for(const button of view.querySelectorAll('[data-board-sort]'))button.addEventListener('click',()=>{boardSort=button.dataset.boardSort;for(const b of view.querySelectorAll('[data-board-sort]'))b.setAttribute('aria-pressed',String(b===button));if(current)liveBoard(current);});
$('flow-board-active').addEventListener('change',event=>{boardActive=event.target.checked;if(current)liveBoard(current);});
setInterval(tickAgo,1000);
window.addEventListener('stock-view-change',event=>{if(event.detail==='flow')void load();});
window.addEventListener('desktop-preferences-change',render);
let resizeTimer=null;window.addEventListener('resize',()=>{if(view.hidden)return;clearTimeout(resizeTimer);resizeTimer=setTimeout(render,150);});
document.addEventListener('visibilitychange',()=>{if(!document.hidden)void load();});
setInterval(()=>void load(),15000);
if(!view.hidden)void load();
