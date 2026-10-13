// Live dashboard for official-stock token activity and Robinhood quotes.
// Every chart is inline SVG drawn from /api/stocks/pulse; the page's CSP allows
// only same-origin scripts, so there is no chart library. Labels always go
// through textContent because symbols arrive from chain metadata.
const $=id=>document.getElementById(id);
const view=$('stock-pulse-view'),status=$('stock-pulse-status'),message=$('stock-pulse-message'),tooltip=$('stock-pulse-tooltip');
// Fixed series order and hues (validated palette; gray is the neutral fold for "Other").
const SERIES=[['claimed','Claimed','#2a78d6'],['airdrop','Airdrop','#eb6834'],['received','Received','#1baf7a'],['sent','Sent','#eda100'],['distributed','Distributed','#e87ba4'],['swap','Verified swap','#008300'],['other','Other / unverified','#8a8987']];
const MECHANISM={claim:['Claim contracts','#2a78d6'],airdrop:['Airdrop sprays','#eb6834'],transfer:['Plain transfers','#1baf7a'],distribution:['Protocol distributions','#e87ba4'],swap:['DEX swaps','#008300'],unverified:['Unverified','#8a8987']};
const NS='http://www.w3.org/2000/svg';
let current=null,hours=6,pending=false,controller=null,lastError=null,requestId=0;
const finite=v=>typeof v==='number'&&Number.isFinite(v);
const money=v=>finite(v)?v.toLocaleString('en-US',{style:'currency',currency:'USD',maximumFractionDigits:v<1?4:0}):'—';
const count=v=>finite(v)?v.toLocaleString('en-US'):'—';
const time=v=>finite(v)?window.desktopPreferences.formatDate(v*1000,{timeOnly:true}):'—';
const pct=v=>finite(v)?`${v>0?'+':''}${v.toFixed(2)}%`:'—';
const nice=max=>{if(!(max>0))return 1;const p=10**Math.floor(Math.log10(max)),n=max/p;return (n<=1?1:n<=2?2:n<=5?5:10)*p;};
function svg(tag,attrs={},parent){const el=document.createElementNS(NS,tag);for(const [k,v] of Object.entries(attrs))el.setAttribute(k,String(v));if(parent)parent.append(el);return el;}
function label(parent,x,y,content,cls='',anchor='start'){const t=svg('text',{x,y,'text-anchor':anchor,class:cls},parent);t.textContent=content;return t;}
function el(tag,cls,textContent){const e=document.createElement(tag);if(cls)e.className=cls;if(textContent!==undefined)e.textContent=textContent;return e;}
function table(id,head,rows){const t=$(id);t.replaceChildren(...[...t.children].filter(c=>c.tagName==='CAPTION'));const thead=el('thead'),tr=el('tr');for(const h of head){const th=el('th',typeof h==='object'?h.cls:'',typeof h==='object'?h.text:h);th.scope='col';tr.append(th);}thead.append(tr);const tbody=el('tbody');for(const row of rows){const r=el('tr');row.forEach((cell,i)=>{r.append(el('td',typeof head[i]==='object'?head[i].cls:'',cell));});tbody.append(r);}t.append(thead,tbody);}
function legend(id,entries){const ul=$(id);ul.replaceChildren();for(const [name,color,value] of entries){const li=el('li');const sw=el('span','pulse-swatch');sw.style.background=color;li.append(sw,el('span','',name));if(value!==undefined)li.append(el('span','pulse-legend-value',value));ul.append(li);}}
// One tooltip for every chart: values lead, series keyed by a swatch; positioned inside .pulse-charts.
function showTip(target,lines){tooltip.replaceChildren();for(const [value,name,color] of lines){const row=el('div','pulse-tip-row');if(color){const sw=el('span','pulse-swatch');sw.style.background=color;row.append(sw);}row.append(el('strong','',value),el('span','',name));tooltip.append(row);}
  tooltip.hidden=false;const host=tooltip.parentElement.getBoundingClientRect(),box=target.getBoundingClientRect();
  let left=box.left-host.left+box.width/2-tooltip.offsetWidth/2,top=box.top-host.top-tooltip.offsetHeight-8;
  left=Math.max(4,Math.min(left,host.width-tooltip.offsetWidth-4));if(top<0)top=box.bottom-host.top+8;tooltip.style.left=`${left}px`;tooltip.style.top=`${top}px`;}
