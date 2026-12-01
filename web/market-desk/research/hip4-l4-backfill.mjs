import {readdir,readFile} from 'node:fs/promises';
import {createHash} from 'node:crypto';
import {gunzipSync} from 'node:zlib';
import {join} from 'node:path';

// Reconstruct only gaps whose source endpoints and complete order-level replay agree.
export async function backfillL4({directory,market,books}) {
  if(!directory)return {books:[],receipts:[],intervals:[],rejected:0};
  const entries=(await readdir(directory)).filter(n=>n.startsWith(`l4-orderdata-${market.id}-`)&&n.endsWith('.json.gz')).sort(),ordered=books.slice().sort((a,b)=>a.at-b.at),byTime=new Map(ordered.map(b=>[b.at,b])),next=new Map(ordered.slice(0,-1).map((b,i)=>[b.at,ordered[i+1].at])),output=[],receipts=[],intervals=[];let rejected=0;
  const snapshot=s=>{if(s?.coin!==market.coin||!Number.isSafeInteger(s.last_block_number)||!Array.isArray(s.bids)||!Array.isArray(s.asks)||s.bid_count!==s.bids.length||s.ask_count!==s.asks.length)throw Error('Invalid L4 snapshot');const map=new Map();for(const [side,rows] of [['B',s.bids],['A',s.asks]])for(const x of rows){if(!Number.isSafeInteger(x.oid)||x.side!==side||!(x.price>0&&x.price<1)||!(x.size>0)||map.has(x.oid))throw Error('Invalid L4 order');map.set(x.oid,{side,price:x.price,size:x.size});}return map;};
  const top=map=>{const rows=side=>{const levels=new Map();for(const x of map.values())if(x.side===side&&x.size>0)levels.set(x.price,(levels.get(x.price)||0)+x.size);return [...levels].sort((a,b)=>side==='B'?b[0]-a[0]:a[0]-b[0]);};const b=rows('B')[0],a=rows('A')[0];if(!b||!a||b[0]>=a[0])throw Error('Invalid reconstructed book');return {bid:b[0],bidSize:b[1],ask:a[0],askSize:a[1]};};
  const apply=(map,d)=>{if(!Number.isSafeInteger(d.oid)||!Number.isSafeInteger(d.block_number)||!Number.isSafeInteger(d.seq))throw Error('Invalid L4 diff');const old=map.get(d.oid);if(d.diff_type==='remove'){if(!old)throw Error('Missing L4 order');map.delete(d.oid);return;}if(!['new','update'].includes(d.diff_type)||!['A','B'].includes(d.side)||!(d.price>0&&d.price<1)||!Number.isFinite(d.new_size)||d.new_size<0||(d.diff_type==='new'&&(old||d.new_size===0))||(d.diff_type==='update'&&(!old||old.side!==d.side||old.price!==d.price)))throw Error('Invalid L4 transition');map.set(d.oid,{side:d.side,price:d.price,size:d.new_size});};
  for(const file of entries)try{
    const raw=await readFile(join(directory,file));if(raw.length>16*1024**2)throw Error('L4 file too large');const x=JSON.parse(gunzipSync(raw,{maxOutputLength:128*1024**2})),g=x.gap,start=byTime.get(g?.start),end=byTime.get(g?.end);
    if(g?.id!==market.id||g.market?.coin!==market.coin||!start||!end||g.end<=g.start||next.get(g.start)!==g.end||!Array.isArray(x.diffs)||x.diffs.length>500000||Date.parse(x.start?.timestamp)!==g.start||Date.parse(x.end?.timestamp)!==g.end)throw Error('L4 gap identity mismatch');
    const initial=snapshot(x.start),expected=snapshot(x.end),from=top(initial),to=top(expected);if(from.bid!==start.bid||from.ask!==start.ask||from.bidSize!==start.bidSize||from.askSize!==start.askSize||to.bid!==end.bid||to.ask!==end.ask||to.bidSize!==end.bidSize||to.askSize!==end.askSize)throw Error('L4 boundaries disagree with recorded books');
    const work=new Map(initial),generated=[];let prev=g.start,block=x.start.last_block_number,seq=-1,index=0;
    for(const d of x.diffs){const t=typeof d.timestamp==='string'?Date.parse(d.timestamp):d.timestamp;if(!Number.isFinite(t)||t<prev||t>g.end||d.block_number<=x.start.last_block_number||d.block_number>x.end.last_block_number||d.block_number<block||(d.block_number===block&&d.seq<=seq))throw Error('L4 diff chronology invalid');apply(work,d);prev=t;block=d.block_number;seq=d.seq;}
    if(work.size!==expected.size||[...work].some(([id,o])=>{const e=expected.get(id);return !e||o.side!==e.side||o.price!==e.price||Math.abs(o.size-e.size)>=1e-8;}))throw Error('L4 ending snapshot mismatch');
    const rolling=new Map(initial);for(let t=g.start+5000;t<g.end;t+=5000){while(index<x.diffs.length&&(typeof x.diffs[index].timestamp==='string'?Date.parse(x.diffs[index].timestamp):x.diffs[index].timestamp)<=t)apply(rolling,x.diffs[index++]);generated.push({type:'book',at:t,...top(rolling),origin:'l4-reconstructed',validation_end:g.end});}
    output.push(...generated);receipts.push({start:g.start,end:g.end,books:generated.length,sha256:createHash('sha256').update(raw).digest('hex')});intervals.push({start:g.start,end:g.end,orders:[...x.start.bids,...x.start.asks],diffs:x.diffs.map(d=>({...d,at:typeof d.timestamp==='string'?Date.parse(d.timestamp):d.timestamp}))});
  }catch{rejected++;}
  return {books:output,receipts,intervals,rejected};
}
