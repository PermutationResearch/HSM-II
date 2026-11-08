import {createHash} from 'node:crypto';

// One-sided taker fills are observations of trades, never proof of a maker fill.
export function outcomeMinuteDataset(fills, {marketId, coin, shardSha256, revision}) {
  if (!Number.isSafeInteger(marketId) || marketId<0 || typeof coin!=='string' || !/^#[0-9]+$/.test(coin) || !/^[a-f0-9]{64}$/.test(shardSha256 || '') || !/^[a-f0-9]{40}$/.test(revision || '')) throw Error('A market ID, exact outcome contract, shard hash and dataset revision are required');
  const buckets = new Map(); let ignored = 0;
  for (const row of fills) {
    if (row.market_id !== marketId || row.coin !== coin || row.crossed !== true || !['Buy','Sell'].includes(row.dir)) continue;
    const ms = row.timestamp instanceof Date ? row.timestamp.getTime() : NaN;
    if (!Number.isFinite(ms) || !Number.isFinite(row.price) || row.price < 0 || row.price > 1 || !Number.isFinite(row.notional_usd) || row.notional_usd < 0) { ignored++; continue; }
    const start = Math.floor(ms / 60000) * 60, bucket = buckets.get(start) || {start, count:0, notional:0, buy:0, sell:0, earliestMs:Infinity, open:null, high:-Infinity, low:Infinity, latestMs:-Infinity, close:null};
    bucket.count++; bucket.notional += row.notional_usd;
    if(row.dir==='Buy')bucket.buy+=row.notional_usd;else bucket.sell+=row.notional_usd;
    bucket.high=Math.max(bucket.high,row.price);bucket.low=Math.min(bucket.low,row.price);
    if(ms<bucket.earliestMs){bucket.earliestMs=ms;bucket.open=row.price;bucket.ambiguousOpen=false;}
    else if(ms===bucket.earliestMs&&row.price!==bucket.open)bucket.ambiguousOpen=true;
    // Same-time prices are ambiguous without exchange sequence; do not invent an ordering.
    if (ms > bucket.latestMs) { bucket.latestMs=ms; bucket.close=row.price; bucket.ambiguous=false; }
    else if (ms===bucket.latestMs && row.price!==bucket.close) bucket.ambiguous=true;
    buckets.set(start,bucket);
  }
  const bars=[...buckets.values()].sort((a,b)=>a.start-b.start), rows=[];
  for (let i=0;i<bars.length;i++) {
    const bar=bars[i],next=bars[i+1];
    const at=bar.start+60, validClose=!bar.ambiguous, validNext=next?.start===bar.start+60&&!next.ambiguous;
    rows.push({entity:coin,at,facts:{open_trade_price:{value:bar.ambiguousOpen?null:bar.open,available_at:at,source:'Ironflow HIP-4 taker fills'},high_trade_price:{value:bar.high,available_at:at,source:'Ironflow HIP-4 taker fills'},low_trade_price:{value:bar.low,available_at:at,source:'Ironflow HIP-4 taker fills'},last_trade_price:{value:validClose?bar.close:null,available_at:at,source:'Ironflow HIP-4 taker fills'},taker_notional_usd:{value:bar.notional,available_at:at,source:'Ironflow HIP-4 taker fills'},taker_trade_count:{value:bar.count,available_at:at,source:'Ironflow HIP-4 taker fills'},taker_buy_notional_usd:{value:bar.buy,available_at:at,source:'Ironflow HIP-4 taker fills'},taker_sell_notional_usd:{value:bar.sell,available_at:at,source:'Ironflow HIP-4 taker fills'},taker_flow_imbalance:{value:bar.notional>0?(bar.buy-bar.sell)/bar.notional:null,available_at:at,source:'Ironflow HIP-4 taker fills'}},outcome:{value:validClose&&bar.close>0&&validNext?(next.close/bar.close-1)*100:null,end_at:validNext?next.start+60:null,available_at:validNext?next.start+60:null}});
  }
  return {schema:'research-dataset/v1',product:'ironflow_hip4',features:[{id:'open_trade_price',unit:'USDC per contract'},{id:'high_trade_price',unit:'USDC per contract'},{id:'low_trade_price',unit:'USDC per contract'},{id:'last_trade_price',unit:'USDC per contract'},{id:'taker_notional_usd',unit:'USDC per minute'},{id:'taker_trade_count',unit:'trades per minute'},{id:'taker_buy_notional_usd',unit:'USDC per minute'},{id:'taker_sell_notional_usd',unit:'USDC per minute'},{id:'taker_flow_imbalance',unit:'dimensionless'}],rows,outcome:{unit:'gross_price_change_pct',description:'Next consecutive minute last-trade price change; an illustrative price movement, not an execution return.'},costs:{description:'No fees, spread, slippage, funding or latency modeled; no hypothetical fills inferred.',source:'none'},provenance:{source_schema:'ironflow-hyperliquid-outcomes/fills',coin,revision,sha256:shardSha256,attribution:'Ironflow (ironflow.sh), CC BY 4.0',historical_availability:'Exchange timestamps; original publication and revision availability are not verified.'},source_coverage:{market_id:marketId,coin,shard_rows:fills.length,minute_buckets:bars.length,ambiguous_opens:bars.filter(b=>b.ambiguousOpen).length,ambiguous_closes:bars.filter(b=>b.ambiguous).length,ignored_invalid_taker_trades:ignored},note:'Buy and sell notional describe crossed taker fills for this exact contract; imbalance is (buy minus sell) / total and is unavailable when total is zero. Next-minute last-trade movements are not maker returns; missing minutes are not filled, and historical publication times are not established.'};
}
export function sha256(bytes) { return createHash('sha256').update(bytes).digest('hex'); }

// Combine separately normalized, non-overlapping contract histories without modifying them.
export function combineOutcomeDatasets(datasets) {
  if (!Array.isArray(datasets) || datasets.length<2 || datasets.length>16) throw Error('Provide 2–16 nonempty contract datasets');
  const ordered=datasets.map(dataset=>structuredClone(dataset));
  const first=ordered[0], coin=first?.provenance?.coin, revision=first?.provenance?.revision, market=first?.source_coverage?.market_id;
  if (!/^#[0-9]+$/.test(coin||'') || !/^[a-f0-9]{40}$/.test(revision||'') || !Number.isSafeInteger(market)) throw Error('A qualified contract and revision are required');
  const hashes=new Set();
  for (const dataset of ordered) {
    const p=dataset?.provenance, c=dataset?.source_coverage, rows=dataset?.rows;
    if (dataset?.schema!=='research-dataset/v1' || dataset.product!=='ironflow_hip4' || p?.source_schema!=='ironflow-hyperliquid-outcomes/fills' || p.coin!==coin || p.revision!==revision || c?.coin!==coin || c.market_id!==market) throw Error('Every shard must describe the same qualified contract and revision');
    if (!/^[a-f0-9]{64}$/.test(p.sha256||'') || hashes.has(p.sha256)) throw Error('Duplicate or invalid shard hash');
    hashes.add(p.sha256);
    if (!Array.isArray(rows) || !rows.length || rows.some((row,i)=>row.entity!==coin || !Number.isSafeInteger(row.at) || (i>0&&row.at<=rows[i-1].at))) throw Error('Each shard needs ordered, unique contract observations');
  }
  ordered.sort((a,b)=>a.rows[0].at-b.rows[0].at);
  for(let i=1;i<ordered.length;i++)if(ordered[i].rows[0].at<=ordered[i-1].rows.at(-1).at)throw Error('Shard observation ranges overlap');
  const shards=ordered.map(dataset=>({sha256:dataset.provenance.sha256,first_at:dataset.rows[0].at,last_at:dataset.rows.at(-1).at}));
  const manifest={schema:'ordered-shard-manifest/v1',coin,market_id:market,revision,shards};
  const rows=ordered.flatMap(dataset=>dataset.rows);
  for(let i=1;i<ordered.length;i++) {
    const prior=ordered[i-1].rows.at(-1),next=ordered[i].rows[0],a=prior.facts?.last_trade_price?.value,b=next.facts?.last_trade_price?.value;
    if(next.at-prior.at===60 && Number.isFinite(a) && a>0 && Number.isFinite(b))prior.outcome={value:(b/a-1)*100,end_at:next.at,available_at:next.at};
  }
  const sum=key=>ordered.reduce((n,d)=>n+(Number.isSafeInteger(d.source_coverage[key])?d.source_coverage[key]:0),0);
  return {...first,rows,provenance:{...first.provenance,sha256:sha256(JSON.stringify(manifest)),sha256_scope:manifest.schema,shards},source_coverage:{market_id:market,coin,shard_rows:sum('shard_rows'),minute_buckets:rows.length,ambiguous_opens:ordered.every(d=>Number.isSafeInteger(d.source_coverage.ambiguous_opens))?sum('ambiguous_opens'):null,ambiguous_closes:sum('ambiguous_closes'),ignored_invalid_taker_trades:sum('ignored_invalid_taker_trades')},note:`${first.note} Multiple non-overlapping shards; the source digest identifies the ordered shard manifest.`};
}
