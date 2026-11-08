import {existsSync,readFileSync,readdirSync} from 'node:fs';
import {join} from 'node:path';
import {isDeepStrictEqual} from 'node:util';

// Prefer a candle-enriched copy only when it retains the archive's evidence.
function preservesArchive(flow,candles) {
  try {
    const a=JSON.parse(readFileSync(flow,'utf8')), b=JSON.parse(readFileSync(candles,'utf8'));
    if(a.schema!=='research-dataset/v1'||a.product!=='ironflow_hip4'||a.schema!==b.schema||a.product!==b.product||!Array.isArray(a.rows)||!a.rows.length||!Array.isArray(b.rows)||a.rows.length!==b.rows.length||!Array.isArray(a.features)||!Array.isArray(b.features))return false;
    if(!['open_trade_price','high_trade_price','low_trade_price','last_trade_price'].every(id=>b.features.some(f=>f.id===id&&f.unit==='USDC per contract')))return false;
    if(!['provenance','outcome','costs'].every(key=>isDeepStrictEqual(a[key],b[key])))return false;
    if(!Object.entries(a.source_coverage||{}).every(([key,value])=>isDeepStrictEqual(value,b.source_coverage?.[key])))return false;
    if(!a.features.every(f=>b.features.some(g=>isDeepStrictEqual(f,g))))return false;
    return a.rows.every((row,i)=>{const next=b.rows[i];return next&&row.entity===next.entity&&row.at===next.at&&isDeepStrictEqual(row.outcome,next.outcome)&&Object.entries(row.facts||{}).every(([key,value])=>isDeepStrictEqual(value,next.facts?.[key]))&&['open_trade_price','high_trade_price','low_trade_price','last_trade_price'].every(key=>next.facts?.[key]&&Object.hasOwn(next.facts[key],'value'));});
  } catch {return false;}
}

// An explicit path always wins; the optional local import is never created here.
export function resolveHip4DatasetPath({home,env=process.env}) {
  if(env.IRONFLOW_HIP4_RESEARCH_DATASET)return env.IRONFLOW_HIP4_RESEARCH_DATASET;
  const flow=join(home,'ironflow-hip4-flow-dataset.json');
  if(existsSync(flow)){
    const candles=join(home,'ironflow-hip4-ohlc-dataset.json');
    return existsSync(candles)&&preservesArchive(flow,candles)?candles:flow;
  }
  const qualified=join(home,'ironflow-hip4-qualified-dataset.json');
  if(existsSync(qualified))return qualified;
  const candidate=join(home,'ironflow-hip4-research-dataset.json');
  return existsSync(candidate)?candidate:undefined;
}

// Names are configured by the server, never interpreted as user-provided paths.
export function resolveHip4NamedDatasets({home}) {
  const sources=Object.fromEntries([['two_day','ironflow-hip4-9770-two-day.json'],['consecutive','ironflow-hip4-9770-consecutive.json']].map(([id,name])=>[id,join(home,name)]).filter(([,path])=>existsSync(path)));
  let names;try{names=readdirSync(home);}catch(error){if(error.code==='ENOENT')return sources;throw error;}
  for(const name of names.sort()){
    const match=/^ironflow-hip4-source-([a-z0-9_-]{1,40})\.json$/.exec(name);
    if(match&&!['default','two_day','consecutive'].includes(match[1]))sources[match[1]]=join(home,name);
  }
  return sources;
}
