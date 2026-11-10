import {createReadStream} from 'node:fs';
import {readdir,stat} from 'node:fs/promises';
import {join} from 'node:path';
import {createInterface} from 'node:readline';
import {createHash} from 'node:crypto';
import {shadowBookDataset} from './pinechart-shadow-research.mjs';

// Retain connection boundaries and sample only locally received public books.
export async function readShadowHistory(directory,{maxFiles=64,maxBytes=128*1024**2,maxSamples=10000,coin=null}={}) {
 if(!Number.isSafeInteger(maxFiles)||maxFiles<1||maxFiles>64||!Number.isSafeInteger(maxBytes)||maxBytes<1||maxBytes>128*1024**2||!Number.isSafeInteger(maxSamples)||maxSamples<1||maxSamples>10000||(coin!==null&&(typeof coin!=='string'||!/^#\d+$/.test(coin))))throw Error('Invalid shadow history limits or coin');
 const available=(await readdir(directory)).filter(name=>/^shadow-\d+\.jsonl$/.test(name)).sort((a,b)=>Number(b.slice(7,-6))-Number(a.slice(7,-6)));
 const selected=[];let bytes=0,truncated=available.length>maxFiles;
 for(const file of available.slice(0,maxFiles)){const size=(await stat(join(directory,file))).size,remaining=maxBytes-bytes;if(size>remaining){truncated=true;if(remaining>0){selected.push({file,size,start:size-remaining});bytes+=remaining}break}selected.push({file,size,start:0});bytes+=size}
 const connections=[],samples=[];let malformed=0,sampled=0,processed=0,unattributed_books=0;
 // A min-heap keeps the newest local receipt times, even when recordings overlap.
 const earlier=(a,b)=>a.at<b.at||(a.at===b.at&&a.sequence<b.sequence);
 function retain(item){
  if(samples.length<maxSamples){samples.push(item);let i=samples.length-1;while(i>0){const parent=(i-1)>>1;if(!earlier(samples[i],samples[parent]))break;[samples[i],samples[parent]]=[samples[parent],samples[i]];i=parent}return}
  truncated=true;if(!earlier(samples[0],item))return;samples[0]=item;let i=0;
  for(;;){let child=i*2+1;if(child>=samples.length)break;if(child+1<samples.length&&earlier(samples[child+1],samples[child]))child++;if(!earlier(samples[child],samples[i]))break;[samples[i],samples[child]]=[samples[child],samples[i]];i=child}
 }
 for(const {file,size,start} of selected){let active=null,bucket=-1,partial=start>0;processed++;if(!size)continue;
  for await(const line of createInterface({input:createReadStream(join(directory,file),{start,end:size-1}),crlfDelay:Infinity})){
   if(partial){partial=false;continue}
   let e;try{e=JSON.parse(line)}catch{malformed++;continue}
   if(e.type==='start'&&typeof e.coin==='string'&&/^#\d+$/.test(e.coin)&&Number.isFinite(e.time)&&Number.isFinite(e.expiry)&&Number.isFinite(e.target)){
    active={kind:'pinechart_shadow_book',source:'Pinechart Rust shadow public book recording',interval_seconds:300,market:{coin:e.coin,target:e.target,expiry:e.expiry/1000,connection_started_at:e.time/1000},file,rows:[]};bucket=-1;if(coin===null||coin===e.coin)connections.push(active);continue;
   }
   if(e.type==='disconnect'&&active&&e.coin===active.market.coin){active=null;continue}
   if(!active&&e.type==='book'&&typeof e.coin==='string'&&/^#\d+$/.test(e.coin)&&(coin===null||coin===e.coin)){unattributed_books++;continue}
   if(!active||(coin!==null&&coin!==active.market.coin)||e.type!=='book'||e.coin!==active.market.coin||e.data?.coin!==active.market.coin||!Number.isFinite(e.time)||e.time/1000<active.market.connection_started_at||e.time/1000>=active.market.expiry)continue;
   const bid=Number(e.data?.levels?.[0]?.[0]?.px),ask=Number(e.data?.levels?.[1]?.[0]?.px),current=Math.floor(e.time/300000);
   if(!Number.isFinite(bid)||!Number.isFinite(ask)||bid<=0||ask>=1||bid>=ask||current<=bucket)continue;
   bucket=current;retain({at:e.time,sequence:sampled++,connection:active,row:{received_at:e.time/1000,provider_time:Number.isFinite(e.data.time)?e.data.time/1000:null,bid,ask,mid:(bid+ask)/2,spread:ask-bid}});
  }
 }
 for(const sample of samples.sort((a,b)=>a.sequence-b.sequence))sample.connection.rows.push(sample.row);
 return {kind:'pinechart_shadow_history',connections:connections.filter(c=>c.rows.length),sampled_observations:samples.length,files_available:available.length,files_processed:processed,selected_bytes:bytes,malformed_lines:malformed,unattributed_books,truncated,coin};
}
export function shadowHistoryDataset(history){
 if(history?.kind!=='pinechart_shadow_history'||!Array.isArray(history.connections))throw Error('Expected shadow history');
 const {selected_bytes:unusedSelectedBytes,...fingerprintedHistory}=history;
 const rows=[];for(const connection of history.connections){const dataset=shadowBookDataset(connection);for(const row of dataset.rows)rows.push({...row,entity:`${connection.file}:${connection.market.coin}:${connection.market.connection_started_at}`})}
 return {schema:'research-dataset/v1',product:'pinechart_shadow_history',features:[{id:'midpoint',variant:'sampled_book',unit:'binary_price',source:'Pinechart Rust shadow public book recording',warmup:'none'},{id:'spread',variant:'sampled_book',unit:'binary_price',source:'Pinechart Rust shadow public book recording',warmup:'none'}],rows,outcome:{unit:'binary_price_change',description:'Change between locally received midpoint samples in consecutive five-minute buckets of the same connection'},costs:{description:'Fees, spread costs, slippage, queue position and fills are not modeled.',source:'No execution model'},source_coverage:{sampled_observations:rows.length,adjacent_pairs:rows.filter(row=>row.outcome.value!==null).length,connections:history.connections.length,markets:[...new Set(history.connections.map(c=>c.market.coin))],files_available:history.files_available,files_processed:history.files_processed,selected_bytes:history.selected_bytes,malformed_lines:history.malformed_lines,unattributed_books:history.unattributed_books??0,truncated:history.truncated},provenance:{sha256:createHash('sha256').update(JSON.stringify(fingerprintedHistory)).digest('hex'),source_schema:'pinechart-rust-shadow-public-book',availability:'local receipt time'},note:'Pooled exploratory midpoint changes across separate contracts and connections, not fills, execution or portfolio returns. Sampling coverage is not independently verified.'};
}

// A single connection per chart: never join prices across contracts or gaps.
export function shadowHistorySeries(dataset,{entity,evaluated_at,limit=500}){
 if(typeof entity!=='string'||!entity.trim()||entity.length>100||!Number.isFinite(evaluated_at)||evaluated_at>Date.now()/1000||!Number.isSafeInteger(limit)||limit<1||limit>500)throw Error('Provide an exact entity, past evaluation time and limit 1–500');
 const rows=dataset.rows.filter(row=>row.entity===entity&&Number.isFinite(row.at)&&row.at<=evaluated_at&&Number.isFinite(row.facts?.midpoint?.value)&&row.facts.midpoint.available_at<=row.at&&Number.isFinite(row.facts?.spread?.value)&&row.facts.spread.available_at<=row.at).sort((a,b)=>a.at-b.at);
 if(!rows.length)throw Error('No recorded observations for that connection at the evaluation time');
 const selected=rows.slice(-limit),segments=[];for(const row of selected){let segment=segments.at(-1);if(!segment||Math.floor(row.at/300)!==Math.floor(segment.rows.at(-1).at/300)+1){segment={rows:[]};segments.push(segment)}segment.rows.push({at:row.at,midpoint:row.facts.midpoint.value,spread:row.facts.spread.value})}
 return {kind:'pinechart_shadow_series',entity,evaluated_at,total:rows.length,returned:selected.length,truncated:rows.length>selected.length,segments,source:dataset.provenance,note:'Locally received sampled public book midpoints and spreads; not fills, execution or portfolio returns. Each line stops at a missing five-minute bucket.'};
}
