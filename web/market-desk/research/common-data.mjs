// Private local adapters. No user-supplied file paths are accepted over MCP.
import { existsSync, readFileSync, statSync } from 'node:fs';
import { DatabaseSync } from 'node:sqlite';
import { researchRules } from '../harness-research.mjs';
import { normalizeDataset } from './common-engine.mjs';
import { entryGates } from '../harness-signals.mjs';
import { poolReserves } from '../harness-market.mjs';
import { DEFAULT_HARNESS_CONFIG } from '../harness-config.mjs';

export function loadDataset(product, options, paths) {
  let path=paths[product];
  if(product==='ironflow_hip4'&&options!==undefined&&options!==null){
    if(typeof options!=='object'||Array.isArray(options)||Object.keys(options).some(key=>key!=='dataset')||(options.dataset!==undefined&&(typeof options.dataset!=='string'||!/^[-a-z0-9_]{1,40}$/.test(options.dataset))))throw Error('Choose a configured Ironflow dataset name');
    if(options.dataset!==undefined&&options.dataset!=='default'){if(!Object.hasOwn(paths.ironflow_datasets||{},options.dataset))throw Error('Ironflow dataset name is not configured');path=paths.ironflow_datasets[options.dataset];}
  }
  if (!path) throw new Error(`No ${product} research source configured`);
  if (options?.benchmark !== undefined) throw new Error(`${product} benchmark selection is unavailable for this dataset`);
  if (product !== 'trenches') {
    if (statSync(path).size>20_000_000) throw new Error('Research source exceeds 20 MB');
    const input=JSON.parse(readFileSync(path,'utf8'));
    if(product==='thelma'&&paths.thelmaOutcomes&&existsSync(paths.thelmaOutcomes)) {
      if(statSync(paths.thelmaOutcomes).size>20_000_000)throw new Error('THELMA outcome source exceeds 20 MB');
      const sidecar=JSON.parse(readFileSync(paths.thelmaOutcomes,'utf8'));
      if(sidecar?.generated_by!=='market-desk-thelma-outcomes/v1'||!Array.isArray(sidecar.decisions))throw new Error('Invalid THELMA outcome source');
      const key=row=>typeof row?.decision_id==='string'&&typeof row?.symbol==='string'&&typeof row?.decision_at==='string'?JSON.stringify([row.decision_id,row.symbol,row.decision_at]):null;
      const records=new Map(),duplicates=new Set();
      for(const row of sidecar.decisions){const id=key(row);if(!id)continue;if(records.has(id))duplicates.add(id);else records.set(id,row);}
      const ledgerIds=new Set();for(const row of input.decisions){const id=key(row);if(!id)continue;if(ledgerIds.has(id))duplicates.add(id);else ledgerIds.add(id);}
      input.decisions=input.decisions.map(row=>{const id=key(row),match=id&&!duplicates.has(id)&&records.get(id);return !row.outcome&&match?.outcome?{...row,outcome:match.outcome}:row;});
    }
    if (product==='ironflow_hip4') {
      if (input?.schema!=='research-dataset/v1' || input.product!=='ironflow_hip4' || input.provenance?.source_schema!=='ironflow-hyperliquid-outcomes/fills' || !/^[a-f0-9]{64}$/.test(input.provenance?.sha256||'') || !/^[a-f0-9]{40}$/.test(input.provenance?.revision||'') || !Array.isArray(input.rows) || !Array.isArray(input.features) || input.outcome?.unit!=='gross_price_change_pct' || !input.costs?.description) throw new Error('Invalid Ironflow HIP-4 research dataset');
      if(typeof input.provenance?.coin!=='string'||!/^#[0-9]+$/.test(input.provenance.coin)||input.source_coverage?.coin!==input.provenance.coin||input.rows.some(row=>row.entity!==input.provenance.coin))throw new Error('Ironflow dataset lacks a verified single-contract identity; rebuild it from the source shard');
      return input;
    }
    const dataset=normalizeDataset(product,input);
    const source=options || {};
    if (product==='thelma' && source.symbol !== undefined) {
      if (typeof source.symbol!=='string'||!/^[A-Z0-9.\-]{1,16}$/i.test(source.symbol)) throw new Error('Invalid THELMA symbol');
      dataset.rows=dataset.rows.filter(row=>row.entity.toUpperCase()===source.symbol.toUpperCase());
    }
    if (product==='pinechart' && source.market_id !== undefined) {
      if (!Number.isSafeInteger(source.market_id)||source.market_id<0) throw new Error('Invalid Pinechart market ID');
      dataset.rows=dataset.rows.filter(row=>row.entity===String(source.market_id));
    }
    return dataset;
  }
  const {symbol,from,to,observe_after}=options || {};
  if (typeof symbol!=='string'||!Number.isSafeInteger(from)||!Number.isSafeInteger(to)||from>=to||to>Math.floor(Date.now()/1000)) throw new Error('Trenches needs a symbol and past Unix-second from/to interval');
  const forwardOnly=Number.isFinite(observe_after)&&observe_after>=from&&observe_after<to-1;
  const db=new DatabaseSync(path,{readOnly:true});
  try {
    const isArchive=db.prepare("SELECT value FROM meta WHERE key='schema'").get()?.value==='research-pit/v1', time=isArchive?'learned_at':'fetched_at';
    const latest=db.prepare(`SELECT id,source,kind,key,observed_at,${time} AS fetched_at,max_age_s,value FROM observations WHERE kind=? AND source=? AND key=? AND ${time}<=? AND observed_at<=? ORDER BY observed_at DESC,${time} DESC,id DESC LIMIT 1`);
    const times=db.prepare(`SELECT ${time} AS fetched_at FROM observations WHERE kind='pool' AND source='robinhood-chain/eth_call' AND key=? AND ${time} BETWEEN ? AND ? ORDER BY ${time} LIMIT 100001`);
    const store={asOf(kind,key,at){const source={quote:'robinhood/rhj/prices',pool:'robinhood-chain/eth_call',stock_flow_15m:'market-desk/stocks/flow'}[kind];if(!source)return null;const row=latest.get(kind,source,key,at,at);if(!row)return null;const age=at-row.observed_at;return {...row,value:JSON.parse(row.value),age_s:age,fresh:age>=-60&&age<=row.max_age_s};},poolTimes(key,start,end){const rows=times.all(key,start,end);if(rows.length>100000)throw new Error('Interval exceeds 100000 pool observations');return rows.map(r=>r.fetched_at).filter(at=>!forwardOnly||at>observe_after);}};
    let samples=[];const study=researchRules(store,symbol.toUpperCase(),{from:forwardOnly?observe_after:from,to,split:to-1,onSamples:rows=>{samples=rows;}});
    const definitions=[['pool_quote_gap_bps','robinhood/rhj/prices + robinhood-chain/eth_call','basis_points'],['virtual_usd_reserve','robinhood-chain/eth_call','usd'],['estimated_flow_15m_usd','market-desk/stocks/flow','usd']];
    const entity=symbol.toUpperCase(),makeRow=(s,outcome)=>({entity,at:s.at,facts:Object.fromEntries(definitions.map(([id,source])=>[id,{value:s[id],available_at:s.at,source}])),outcome});
    const byTime=new Map(samples.map(s=>[s.at,makeRow(s,{value:s.return_pct,end_at:s.at+3600,available_at:s.at+3600,notional_usd:s.notional_usd,pnl_usd:s.pnl_usd})]));
    let forwardSampling=null;
    if(Number.isFinite(observe_after)&&observe_after<to) {
      const config={...DEFAULT_HARNESS_CONFIG,signals:{...DEFAULT_HARNESS_CONFIG.signals,thelma_veto:{...DEFAULT_HARNESS_CONFIG.signals.thelma_veto,enabled:false}}};
      forwardSampling={interval_seconds:300,sampled:0,eligible:0,rejected:0,last_sample:null};
      let next=observe_after;
      for(const at of store.poolTimes(entity,Math.max(from,observe_after),to)) {
        if(at<=observe_after||at<next)continue;next=at+300;forwardSampling.sampled++;
        const gates=entryGates({store,at,config,symbol:entity}),quote=gates.quote,pool=gates.pool;
        const reasons=[...gates.vetoes];
        if(!quote?.fresh)reasons.push('Quote is missing or stale');
        if(!pool?.fresh)reasons.push('Pool is missing or stale');
        if(quote&&!(quote.value.mid>0))reasons.push('Quote price is unavailable');
        if(pool&&!(pool.value.mid>0))reasons.push('Pool price is unavailable');
        if(quote&&pool&&(!quote.value.token||quote.value.token.toLowerCase()!==pool.value.token?.toLowerCase()))reasons.push('Quote and pool token identities do not match');
        if(reasons.length){forwardSampling.rejected++;forwardSampling.last_sample={at,eligible:false,reasons};continue;}
        const reserve=poolReserves({sqrtPriceX96:pool.value.sqrt_price_x96,liquidity:pool.value.liquidity,token:pool.value.token});
        if(!reserve){forwardSampling.rejected++;forwardSampling.last_sample={at,eligible:false,reasons:['Pool reserves are unavailable']};continue;}
        forwardSampling.eligible++;forwardSampling.last_sample={at,eligible:true,reasons:[]};
        const flow=store.asOf('stock_flow_15m',entity,at),flowValue=flow?.fresh&&flow.value.token?.toLowerCase()===pool.value.token.toLowerCase()&&Number.isFinite(flow.value.net_usd)?flow.value.net_usd:null;
        if(!byTime.has(at))byTime.set(at,makeRow({at,pool_quote_gap_bps:(pool.value.mid/quote.value.mid-1)*10000,virtual_usd_reserve:reserve.usdReserve,estimated_flow_15m_usd:flowValue},null));
      }
    }
    return normalizeDataset('trenches',{schema:'trenches-private-research-dataset/v1',source_coverage:{...study.coverage,...(forwardSampling?{forward_sampling:forwardSampling}:{})},features:definitions.map(([id,source,unit])=>({id,variant:'observed',unit,source,warmup:id==='estimated_flow_15m_usd'?'15 minutes':'collector-dependent'})),rows:[...byTime.values()].sort((a,b)=>a.at-b.at),outcome:{unit:'modeled_return_pct',description:'Independent hypothetical one-hour round-trip net return'},costs:{description:'Pool fee and modeled impact included; gas, tick crossings and latency excluded.',source:'Trenches paper fill model'}});
  } finally {db.close();}
}
