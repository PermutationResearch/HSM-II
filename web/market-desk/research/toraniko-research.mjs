// Read the independently produced THELMA/Toraniko snapshot and recorded factor history.
// This is not the separate historical replay: do not infer unrecorded observations or contributions.
import {readFileSync,statSync} from 'node:fs';
import {homedir} from 'node:os';
import {join} from 'node:path';

const read={readOnlyHint:true,openWorldHint:false};
const text=(type,properties,required=[])=>({type,properties,required,additionalProperties:false});
const finite=v=>typeof v==='number'&&Number.isFinite(v)?v:null;
const isoDate=v=>{if(typeof v!=='string'||!/^\d{4}-\d{2}-\d{2}$/.test(v))return false;const t=Date.parse(`${v}T00:00:00Z`);return Number.isFinite(t)&&new Date(t).toISOString().slice(0,10)===v};
const symbolRe=/^[A-Z0-9][A-Z0-9.\-^=]{0,19}$/;

export function toranikoResearchTools({root=process.env.TORANIKO_RISK_DIR||join(homedir(),'alloiq-replica','data','risk_model'),replayPath=process.env.TORANIKO_REPLAY_PATH||join(homedir(),'.market-desk','toraniko-short-replay.json')}={}){
  const cache=new Map();
  function load(path,parse,label){
    let stat;try{stat=statSync(path)}catch(e){if(e.code==='ENOENT')throw Error(`${label} is unavailable; no data was fabricated.`);throw e}
    const previous=cache.get(path);if(previous&&previous.mtime===stat.mtimeMs&&previous.size===stat.size)return previous.value;
    let value;try{value=parse(readFileSync(path,'utf8'))}catch(e){throw Error(`${label} could not be read: ${e.message}`)}
    cache.set(path,{mtime:stat.mtimeMs,size:stat.size,value});return value;
  }
  function snapshot(){const d=load(join(root,'toraniko','latest.json'),JSON.parse,'Toraniko snapshot');if(!d||d.provider!=='toraniko'||!isoDate(d.as_of)||!d.regression||typeof d.symbol_exposures!=='object')throw Error('Toraniko snapshot has an unsupported schema.');return d}
  function history(){return load(join(root,'factor_returns_history.jsonl'),raw=>raw.split(/\r?\n/).filter(line=>line.trim()).map((line,i)=>{try{return JSON.parse(line)}catch{throw Error(`invalid JSON at line ${i+1}`)}}),'Toraniko factor history')}
  const note='Current independent THELMA/Toraniko cross-sectional fit, not the separate 3,000-stock historical replay. Returns and residuals are reported 21-trading-day percentage-point values, not forecasts. Stored style exposures precede the regression’s style residualization: do not multiply them by coefficients as an attribution. Missing symbols are not inferred.';
  const snapshotTool={name:'toraniko_snapshot',description:'Read the latest locally produced Toraniko stock risk snapshot: reported factor returns, sector factors, fitted returns, residuals and raw style exposures. Select exact symbols or a bounded stock ranking. This is the current THELMA cross-sectional fit, not the separate historical replay; raw style exposures cannot be multiplied by factor coefficients for attribution.',annotations:read,inputSchema:text('object',{view:{type:'string',enum:['factors','stocks']},symbols:{type:'array',maxItems:20,items:{type:'string',maxLength:20}},sort_by:{type:'string',enum:['symbol','fitted_return_pct','residual_pct']},order:{type:'string',enum:['asc','desc']},limit:{type:'integer',minimum:1,maximum:50}}),handler:async(a={})=>{
    const d=snapshot(),reg=d.regression;if(a.symbols!==undefined&&(!Array.isArray(a.symbols)||a.symbols.length>20||a.symbols.some(s=>typeof s!=='string'||!symbolRe.test(s.trim().toUpperCase()))))throw Error('Provide at most 20 valid stock symbols.');
    const requested=[...new Set((a.symbols||[]).map(s=>s.trim().toUpperCase()))],view=requested.length?'stocks':a.view||'factors',sortBy=a.sort_by||'symbol',order=a.order||'desc',limit=a.limit??20;
    if(!['factors','stocks'].includes(view)||!['symbol','fitted_return_pct','residual_pct'].includes(sortBy)||!['asc','desc'].includes(order)||!Number.isInteger(limit)||limit<1||limit>50)throw Error('Provide a valid view, sort, order and limit from 1 to 50.');
    const exposures=d.symbol_exposures||{},symbols=requested.length?requested:Object.keys(exposures),missing=requested.filter(s=>!Object.hasOwn(exposures,s));
    let rows;if(view==='stocks'){
      rows=symbols.filter(s=>Object.hasOwn(exposures,s)).map(symbol=>({symbol,sector:d.symbol_sectors?.[symbol]??null,fitted_return_pct:finite(reg.predicted_returns?.[symbol]),residual_pct:finite(reg.residuals?.[symbol]),exposures:exposures[symbol]}));
      rows.sort((a,b)=>{const x=a[sortBy],y=b[sortBy];if(x==null&&y==null)return a.symbol.localeCompare(b.symbol);if(x==null)return 1;if(y==null)return -1;const v=typeof x==='string'?x.localeCompare(y):x-y;return (order==='desc'?-v:v)||a.symbol.localeCompare(b.symbol)});
    }else rows=[...Object.entries(reg.factor_returns||{}).map(([factor,value])=>({factor,kind:'style',return_pct:finite(value)})),...Object.entries(reg.sector_factor_returns||{}).map(([factor,value])=>({factor,kind:'sector',return_pct:finite(value)}))];
    const total=rows.length;return {kind:'toraniko_snapshot',source:'Local THELMA/Toraniko risk snapshot',as_of:d.as_of,horizon:d.horizon??null,sample_size:d.sample_size??null,status:d.status??null,view,r_squared:finite(reg.r_squared),intercept_return_pct:finite(reg.intercept_return_pct),rows:rows.slice(0,limit),total_matching:total,truncated:total>limit,missing_symbols:missing,source_notes:Array.isArray(d.notes)?d.notes.slice(0,10):[],note};
  }};
  const historyTool={name:'toraniko_factor_history',description:'Read dated Toraniko style or sector factor-return observations from the local THELMA history, with explicit range and result limit. Same-date revisions are resolved to the latest recorded version; this is sparse stored history, not the separate 3,000-stock replay or a point-in-time backtest.',annotations:read,inputSchema:text('object',{factor:{type:'string',maxLength:100},from:{type:'string',pattern:'^\\d{4}-\\d{2}-\\d{2}$'},to:{type:'string',pattern:'^\\d{4}-\\d{2}-\\d{2}$'},limit:{type:'integer',minimum:1,maximum:200}},['factor']),handler:async(a={})=>{
    if(typeof a.factor!=='string'||!a.factor.trim()||a.factor.length>100)throw Error('Provide a factor name; prefix sector names with sector:.');
    if((a.from!==undefined&&!isoDate(a.from))||(a.to!==undefined&&!isoDate(a.to))||(a.from&&a.to&&a.from>a.to))throw Error('Provide valid ordered dates in YYYY-MM-DD format.');
    const limit=a.limit??100;if(!Number.isInteger(limit)||limit<1||limit>200)throw Error('Limit must be between 1 and 200.');
    const rows=history().filter(x=>x?.source==='toraniko'&&x.horizon==='1m'&&isoDate(x.date));const isSector=/^sector:/i.test(a.factor),wanted=a.factor.replace(/^sector:/i,'').trim().toUpperCase(),field=isSector?'sector_factor_returns':'factor_returns';const names=[...new Set(rows.flatMap(x=>Object.keys(x[field]||{})))],matched=names.find(n=>n.toUpperCase()===wanted);if(!matched)throw Error(`Unknown ${isSector?'sector':'style'} factor. Available: ${names.slice(0,30).join(', ')||'none'}.`);
    const selected=rows.filter(r=>(!a.from||r.date>=a.from)&&(!a.to||r.date<=a.to));const byDate=new Map();let invalidRecordedAt=0;for(const row of selected){const current=byDate.get(row.date),stamp=Date.parse(row.recorded_at||'');if(!Number.isFinite(stamp)){invalidRecordedAt++;continue}if(!current||stamp>=Date.parse(current.recorded_at))byDate.set(row.date,row)}
    const latest=[...byDate.values()].sort((a,b)=>a.date.localeCompare(b.date)),missing=latest.filter(r=>!Number.isFinite(r[field]?.[matched])),ordered=latest.filter(r=>Number.isFinite(r[field]?.[matched])),shown=ordered.slice(-limit).map(r=>({date:r.date,value_pct:r[field][matched],recorded_at:r.recorded_at,sample_size:Number.isFinite(r.sample_size)?r.sample_size:null}));
    return {kind:'toraniko_factor_history',source:'Local THELMA/Toraniko recorded factor history',factor:isSector?`sector:${matched}`:matched,horizon:'1m',unit:'%',from:a.from??null,to:a.to??null,rows:shown,total_matching:ordered.length,truncated:ordered.length>shown.length,revisions_omitted:Math.max(0,selected.length-invalidRecordedAt-latest.length),invalid_recorded_at:invalidRecordedAt,missing_factor_dates:missing.length,missing_factor_date_examples:missing.slice(0,10).map(r=>r.date),note:'Recorded cross-sectional 21-trading-day factor-return estimates, not daily returns or the separate historical replay. Rows are only dates observed in this local history; gaps are not filled. Latest recorded revision per date is used; dates where that latest revision has a missing factor are omitted and counted, without restoring earlier estimates. A revision may have been recorded later, so this is not point-in-time backtest evidence.'};
  }};
  const replayTool={name:'toraniko_replay',description:'Read the locally reconstructed short Toraniko stock replay. Select factors or one stock, dates and bounded rows. This retrospective equal-weight fit uses later sector labels and a five-day momentum score, not historical market caps or point-in-time classifications.',annotations:read,inputSchema:text('object',{symbol:{type:'string',maxLength:20},from:{type:'string',pattern:'^\\d{4}-\\d{2}-\\d{2}$'},to:{type:'string',pattern:'^\\d{4}-\\d{2}-\\d{2}$'},limit:{type:'integer',minimum:1,maximum:100}}),handler:async(a={})=>{
    const d=load(replayPath,JSON.parse,'Toraniko short replay');if(d?.schema!=='toraniko-short-replay-v1'||!Array.isArray(d.factors)||!Array.isArray(d.stocks))throw Error('Toraniko replay has an unsupported schema.');
    if(a.symbol!==undefined&&(typeof a.symbol!=='string'||!symbolRe.test(a.symbol.trim().toUpperCase())))throw Error('Provide a valid stock symbol.');
    if((a.from!==undefined&&!isoDate(a.from))||(a.to!==undefined&&!isoDate(a.to))||(a.from&&a.to&&a.from>a.to))throw Error('Provide valid ordered dates in YYYY-MM-DD format.');
    const limit=a.limit??50;if(!Number.isInteger(limit)||limit<1||limit>100)throw Error('Limit must be between 1 and 100.');
    const symbol=a.symbol?.trim().toUpperCase()||null,selected=(symbol?d.stocks.filter(r=>r.symbol===symbol):d.factors).filter(r=>(!a.from||r.date>=a.from)&&(!a.to||r.date<=a.to));
    return {kind:'toraniko_replay',source:d.source,price_from:d.price_from,price_to:d.price_to,sector_snapshot_as_of:d.sector_snapshot_as_of,price_sessions:d.price_sessions,model_sessions:d.model_sessions,stock_rows:d.stock_rows,symbol,rows:selected.slice(-limit),total_matching:selected.length,truncated:selected.length>limit,note:d.assumptions};
  }};
  return [snapshotTool,historyTool,replayTool];
}
