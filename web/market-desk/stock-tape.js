const $=id=>document.getElementById(id);
// Tab order and the default view: money flow first, the screener last.
const VIEWS=['flow','pulse','tape','screener'];
const tabs=VIEWS.map(view=>$(`stock-view-${view}`));
const source=$('stock-tape-source'),search=$('stock-tape-search'),side=$('stock-tape-side');
const minSize=$('stock-tape-min-size'),maxSize=$('stock-tape-max-size');
let current=null,paused=false,controller=null,requestId=0,pending=false,lastError=null;
let lastTableKey=null,formatRevision=0;
const finite=v=>typeof v==='number'&&Number.isFinite(v);
const money=v=>finite(v)?v.toLocaleString('en-US',{style:'currency',currency:'USD',maximumFractionDigits:v<1?6:2}):'—';
const time=v=>finite(v)?window.desktopPreferences.formatDate(v*1000,{timeOnly:true}):'—';
const short=v=>v?`${v.slice(0,6)}…${v.slice(-4)}`:'Unknown wallet';
const activities={buy:'BUY',sell:'SELL',received:'RECEIVED',claimed:'CLAIMED',airdrop:'AIRDROP',distributed:'DISTRIBUTED',sent:'SENT',mixed:'IN / OUT',mint:'MINT RECEIVED',burn:'BURNED',unknown:'UNVERIFIED'};
const activityOf=row=>Object.hasOwn(activities,row.activity)?row.activity:'unknown';
// The status line is a live region: rewriting identical text re-announces it, so write only on change.
function setText(node,text){if(node.textContent!==text)node.textContent=text;}
function detail(parent,text){const span=document.createElement('span');span.className='stock-detail';span.textContent=text;parent.append(span);}
function cell(row,text,cls=''){const c=document.createElement('td');c.textContent=text;c.className=cls;row.append(c);return c;}
function link(parent,text,href){const a=document.createElement('a');a.textContent=text;a.href=href;if(href.startsWith('https:')){a.target='_blank';a.rel='noopener noreferrer';}parent.append(a);}
function render(){
  const body=$('stock-tape-body');
  const query=search.value.trim().toLowerCase();
  const min=minSize.value===''?null:minSize.valueAsNumber,max=maxSize.value===''?null:maxSize.valueAsNumber;
  const invalidMin=!minSize.validity.valid,invalidMax=!maxSize.validity.valid;
  const reversed=min!==null&&max!==null&&max<min;
  const sizeError=invalidMin||invalidMax?'Enter a valid non-negative USD size.':reversed?'Maximum size must be at least the minimum size.':'';
  minSize.setAttribute('aria-invalid',String(invalidMin||reversed));maxSize.setAttribute('aria-invalid',String(invalidMax||reversed));
  $('stock-tape-size-error').textContent=sizeError;$('stock-tape-size-error').hidden=!sizeError;
  const sizing=min!==null||max!==null;
  const rows=(current?.rows||[]).filter(row=>!sizeError&&(side.value==='all'||activityOf(row)===side.value)
    &&[row.symbol,row.name,row.token].some(v=>String(v||'').toLowerCase().includes(query))
    &&(!sizing||(finite(row.usd)&&row.usd>=0&&(min===null||row.usd>=min)&&(max===null||row.usd<=max))));
  const tableKey=JSON.stringify([formatRevision,Boolean(current),rows]);
  if(tableKey!==lastTableKey){
  lastTableKey=tableKey;body.replaceChildren();
  for(const trade of rows){
    const tr=document.createElement('tr');
    const activity=activityOf(trade),verified=trade.activity_evidence==='verified-swap'&&['buy','sell'].includes(activity);
    cell(tr,time(trade.ts));cell(tr,activities[activity],verified?(activity==='buy'?'positive':'negative'):'stock-transfer');
    const stock=cell(tr,'');link(stock,trade.symbol,`/verify/${trade.token}`);stock.title=trade.token;
    const unit=cell(tr,money(trade.price_usd),'num'),value=cell(tr,money(trade.usd),'num');
    if(!verified){if(finite(trade.price_usd))detail(unit,'Source estimate');if(finite(trade.usd))detail(value,'Estimated · not spending');}
    const amount=activity==='mixed'?null:finite(trade.movement_amount)?trade.movement_amount:trade.amount;
    const units=cell(tr,finite(amount)?amount.toLocaleString('en-US',{maximumFractionDigits:6}):'—','num');
    if(!verified&&finite(amount))detail(units,finite(trade.movement_amount)?'Receipt amount':'Source reported');
    const trader=cell(tr,'');
    if(trade.wallet)link(trader,trade.handle||short(trade.wallet),`https://robinhoodchain.blockscout.com/address/${trade.wallet}`);else trader.textContent='Unknown wallet';
    const evidence=cell(tr,verified?'Verified swap':trade.activity_evidence==='receipt-distribution'?'Protocol distribution':trade.activity_evidence==='receipt-claim'?'Claim receipt checked':trade.activity_evidence==='receipt-fanout'?'Fan-out receipt checked':trade.activity_evidence==='receipt-transfer'?'Receipt checked':'Not verified');
    // Batch context is shown on the row itself: a receipt shared with 200 other
    // recipients is the single most useful fact about a dust-sized delivery.
    const recipients=!verified&&['received','claimed','airdrop','distributed','mint','mixed'].includes(activity)&&Number.isInteger(trade.recipient_count)&&trade.recipient_count>=1?trade.recipient_count:null;
    if(recipients!==null)detail(evidence,recipients>1?`1 of ${recipients.toLocaleString('en-US')} recipients`:'Only recipient in this transaction');
    const details=document.createElement('details'),summary=document.createElement('summary');summary.textContent='Details';details.append(summary);
    const explanation=document.createElement('p');explanation.textContent=trade.activity_note||'No independent activity evidence.';details.append(explanation);
    if(recipients!==null)detail(details,recipients>1?`This wallet is one of ${recipients.toLocaleString('en-US')} distinct wallets that received ${trade.symbol} in this transaction. A batch delivery is not a trade by itself.`:`This wallet is the only wallet that received ${trade.symbol} in this transaction.`);
    if(trade.reported_side)detail(details,`Source classified this as ${trade.reported_side}.`);
    if(trade.origin==='rhtrenches-public')detail(details,'Trader name supplied by rhtrenches.com; identity not independently verified.');
    evidence.append(details);
    if(trade.flags?.length){const flags=document.createElement('span');flags.className='stock-detail';flags.textContent=trade.flags.join(' · ');evidence.append(flags);}
    link(cell(tr,''),'View ↗',`https://robinhoodchain.blockscout.com/tx/${trade.tx}`);
    body.append(tr);
  }
  if(!rows.length){const tr=document.createElement('tr'),td=cell(tr,current?'No retained stock activity matches this view.':'Waiting for stock activity…','stock-empty');td.colSpan=9;body.append(tr);}
  }
  const stale=lastError||current?.stale||!current?.generated_at||Date.now()/1000-current.generated_at>15;
  setText($('stock-tape-status'),`${paused?'Paused':stale?'Delayed / unavailable':'Updating every 3s'} · ${current?.source_name||(source.value==='reference'?'rhtrenches.com · tracked traders':'Local chain observations')} · ${rows.length} events${current?.newest_trade_at?` · last activity ${time(current.newest_trade_at)}`:''}${lastError?` · ${lastError}`:''}`);
  setText($('stock-tape-note'),(current?.note||'Only officially listed stock contracts enter this tape. Quotes do not create trades.')+(sizing?' Size limits apply to displayed USD values, including labeled estimates; unknown values are hidden.':''));
}
async function load(force=false){
  if(paused||$('stock-tape-view').hidden||document.hidden||pending&&!force)return;
  if(force)controller?.abort();
  const id=++requestId,selected=source.value;
  controller=new AbortController();pending=true;
  const activeController=controller;
  const timeout=setTimeout(()=>activeController.abort(),12000);
  try{
    const r=await fetch(`/api/stocks/tape?source=${selected}`,{cache:'no-store',signal:activeController.signal});
    if(!r.ok)throw Error(`Source request failed (${r.status})`);
    const data=await r.json();
    if(data.schema!=='stock-tape/v1'||data.chain_id!==4663||data.source!==selected||!Array.isArray(data.rows)||data.rows.some(row=>!/^0x[0-9a-f]{40}$/i.test(row.token)||!/^0x[0-9a-f]{64}$/i.test(row.tx)||![null,'buy','sell'].includes(row.side)))throw Error('Invalid stock activity data');
    if(id!==requestId||paused)return;
    current=data;lastError=data.error||null;render();
  }catch(error){if(id===requestId&&!paused){lastError=error.name==='AbortError'?'Request timed out':error.message;render();}}
  finally{clearTimeout(timeout);if(id===requestId)pending=false;}
}
function show(which,push=false){
  if(!VIEWS.includes(which))which=VIEWS[0];
  tabs.forEach((tab,i)=>{const selected=VIEWS[i]===which;tab.setAttribute('aria-selected',String(selected));tab.tabIndex=selected?0:-1;$(tab.getAttribute('aria-controls')).hidden=!selected;});
  if(push)history.pushState(null,'',`${location.pathname}${location.search}#${which}`);
  window.dispatchEvent(new CustomEvent('stock-view-change',{detail:which}));
  if(which==='tape'){render();void load();}
}
tabs.forEach((tab,index)=>{tab.addEventListener('click',()=>show(VIEWS[index],true));tab.addEventListener('keydown',e=>{if(!['ArrowLeft','ArrowRight','Home','End'].includes(e.key))return;e.preventDefault();const next=e.key==='Home'?0:e.key==='End'?VIEWS.length-1:(index+(e.key==='ArrowRight'?1:VIEWS.length-1))%VIEWS.length;tabs[next].focus();show(VIEWS[next],true);});});
source.addEventListener('change',()=>{controller?.abort();requestId++;pending=false;current=null;lastError=null;render();void load(true);});
search.addEventListener('input',render);side.addEventListener('change',render);
minSize.addEventListener('input',render);maxSize.addEventListener('input',render);
$('stock-tape-pause').addEventListener('click',()=>{paused=!paused;controller?.abort();requestId++;pending=false;$('stock-tape-pause').textContent=paused?'Resume':'Pause';$('stock-tape-pause').setAttribute('aria-pressed',String(paused));render();if(!paused)void load(true);});
const viewFromHash=()=>VIEWS.find(view=>location.hash===`#${view}`)||VIEWS[0];
window.addEventListener('popstate',()=>show(viewFromHash()));
window.addEventListener('desktop-preferences-change',()=>{formatRevision++;render();});
document.addEventListener('visibilitychange',()=>{if(!document.hidden)void load();});
search.value=new URLSearchParams(location.search).get('stock')||'';
show(viewFromHash());
setInterval(()=>{if(!document.hidden&&!$('stock-tape-view').hidden){render();void load();}},3000);
