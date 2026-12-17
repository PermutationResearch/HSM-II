// Matched, keyless research simulation. Inputs must be one classified contract and a pre-frozen wallet cohort.
export function trainWalletSignals(events,{split,horizonMs=60000,minSamples=5,availabilityDelayMs=0}={}) {
  if(!Array.isArray(events)||!Number.isFinite(split)||!Number.isFinite(horizonMs)||horizonMs<=0||!Number.isFinite(availabilityDelayMs)||availabilityDelayMs<0||!Number.isSafeInteger(minSamples)||minSamples<1)throw Error('Invalid training inputs');
  const books=events.filter(e=>e.type==='book'&&Number.isFinite(e.at)&&e.bid>0&&e.ask<1&&e.bid<e.ask).sort((a,b)=>a.at-b.at), stats=new Map();
  const asOf=t=>{let lo=0,hi=books.length;while(lo<hi){const m=(lo+hi)>>>1;if(books[m].at<=t)lo=m+1;else hi=m;}const b=books[lo-1];return b&&t-b.at<=15000?b:null;};
  for(const e of events){if(e.type!=='trade'||!Number.isFinite(e.at)||e.at+horizonMs+availabilityDelayMs>=split||typeof e.wallet!=='string'||!e.wallet||!['buy','sell'].includes(e.side))continue;
    const a=asOf(e.at-1),b=asOf(e.at+horizonMs);if(!a||!b)continue;
    const score=(e.side==='buy'?1:-1)*((b.bid+b.ask-a.bid-a.ask)/2),v=stats.get(e.wallet)||{n:0,sum:0};v.n++;v.sum+=score;stats.set(e.wallet,v);
  }
  const wallets=[...stats].filter(([,v])=>v.n>=minSamples&&v.sum>0).map(([id])=>id);
  return {wallets,samples:[...stats.values()].reduce((n,v)=>n+v.n,0),qualified:wallets.length,split,horizon_ms:horizonMs,min_samples:minSamples};
}
export function replayWalletMaker(events, {start,end,settlement,signalWallets,dataLatencyMs,orderLatencyMs,signalTtlMs,feeBps,fillFraction=1,queueAheadFraction=0,confirmations=1,cancelOnSignal=false,queueMode='reset',l4Intervals=[]}={}) {
  if (!Array.isArray(events) || !Number.isFinite(start) || !Number.isFinite(end) || start>=end || !Number.isFinite(settlement) || settlement<0 || settlement>1 || !Array.isArray(signalWallets) || ![dataLatencyMs,orderLatencyMs,signalTtlMs,feeBps,fillFraction,queueAheadFraction].every(Number.isFinite) || dataLatencyMs<0 || orderLatencyMs<0 || signalTtlMs<=0 || feeBps<0 || fillFraction<0 || fillFraction>1 || queueAheadFraction<0 || queueAheadFraction>1 || !Number.isInteger(confirmations) || confirmations<1 || confirmations>10 || typeof cancelOnSignal!=='boolean'||!['reset','persistent','l4'].includes(queueMode)||!Array.isArray(l4Intervals)) throw Error('Invalid replay inputs');
  const wallets=new Set(signalWallets), timeline=[];
  for(const e of events){
    if(!Number.isFinite(e.at))throw Error('Every event needs a timestamp');
    if(e.at<start||e.at>=end)continue;
    if(e.type==='book'){
      if(!(e.bid>0&&e.ask<1&&e.bid<e.ask))throw Error('Invalid book');
      if(queueAheadFraction>0&&(!Number.isFinite(e.bidSize)||e.bidSize<0||!Number.isFinite(e.askSize)||e.askSize<0))throw Error('Queue scenario requires displayed size on both sides of every book');
      timeline.push({at:e.at,priority:0,kind:'book',e},{at:e.at+dataLatencyMs+orderLatencyMs,priority:3,kind:'quote',e});
    }else if(e.type==='trade'){
      if(!['buy','sell'].includes(e.side)||!Number.isFinite(e.price)||e.price<=0||e.price>=1||!Number.isFinite(e.size)||e.size<=0)throw Error('Invalid trade');
      timeline.push({at:e.at,priority:1,kind:'trade',e});
      if(wallets.has(e.wallet)){timeline.push({at:e.at+dataLatencyMs,priority:2,kind:'signal',e});if(cancelOnSignal)timeline.push({at:e.at+dataLatencyMs+orderLatencyMs,priority:4,kind:'cancel',e});}
    }else throw Error('Unknown event type');
  }
  if(queueMode==='l4')for(const interval of l4Intervals){if(interval.end<=start||interval.start>=end)continue;timeline.push({at:interval.start,priority:-1,kind:'l4start',e:interval},{at:interval.end,priority:-1,kind:'l4end',e:interval});for(const d of interval.diffs)if(d.at<end)timeline.push({at:d.at,priority:2.5,kind:'l4diff',e:d});}
  timeline.sort((a,b)=>a.at-b.at||a.priority-b.priority);
  const model=aware=>({aware,cash:980,yes:20,no:20,bid:null,ask:null,fills:0,fees:0,withheld:0});
  const baseline=model(false), wallet=model(true), models=[baseline,wallet],pendingCancels=new Map();let actual=null,signal=null,l4=null;
  for(const item of timeline){if(item.at>=end)break;const e=item.e;
    if(item.kind==='l4start'){l4=new Map(e.orders.map(o=>[o.oid,{...o}]));for(const m of models)m.bid=m.ask=null;continue;}
    if(item.kind==='l4end'){l4=null;for(const m of models)m.bid=m.ask=null;continue;}
    if(item.kind==='l4diff'){if(l4){if(e.diff_type==='remove')l4.delete(e.oid);else l4.set(e.oid,{oid:e.oid,side:e.side,price:e.price,size:e.new_size});}continue;}
    if(item.at<start)continue;
    if(item.kind==='book'){actual=e;continue;}
    if(item.kind==='signal'){signal={side:e.side,at:item.at,count:signal&&signal.side===e.side&&item.at-signal.at<=signalTtlMs?signal.count+1:1};if(cancelOnSignal&&signal.count>=confirmations){const side=signal.side==='buy'?'ask':'bid';pendingCancels.set(e,{side,quote:wallet[side]});}continue;}
    if(item.kind==='cancel'){const pending=pendingCancels.get(e);pendingCancels.delete(e);if(pending?.quote&&wallet[pending.side]===pending.quote){wallet[pending.side]=null;wallet.withheld++;}continue;}
    if(item.kind==='quote'){
      let l4bid=-Infinity,l4ask=Infinity;if(l4)for(const o of l4.values())if(o.size>0){if(o.side==='B')l4bid=Math.max(l4bid,o.price);else l4ask=Math.min(l4ask,o.price);}
      for(const m of models){const oldBid=m.bid,oldAsk=m.ask;m.bid=m.ask=null;if(!actual||item.at-actual.at>15000||item.at-e.at>15000||(queueMode==='l4'&&!l4))continue;
        const quote=(old,price,size,depth,side)=>{if(queueMode!=='reset'&&old&&old.price===price&&item.at-old.book_at<=15000){old.book_at=e.at;old.size=Math.min(old.size,size);return old;}return {price,size,placed:item.at,book_at:e.at,ahead:queueAheadFraction*(depth||0),...(queueMode==='l4'?{aheadIds:new Set([...l4.values()].filter(o=>o.side===side&&o.price===price).map(o=>o.oid))}:{})};};
        if(e.bid<actual.ask && (queueMode!=='l4'||e.bid<l4ask) && m.cash>=e.bid && m.yes<100)m.bid=quote(oldBid,e.bid,Math.min(20,100-m.yes),e.bidSize,'B');
        if(e.ask>actual.bid && (queueMode!=='l4'||e.ask>l4bid) && m.yes>0)m.ask=quote(oldAsk,e.ask,Math.min(20,m.yes),e.askSize,'A');
        if(m.aware && signal && signal.count>=confirmations && item.at-signal.at<=signalTtlMs){if(signal.side==='buy'&&m.ask){m.ask=null;m.withheld++;}if(signal.side==='sell'&&m.bid){m.bid=null;m.withheld++;}}
      }continue;
    }
    if(item.kind==='trade')for(const m of models){const side=e.side==='buy'?'ask':'bid',q=m[side];if(!q||item.at<=q.placed||item.at-q.book_at>15000||!actual||item.at-actual.at>15000||(side==='ask'?(queueMode!=='reset'?e.price<q.price:e.price<=q.price):(queueMode!=='reset'?e.price>q.price:e.price>=q.price)))continue;
      const ahead=queueMode==='l4'?[...l4.values()].filter(o=>o.side===(side==='ask'?'A':'B')&&(q.aheadIds.has(o.oid)||(side==='ask'?o.price<q.price:o.price>q.price))).reduce((n,o)=>n+o.size,0):q.ahead;
      const remaining=Math.max(0,e.size-ahead);if(queueMode!=='l4')q.ahead=Math.max(0,q.ahead-e.size);
      const size=Math.min(q.size,Math.floor(remaining*fillFraction),side==='bid'?Math.floor(m.cash/(q.price*(1+feeBps/10000))):m.yes);if(size<1)continue;
      const cost=size*q.price,fee=cost*feeBps/10000;m.cash+=(side==='ask'?cost:-cost)-fee;m.yes+=side==='ask'?-size:size;m.fees+=fee;m.fills++;m.bid=m.ask=null;
    }
  }
  const result=m=>({fills:m.fills,fees:m.fees,withheld_quotes:m.withheld,settled_pnl:m.cash+m.yes*settlement+m.no*(1-settlement)-1000});
  return {schema:'hip4-wallet-maker/v1',baseline:result(baseline),wallet_aware:result(wallet),assumptions:{start,end,data_latency_ms:dataLatencyMs,order_latency_ms:orderLatencyMs,signal_ttl_ms:signalTtlMs,fee_bps:feeBps,fill_fraction:fillFraction,queue_ahead_fraction:queueAheadFraction,queue_mode:queueMode,confirmations,cancel_on_signal:cancelOnSignal,cohort_size:wallets.size,starting_cash:1000,initial_pairs:20,quote_size:20,max_yes_shares:100,quote_mode:'recorded touch',max_book_age_ms:15000,expiry_blackout_ms:0},note:'Modeled paper outcomes, not observed fills. Queue priority and cancellations are not reconstructed. There is no loss stop or expiry blackout. Signal wallets must be selected before start using only earlier available data. Exchange timestamps do not establish local receipt time; timing is an explicit scenario.'};
}
