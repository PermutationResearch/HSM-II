import {readFile,stat} from 'node:fs/promises';
import {createHash} from 'node:crypto';
import {pathToFileURL} from 'node:url';
import {gunzipSync,zstdDecompressSync} from 'node:zlib';
import {trainWalletSignals,replayWalletMaker} from './hip4-wallet-maker.mjs';

// The operator supplies the fixed recording, matching shards and reader, never the model.
export async function studyWalletMaker({recording,shards,readerPath,split,dataLatencyMs,orderLatencyMs,signalTtlMs,feeBps,fillFraction=1,sensitivity=false}) {
  if(!recording||!readerPath||!Array.isArray(shards)||!shards.length||shards.length>16)throw Error('Classified maker recording, matching Ironflow shards and Parquet reader are not configured');
  if(!Number.isSafeInteger(split))throw Error('A fixed holdout split in milliseconds is required');
  const size=await stat(recording);if(!size.isFile()||size.size>16*1024**2)throw Error('Recording must be a file up to 16 MiB');
  const bytes=await readFile(recording), digest=x=>createHash('sha256').update(x).digest('hex'), text=recording.endsWith('.gz')?gunzipSync(bytes,{maxOutputLength:64*1024**2}).toString('utf8'):bytes.toString('utf8');
  const lines=text.trim().split('\n');if(lines.length>150000)throw Error('Recording exceeds 150,000 events');
  const recorded=lines.map(JSON.parse),begin=recorded.find(e=>e.type==='start'&&e.source==='0xArchive'),receipt=begin?.archiveTradeClassificationEvidence,market=begin?.market;
  if(begin?.archiveTradeClassification!=='direction-v1'||!receipt||!market||!/^#\d+$/.test(market.coin)||!Number.isFinite(market.expiry)||split<=begin.requestedStart||split>=market.expiry)throw Error('A classified single-contract recording and an interior holdout split are required');
  if(receipt.source_trade_identities_missing_from_recording!==0)throw Error('Recording is missing classified source trade identities');
  const settled=recorded.find(e=>e.type==='settlement'&&e.time>=market.expiry&&Number.isFinite(e.fraction)&&e.fraction>=0&&e.fraction<=1);if(!settled)throw Error('Confirmed recording settlement is unavailable');
  const reader=await import(pathToFileURL(readerPath).href),wallets=new Map(),hashes=[];
  for(const path of shards){const info=await stat(path);if(!info.isFile()||info.size>32*1024**2)throw Error('Each shard must be a file up to 32 MiB');const raw=await readFile(path),hash=digest(raw);hashes.push(hash);
    const rows=await reader.parquetReadObjects({file:await reader.asyncBufferFromFile(path),columns:['coin','timestamp','dir','crossed','tid','address'],compressors:{ZSTD:zstdDecompressSync}});
    for(const x of rows){if(x.coin!==market.coin||x.crossed!==true||!['Buy','Sell'].includes(x.dir)||!(x.timestamp instanceof Date))continue;const key=`${x.timestamp.getTime()}:${String(x.tid)}`;if(!wallets.has(key))wallets.set(key,new Set());if(typeof x.address==='string'&&x.address)wallets.get(key).add(x.address);}
  }
  const expected=receipt.shards?.map(x=>x.sha256).sort();if(!expected||JSON.stringify([...hashes].sort())!==JSON.stringify(expected))throw Error('Shard hashes do not match the classification receipt');
  const events=[],times=[];let joined=0;
  for(const e of recorded){if(e.market?.id!==market.id||e.market?.coin!==market.coin)throw Error('Recording mixes contracts');if(e.type==='disconnect')throw Error('Recording contains a disconnect; this replay cannot establish safe quote state');
    if(e.type==='book'){const b=e.levels?.[0]?.[0],a=e.levels?.[1]?.[0],size=(level,price)=>level&&level.sz!==null&&level.sz!==undefined&&String(level.sz).trim()!==''&&Number(level.px)===price?Number(level.sz):NaN;events.push({type:'book',at:e.time,bid:e.book.bid,ask:e.book.ask,bidSize:size(b,e.book.bid),askSize:size(a,e.book.ask)});times.push(e.time);}
    if(e.type==='trade'){const t=e.trade,a=wallets.get(`${t.time}:${String(t.id)}`);if(e.time!==t.time||!a||a.size!==1||!['B','A'].includes(t.side))throw Error('Trade timing, direction or wallet join is missing or ambiguous');joined++;events.push({type:'trade',at:e.time,side:t.side==='B'?'buy':'sell',price:t.price,size:t.size,wallet:[...a][0]});}
  }
  times.sort((a,b)=>a-b);let maxGap=0,gaps=0;for(let i=1;i<times.length;i++){const d=times[i]-times[i-1];maxGap=Math.max(maxGap,d);if(d>15000)gaps++;}
  const cohort=trainWalletSignals(events,{split,availabilityDelayMs:dataLatencyMs}),args={start:split,end:market.expiry,settlement:settled.fraction,signalWallets:cohort.wallets,dataLatencyMs,orderLatencyMs,signalTtlMs,feeBps,fillFraction},result=replayWalletMaker(events,args);
  const holdout=times.filter(t=>t>=split&&t<market.expiry);let fresh=0;for(let i=0;i<holdout.length;i++)fresh+=Math.max(0,Math.min(holdout[i]+15000,holdout[i+1]??market.expiry,market.expiry)-holdout[i]);
  let scenarios;if(sensitivity){scenarios=[0,0.5,1].map(fraction=>{const legacy=replayWalletMaker(events,{...args,queueAheadFraction:fraction}),confirmed=replayWalletMaker(events,{...args,queueAheadFraction:fraction,confirmations:2,cancelOnSignal:true});return {queue_ahead_fraction:fraction,baseline:legacy.baseline,legacy:legacy.wallet_aware,confirmed:confirmed.wallet_aware};});}
  return {...result,...(scenarios?{sensitivity:{scenarios,policy:'Two same-side cohort trades within the signal TTL; suppress new quotes and cancel the affected quote after order latency.',queue:'At each quote update, assume the specified fraction of displayed touch size is ahead; crossing trade volume consumes that amount first. Queue resets on every quote update; cancellations, hidden liquidity and actual order priority are unknown.',selection:'Fixed exploratory rule; the same historical holdouts were previously inspected, so these are not untouched out-of-sample tests.'}}:{}),training:{samples:cohort.samples,qualified:cohort.qualified,horizon_ms:cohort.horizon_ms,min_samples:cohort.min_samples},coverage:{joined_trades:joined,book_observations:times.length,largest_book_gap_ms:maxGap,book_gaps_over_15s:gaps,holdout_fresh_book_ms:fresh,holdout_without_fresh_book_ms:market.expiry-split-fresh},provenance:{coin:market.coin,recording_sha256:digest(bytes),shard_sha256:hashes,revision:receipt.revision},note:`${result.note} Recorded book gaps are not filled; trading is suppressed when books are stale. Source completeness and historical publication times are unverified. Single retrospective market; not independent evidence of profitability.`};
}
