// Public book observations from the independent Rust paper shadow, not fills.
import { createReadStream } from 'node:fs';
import { readdir, stat } from 'node:fs/promises';
import { join } from 'node:path';
import { createInterface } from 'node:readline';

export async function readShadowObservations(directory, { maxBytes=Infinity } = {}) {
  const files=(await readdir(directory)).filter(name=>/^shadow-\d+\.jsonl$/.test(name)).sort((a,b)=>Number(b.slice(7,-6))-Number(a.slice(7,-6)));
  if(!files.length)return {kind:'pinechart_shadow_book',status:'unavailable',rows:[],note:'No local shadow recordings are available.'};
  const path=join(directory,files[0]),size=(await stat(path)).size;
  if(size>maxBytes)throw new Error(`Shadow recording exceeds the configured ${maxBytes} byte size limit`);
  let market=null,connected=false,rows=[],bucket=-1,malformed=0,sampled=0;
  if(size)for await(const line of createInterface({input:createReadStream(path,{start:0,end:size-1}),crlfDelay:Infinity})){
    let e;try{e=JSON.parse(line);}catch{malformed++;continue;}
    if(e.type==='start'&&typeof e.coin==='string'&&/^#\d+$/.test(e.coin)&&Number.isFinite(e.time)&&Number.isFinite(e.expiry)&&Number.isFinite(e.target)){
      market={coin:e.coin,target:e.target,expiry:e.expiry/1000,connection_started_at:e.time/1000};connected=true;rows=[];bucket=-1;sampled=0;continue;
    }
    if(e.type==='disconnect'&&market&&e.coin===market.coin){connected=false;continue;}
    if(!connected||!market||e.type!=='book'||e.coin!==market.coin||e.data?.coin!==market.coin||!Number.isFinite(e.time)||e.time/1000<market.connection_started_at)continue;
    const bid=Number(e.data?.levels?.[0]?.[0]?.px),ask=Number(e.data?.levels?.[1]?.[0]?.px);
    if(!Number.isFinite(bid)||!Number.isFinite(ask)||bid<=0||ask>=1||bid>=ask)continue;
    const current=Math.floor(e.time/300000);if(current<=bucket)continue;bucket=current;
    sampled++;rows.push({received_at:e.time/1000,provider_time:Number.isFinite(e.data.time)?e.data.time/1000:null,bid,ask,mid:(bid+ask)/2,spread:ask-bid});
    if(rows.length>1000)rows.shift();
  }
  return {kind:'pinechart_shadow_book',status:market?(connected?'observed':'disconnected'):'unavailable',source:'Pinechart Rust shadow public book recording',market,interval_seconds:300,rows,coverage:{sampled_observations:sampled,retained_observations:rows.length,omitted_observations:sampled-rows.length,truncated:sampled>rows.length},malformed_lines:malformed,note:'Local receipt timestamps and sampled public book quotes; not fills, execution or a backtest. Coverage across disconnects is not established.'};
}
