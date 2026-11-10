// Compare observed trade identities; this never mutates a recording or simulates fills.
export function auditReplayOverlap({fills,events,coin,start,end}) {
  if (!Array.isArray(fills)||!Array.isArray(events)||!/^#[0-9]+$/.test(coin)||!Number.isFinite(start)||!Number.isFinite(end)||start>=end) throw Error('A coin and ordered millisecond window are required');
  const key=(time,id)=>`${time}:${String(id)}`;
  const recorded=events.filter(e=>e?.type==='trade'&&e.market?.coin===coin&&Number.isFinite(e.trade?.time)&&e.trade.time>=start&&e.trade.time<end&&e.trade.id!=null);
  const books=events.filter(e=>e?.type==='book'&&e.market?.coin===coin&&Number.isFinite(e.time)&&e.time>=start&&e.time<end);
  const trades=fills.filter(r=>r?.coin===coin&&r.crossed===true&&['Buy','Sell'].includes(r.dir)&&r.timestamp instanceof Date&&Number.isFinite(r.timestamp.getTime())&&r.timestamp.getTime()>=start&&r.timestamp.getTime()<end&&r.tid!=null);
  const index=new Map();for(const event of recorded){const k=key(event.trade.time,event.trade.id);if(!index.has(k))index.set(k,[]);index.get(k).push(event.trade);}
  let matched=0,priceMismatch=0,sizeMismatch=0,sideMismatch=0;const sourceKeys=new Set(),sourceIds=new Set();
  for(const fill of trades){const k=key(fill.timestamp.getTime(),fill.tid);sourceKeys.add(k);sourceIds.add(String(fill.tid));const candidates=index.get(k);if(!candidates)continue;matched++;const trade=candidates[0];if(trade.price!==fill.price)priceMismatch++;if(trade.size!==fill.size)sizeMismatch++;if(trade.side!==(fill.side==='buy'?'B':fill.side==='sell'?'A':null))sideMismatch++;}
  const unmatched=[...index.entries()].filter(([k])=>!sourceKeys.has(k));
  const directions=new Map();
  for(const fill of fills){if(fill?.coin!==coin||fill.crossed!==true||!(fill.timestamp instanceof Date)||!Number.isFinite(fill.timestamp.getTime())||fill.timestamp.getTime()<start||fill.timestamp.getTime()>=end||fill.tid==null)continue;const k=key(fill.timestamp.getTime(),fill.tid);if(!directions.has(k))directions.set(k,new Set());directions.get(k).add(fill.dir);}
  const classification={split_outcome:0,merge_outcome:0,other_source_direction:0,ambiguous:0,not_in_source:0};
  for(const [k] of unmatched){const values=directions.get(k);if(!values)classification.not_in_source++;else if(values.size!==1)classification.ambiguous++;else if(values.has('Split Outcome'))classification.split_outcome++;else if(values.has('Merge Outcome'))classification.merge_outcome++;else classification.other_source_direction++;}
  const timeline=events.filter(e=>e?.market?.coin===coin&&['book','start','disconnect'].includes(e.type)&&Number.isFinite(e.time)&&e.time>=start&&e.time<end).sort((a,b)=>a.time-b.time);
  let cursor=start,freshUntil=start,connected=true,freshMs=0,validBooks=0,invalidBooks=0;
  for(const event of timeline){if(connected)freshMs+=Math.max(0,Math.min(event.time,freshUntil)-cursor);cursor=event.time;
    if(event.type==='disconnect'){connected=false;freshUntil=cursor;}
    else if(event.type==='start'){connected=true;freshUntil=cursor;}
    else {const b=event.book,valid=b?.bid>0&&b?.ask<1&&b.bid<b.ask&&Number.isFinite(b.timestamp)&&b.timestamp>0;if(valid)validBooks++;else invalidBooks++;freshUntil=connected&&valid?cursor+15000:cursor;}}
  if(connected)freshMs+=Math.max(0,Math.min(end,freshUntil)-cursor);
  const hours=new Map();for(const [side,items,timeOf] of [['source',trades,r=>r.timestamp.getTime()],['recorded',recorded,r=>r.trade.time]])for(const item of items){const hour=Math.floor(timeOf(item)/3600000)*3600000,row=hours.get(hour)||{hour,source:0,recorded:0};row[side]++;hours.set(hour,row);}
  return {coin,start,end,source_taker_fills:trades.length,recorded_trade_events:recorded.length,recorded_unique_trades:index.size,book_events:books.length,matched_source_fills:matched,unmatched_recorded_unique:unmatched.length,unmatched_classification:classification,unmatched_recorded_with_same_id:unmatched.filter(([,values])=>sourceIds.has(String(values[0].id))).length,price_mismatches:priceMismatch,size_mismatches:sizeMismatch,side_mismatches:sideMismatch,book_coverage:{valid_books:validBooks,invalid_books:invalidBooks,fresh_ms:freshMs,window_ms:end-start},hours:[...hours.values()].sort((a,b)=>a.hour-b.hour),note:'Matching uses exchange timestamp and trade ID. Book freshness is a zero-latency upper bound from valid snapshots inside the window, respecting disconnects; it is not queue or fill evidence.'};
}