function hideTip(){tooltip.hidden=true;}
function hit(node,lines,ariaLabel){node.setAttribute('tabindex','0');node.setAttribute('role','img');node.setAttribute('aria-label',ariaLabel);for(const ev of ['mouseenter','focus'])node.addEventListener(ev,()=>showTip(node,lines));for(const ev of ['mouseleave','blur'])node.addEventListener(ev,hideTip);}
// One SVG unit is one CSS pixel: the coordinate space is the container's width, so type never scales with panel size.
const plotWidth=id=>Math.max(320,Math.round($(id).clientWidth||560));
function empty(plotId,text){const plot=$(plotId);plot.replaceChildren(el('p','pulse-empty',text));}
function tiles(d){const wrap=$('stock-pulse-tiles');wrap.replaceChildren();const q=d.quotes;
  for(const [name,value,note] of [['Tape events retained',count(d.totals.events),`${count(d.totals.batches)} transactions`],['Claimed',count(d.totals.counts.claimed),`${count(d.totals.mechanisms.claim)} claim batches`],['Airdropped',count(d.totals.counts.airdrop),`${count(d.totals.mechanisms.airdrop)} sprays`],['Estimated USD moved',money(d.totals.usd_known),`${count(d.totals.unpriced)} events unpriced`],['Wallets seen',count(d.totals.wallets),'tracked source wallets'],['Quotes tracked',count(q.tracked),q.as_of?`as of ${time(q.as_of)}`:'no quote history yet']]){
    const tile=el('div','pulse-tile');tile.append(el('span','pulse-tile-label',name),el('strong','pulse-tile-value',value),el('span','pulse-tile-note',note));wrap.append(tile);}}
function rebucket(d){const size=hours<=1?300:hours<=6?900:3600,since=Math.floor(d.window.since/size)*size,end=Math.floor(d.generated_at/size)*size,buckets=new Map();
  for(let ts=since;ts<=end;ts+=size)buckets.set(ts,{ts,counts:Object.fromEntries(SERIES.map(([k])=>[k,0])),usd:Object.fromEntries(SERIES.map(([k])=>[k,0]))});
  for(const b of d.activity){const key=Math.floor(b.ts/size)*size;const target=buckets.get(key);if(!target)continue;for(const [k] of SERIES){target.counts[k]+=b.counts[k]||0;target.usd[k]+=b.usd[k]||0;}}
  return {size,buckets:[...buckets.values()]};}
function activity(d){const {size,buckets}=rebucket(d);const totals=Object.fromEntries(SERIES.map(([k])=>[k,d.totals.counts[k]||0]));
  legend('pulse-activity-legend',SERIES.filter(([k])=>totals[k]>0).map(([k,name,color])=>[name,color,count(totals[k])]));
  table('pulse-activity-table',['Interval start',...SERIES.map(([,name])=>({text:name,cls:'num'})),{text:'Total',cls:'num'}],buckets.filter(b=>SERIES.some(([k])=>b.counts[k]>0)).map(b=>[time(b.ts),...SERIES.map(([k])=>count(b.counts[k])),count(SERIES.reduce((s,[k])=>s+b.counts[k],0))]));
  if(!d.totals.events){empty('pulse-activity-plot','No retained stock activity in this window yet.');return;}
  const W=plotWidth('pulse-activity-plot'),H=260,L=40,R=10,T=18,B=32,plotW=W-L-R,plotH=H-T-B,root=svg('svg',{viewBox:`0 0 ${W} ${H}`,width:W,height:H,class:'pulse-svg',role:'img','aria-label':'Stacked columns of tape events per interval'});
  const max=Math.max(1,...buckets.map(b=>SERIES.reduce((s,[k])=>s+b.counts[k],0))),step=nice(max/4),top=Math.ceil(max/step)*step,y=v=>T+plotH-(v/top)*plotH;
  for(let v=0;v<=top;v+=step){svg('line',{x1:L,x2:W-R,y1:y(v),y2:y(v),class:'pulse-grid'},root);label(root,L-6,y(v)+4,count(v),'pulse-axis','end');}
  const col=plotW/buckets.length,bar=Math.max(3,Math.min(34,col*0.78)),ranked=[...buckets].sort((a,b)=>SERIES.reduce((s,[k])=>s+b.counts[k],0)-SERIES.reduce((s,[k])=>s+a.counts[k],0)).slice(0,3);
  buckets.forEach((b,i)=>{const x=L+i*col+(col-bar)/2;let base=y(0);const total=SERIES.reduce((s,[k])=>s+b.counts[k],0);
    for(const [k,,color] of SERIES){const v=b.counts[k];if(!v)continue;const h=(v/top)*plotH,gap=h>3?2:0;svg('rect',{x,y:base-h+gap,width:bar,height:Math.max(0.5,h-gap),fill:color,rx:1},root);base-=h;}
    if(total&&ranked.includes(b))label(root,x+bar/2,y(total)-4,count(total),'pulse-value','middle');
    const g=svg('rect',{x:L+i*col,y:T,width:col,height:plotH,fill:'transparent',class:'pulse-hit'},root);
    hit(g,[[`${time(b.ts)} – ${time(b.ts+size)}`,'interval'],...SERIES.filter(([k])=>b.counts[k]>0).map(([k,name,color])=>[count(b.counts[k]),`${name}${b.usd[k]?` · ${money(b.usd[k])} est.`:''}`,color]),...(total?[]:[['0','events']])],`${time(b.ts)}: ${total} events`);});
  const ticks=Math.max(2,Math.min(Math.floor(plotW/110),buckets.length));for(let t=0;t<ticks;t++){const i=Math.round(t*(buckets.length-1)/Math.max(1,ticks-1));label(root,L+i*col+col/2,H-10,time(buckets[i].ts),'pulse-axis','middle');}
  $('pulse-activity-plot').replaceChildren(root);}
function stocks(d){const rows=d.stocks.slice(0,10);
  table('pulse-stocks-table',['Stock',{text:'Events',cls:'num'},{text:'Wallets',cls:'num'},{text:'Claimed',cls:'num'},{text:'Airdrop',cls:'num'},{text:'Estimated USD',cls:'num'},'Last activity'],d.stocks.map(s=>[s.symbol,count(s.events),count(s.wallets),count(s.counts.claimed),count(s.counts.airdrop),s.unpriced===s.events?'—':money(s.usd_estimate),time(s.last_ts)]));
  if(!rows.length){empty('pulse-stocks-plot','No stock activity in this window yet.');return;}
  const rowH=26,W=plotWidth('pulse-stocks-plot'),L=58,R=118,H=rows.length*rowH+8,plotW=W-L-R,max=Math.max(1,...rows.map(r=>r.events)),root=svg('svg',{viewBox:`0 0 ${W} ${H}`,width:W,height:H,class:'pulse-svg',role:'img','aria-label':'Horizontal bars of events per stock'});
  rows.forEach((r,i)=>{const yy=4+i*rowH,w=Math.max(3,plotW*r.events/max);label(root,L-8,yy+17,r.symbol,'pulse-axis pulse-strong','end');svg('rect',{x:L,y:yy+5,width:w,height:16,fill:'#2a78d6',rx:1},root);
    label(root,L+w+6,yy+17,`${count(r.events)} · ${r.unpriced===r.events?'unpriced':money(r.usd_estimate)}`,'pulse-value');
    const g=svg('rect',{x:0,y:yy,width:W,height:rowH,fill:'transparent',class:'pulse-hit'},root);
    hit(g,[[count(r.events),`${r.symbol} events`,'#2a78d6'],[count(r.wallets),'wallets'],[r.unpriced===r.events?'—':money(r.usd_estimate),`estimated USD${r.unpriced?` · ${count(r.unpriced)} unpriced`:''}`],...SERIES.filter(([k])=>r.counts[k]>0).map(([k,name,color])=>[count(r.counts[k]),name,color])],`${r.symbol}: ${r.events} events`);});
  $('pulse-stocks-plot').replaceChildren(root);}
function flow(d){const left=new Map(),right=new Map(),links=[];const topStocks=new Set(d.stocks.slice(0,7).map(s=>s.token));
  for(const f of d.flows){const stock=topStocks.has(f.token)?f.symbol:'Other stocks';left.set(f.mechanism,(left.get(f.mechanism)||0)+f.events);right.set(stock,(right.get(stock)||0)+f.events);
    const existing=links.find(l=>l.mechanism===f.mechanism&&l.stock===stock);if(existing){existing.events+=f.events;existing.wallets+=f.wallets;}else links.push({mechanism:f.mechanism,stock,events:f.events,wallets:f.wallets});}
  legend('pulse-flow-legend',Object.entries(MECHANISM).filter(([k])=>left.has(k)).map(([k,[name,color]])=>[name,color,count(left.get(k))]));
  table('pulse-flow-table',['Mechanism','Stock',{text:'Events',cls:'num'},{text:'Wallets',cls:'num'}],d.flows.map(f=>[MECHANISM[f.mechanism]?.[0]||f.mechanism,f.symbol,count(f.events),count(f.wallets)]));
  if(!links.length){empty('pulse-flow-plot','Receipt evidence will draw ribbons here once rows are checked.');return;}
  const W=plotWidth('pulse-flow-plot'),H=320,pad=12,gap=10,order=Object.keys(MECHANISM).filter(k=>left.has(k)),stocksOrder=[...right.keys()].sort((a,b)=>(a==='Other stocks')-(b==='Other stocks')||right.get(b)-right.get(a));
  const total=Math.max([...left.values()].reduce((a,b)=>a+b,0),1),scale=(H-2*pad-gap*Math.max(order.length,stocksOrder.length)-1)/total;
  const place=(keys,map)=>{let yy=pad;const pos=new Map();for(const k of keys){const h=Math.max(6,map.get(k)*scale);pos.set(k,{y:yy,h,cursor:0});yy+=h+gap;}return pos;};
  const lp=place(order,left),rp=place(stocksOrder,right),root=svg('svg',{viewBox:`0 0 ${W} ${H}`,width:W,height:H,class:'pulse-svg',role:'img','aria-label':'Ribbons from mechanisms to stocks'}),x0=Math.round(W*0.3),x1=Math.round(W*0.7);
  for(const k of order){const p=lp.get(k);svg('rect',{x:x0-10,y:p.y,width:10,height:p.h,fill:MECHANISM[k][1]},root);label(root,x0-16,p.y+p.h/2+4,`${MECHANISM[k][0]} · ${count(left.get(k))}`,'pulse-axis pulse-strong','end');}
  for(const k of stocksOrder){const p=rp.get(k);svg('rect',{x:x1,y:p.y,width:10,height:p.h,fill:'#52514e'},root);label(root,x1+16,p.y+p.h/2+4,`${k} · ${count(right.get(k))}`,'pulse-axis pulse-strong');}
  links.sort((a,b)=>b.events-a.events);
  for(const l of links){const a=lp.get(l.mechanism),b=rp.get(l.stock),w=Math.max(1.5,l.events*scale),ya=a.y+a.cursor+w/2,yb=b.y+b.cursor+w/2;a.cursor+=w;b.cursor+=w;
    const bend=Math.round((x1-x0)*0.45);const path=svg('path',{d:`M ${x0} ${ya} C ${x0+bend} ${ya}, ${x1-bend} ${yb}, ${x1} ${yb}`,stroke:MECHANISM[l.mechanism][1],'stroke-width':w,fill:'none',class:'pulse-ribbon'},root);
    hit(path,[[count(l.events),`${MECHANISM[l.mechanism][0]} → ${l.stock}`,MECHANISM[l.mechanism][1]],[count(l.wallets),'wallets']],`${MECHANISM[l.mechanism][0]} to ${l.stock}: ${l.events} events`);}
  $('pulse-flow-plot').replaceChildren(root);}
function spark(points){const W=120,H=28,root=svg('svg',{viewBox:`0 0 ${W} ${H}`,class:'pulse-spark','aria-hidden':'true'});if(points.length<2)return root;
  const xs=points.map(p=>p[0]),ys=points.map(p=>p[1]),minX=Math.min(...xs),maxX=Math.max(...xs),minY=Math.min(...ys),maxY=Math.max(...ys);
  const px=x=>maxX===minX?W/2:2+(x-minX)/(maxX-minX)*(W-4),py=y=>maxY===minY?H/2:H-3-(y-minY)/(maxY-minY)*(H-6);
  svg('polyline',{points:points.map(p=>`${px(p[0]).toFixed(1)},${py(p[1]).toFixed(1)}`).join(' '),fill:'none',stroke:'#2a78d6','stroke-width':2,'stroke-linejoin':'round'},root);
  const last=points.at(-1);svg('circle',{cx:px(last[0]),cy:py(last[1]),r:3,fill:'#2a78d6',stroke:'#fff','stroke-width':2},root);return root;}
function quotes(d){const t=$('pulse-quotes-table');t.replaceChildren(...[...t.children].filter(c=>c.tagName==='CAPTION'));const q=d.quotes,rows=[...q.gainers.map(r=>({...r,side:'up'})),...q.losers.map(r=>({...r,side:'down'}))];
  const thead=el('thead'),hr=el('tr');for(const [h,cls] of [['Stock',''],['Trend',''],['From → to','num'],['Change','num']]){const th=el('th',cls,h);th.scope='col';hr.append(th);}thead.append(hr);t.append(thead);
  const tbody=el('tbody');
  if(!rows.length){const tr=el('tr'),td=el('td','stock-empty',q.tracked?'Quotes have not moved yet in this window.':'Quote history builds while the server runs; one point per refresh.');td.colSpan=4;tr.append(td);tbody.append(tr);}
  for(const r of rows){const tr=el('tr');const sym=el('td');sym.append(el('span','stock-symbol',r.symbol),el('span','stock-detail',`${count(r.points)} quotes · since ${time(r.from_ts)}`));const tc=el('td');tc.append(spark(r.series));
    const ch=el('td','num');const dot=el('span','pulse-dot');dot.style.background=r.side==='up'?'#2a78d6':'#e34948';ch.append(dot,el('span',r.side==='up'?'positive':'negative',pct(r.change_pct)));
    tr.append(sym,tc,el('td','num',`${money(r.first_usd)} → ${money(r.last_usd)}`),ch);tbody.append(tr);}
  t.append(tbody);const note=el('caption','sr-only','Largest quote moves in the window');t.prepend(note);}
function batches(d){const t=$('pulse-batches-table');t.replaceChildren();const cap=el('caption','sr-only','Recent transactions moving stock tokens');t.append(cap);
  const thead=el('thead'),hr=el('tr');for(const [h,cls] of [['Time',''],['Mechanism',''],['Stocks',''],['Tape rows','num'],['Recipients','num'],['Estimated USD','num'],['Transaction','']]){const th=el('th',cls,h);th.scope='col';hr.append(th);}thead.append(hr);t.append(thead);
  const tbody=el('tbody');if(!d.batches.length){const tr=el('tr'),td=el('td','stock-empty','No batches in this window yet.');td.colSpan=7;tr.append(td);tbody.append(tr);}
  for(const b of d.batches.slice(0,15)){const tr=el('tr');const m=el('td');const sw=el('span','pulse-swatch');sw.style.background=MECHANISM[b.mechanism]?.[1]||'#8a8987';m.append(sw,el('span','',MECHANISM[b.mechanism]?.[0]||b.mechanism));
    const link=el('td');const a=el('a','',`${b.tx.slice(0,10)}… ↗`);a.href=`https://robinhoodchain.blockscout.com/tx/${b.tx}`;a.target='_blank';a.rel='noopener noreferrer';link.append(a);
    tr.append(el('td','',time(b.ts)),m,el('td','',b.stocks.join(', ')),el('td','num',count(b.rows)),el('td','num',b.recipient_count===null?'—':count(b.recipient_count)),el('td','num',b.unpriced===b.rows?'—':money(b.usd_estimate)),link);tbody.append(tr);}
  t.append(tbody);}
function render(){if(!current)return;const d=current;tiles(d);activity(d);stocks(d);flow(d);quotes(d);batches(d);
  status.textContent=`${lastError?'Delayed':'Updating every 15s'} · window ${hours}h · ${count(d.totals.events)} events retained${d.window.collecting_since?` · collecting since ${time(d.window.collecting_since)}`:''} · updated ${time(d.generated_at)}${lastError?` · ${lastError}`:''}`;}
async function load(force=false){if(view.hidden||document.hidden||pending&&!force)return;if(force)controller?.abort();const id=++requestId;controller=new AbortController();pending=true;const active=controller;const timeout=setTimeout(()=>active.abort(),12000);
  try{const r=await fetch(`/api/stocks/pulse?hours=${hours}`,{cache:'no-store',signal:active.signal});if(!r.ok)throw Error(`Dashboard request failed (${r.status})`);const data=await r.json();
    if(data.schema!=='stock-pulse/v1'||data.chain_id!==4663||!Array.isArray(data.activity)||!Array.isArray(data.stocks)||!Array.isArray(data.flows)||!Array.isArray(data.batches)||!data.totals||!data.quotes)throw Error('Invalid dashboard data');
    if(id!==requestId)return;current=data;lastError=null;message.hidden=true;render();}
  catch(error){if(id!==requestId)return;lastError=error.name==='AbortError'?'Request timed out':error.message;message.hidden=false;message.textContent=`${lastError}. ${current?'Showing the last successful data.':'The dashboard could not be loaded.'}`;if(current)render();else status.textContent='Dashboard unavailable';}
  finally{clearTimeout(timeout);if(id===requestId)pending=false;}}
for(const button of view.querySelectorAll('.pulse-range [data-hours]'))button.addEventListener('click',()=>{hours=Number(button.dataset.hours);for(const b of view.querySelectorAll('.pulse-range [data-hours]'))b.setAttribute('aria-pressed',String(b===button));void load(true);});
$('stock-pulse-refresh').addEventListener('click',()=>void load(true));
window.addEventListener('stock-view-change',event=>{if(event.detail==='pulse')void load();});
window.addEventListener('desktop-preferences-change',render);
let resizeTimer=null;window.addEventListener('resize',()=>{if(view.hidden)return;clearTimeout(resizeTimer);resizeTimer=setTimeout(render,150);});
document.addEventListener('visibilitychange',()=>{if(!document.hidden)void load();});
setInterval(()=>void load(),15000);
if(!view.hidden)void load();
