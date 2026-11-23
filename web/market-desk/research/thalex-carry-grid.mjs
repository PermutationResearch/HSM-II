import {thalexParityTools} from './thalex-parity.mjs';
const stepFor=r=>r==='1h'?3600:r==='1d'?86400:0;
// The endpoint may return only its newest page. Walk back by the API's documented bar-start cursor.
export async function historyPages(fetchPage,field,name,resolution,from,to){
 let end=to,type,all=new Map();const interval=({'5m':300,'1h':3600,'1d':86400})[resolution];
 for(let page=0;page<64;page++){
  const data=await fetchPage(name,resolution,from,end);if(!data||data.no_data)break;
  if(field==='mark'){if(type&&data.instrument_type&&type!==data.instrument_type)throw Error('Inconsistent historical instrument type.');type=data.instrument_type||type;}
  const rows=data[field];if(!Array.isArray(rows))throw Error('Historical page has no data rows.');
  const valid=rows.filter(r=>Array.isArray(r)&&Number.isFinite(r[0])&&r[0]>=from&&r[0]<=end);if(!valid.length)break;
  for(const r of valid)all.set(r[0],r);const first=Math.min(...valid.map(r=>r[0]));if(first<=from||(interval&&first-interval<from))break;if(first-1>=end)throw Error('Historical pagination did not advance.');end=first-1;
  if(page===63)throw Error('Historical pagination limit reached; narrow the period.');
 }
 return {instrument_type:type,[field]:[...all.values()].sort((a,b)=>a[0]-b[0])};
}
export function thalexCarryGridTools(thalex,{now=()=>Date.now()}={}){
 return [{name:'thalex_carry_heatmap',description:'Compare historical funding, futures basis or index-hedged roll P&L as a heatmap across two to eight named BTC or ETH Thalex perpetual/futures contracts and observed times. Requires from/to Unix seconds, 1h or 1d resolution and the chosen metric. Historic pages are fetched until exhausted, observations are sampled for display, gaps and unavailable contracts are reported.',annotations:{readOnlyHint:true,openWorldHint:true},inputSchema:{type:'object',additionalProperties:false,required:['instruments','from','to','resolution','metric'],properties:{instruments:{type:'array',minItems:2,maxItems:8,items:{type:'string'}},from:{type:'integer',minimum:0},to:{type:'integer',minimum:0},resolution:{type:'string',enum:['1h','1d']},metric:{type:'string',enum:['basis_pct','annualized_basis_pct','funding_pnl_usd','index_hedged_roll_pnl_usd']}}},handler:async a=>{
  const step=stepFor(a.resolution);if(!Array.isArray(a.instruments)||a.instruments.length<2||a.instruments.length>8||new Set(a.instruments).size!==a.instruments.length||a.instruments.some(x=>!/^(BTC|ETH)-(PERPETUAL|\d{2}[A-Z]{3}\d{2})$/.test(x))||new Set(a.instruments.map(x=>x.split('-')[0])).size!==1||!step||!Number.isSafeInteger(a.from)||!Number.isSafeInteger(a.to)||a.from>=a.to||a.to>Math.floor(now()/1000)||a.to-a.from>90*86400||!['basis_pct','annualized_basis_pct','funding_pnl_usd','index_hedged_roll_pnl_usd'].includes(a.metric))throw Error('Provide 2–8 distinct contracts of the same underlying, a past window up to 90 days, resolution and metric.');
  const indexes=new Map();const cacheIndex=(name,res,from,to)=>{const key=JSON.stringify([name,res,from,to]);if(!indexes.has(key))indexes.set(key,historyPages(thalex.indexHistory.bind(thalex),'index',name,res,from,to));return indexes.get(key)};
  const source={...thalex,indexHistory:cacheIndex,markHistory:(name,res,from,to)=>historyPages(thalex.markHistory.bind(thalex),'mark',name,res,from,to)},carry=thalexParityTools(source,{now}).find(t=>t.name==='thalex_carry_history').handler,series=[],errors=[];
  for(const instrument of a.instruments){try{const result=await carry({...a,instrument});series.push(result);}catch(e){errors.push({instrument,message:String(e.message||e)});}}
  if(series.length<2)throw Error(`Need at least two usable contract histories; ${errors.length} unavailable.`);
  const times=[...new Set(series.flatMap(s=>s.rows.map(r=>r.time)))].sort((x,y)=>x-y),maxTimes=Math.floor(100/series.length),selected=times.length<=maxTimes?times:Array.from({length:maxTimes},(_,i)=>times[Math.round(i*(times.length-1)/(maxTimes-1))]),wanted=new Set(selected),rows=[];
  for(const s of series)for(const r of s.rows)if(wanted.has(r.time)&&Number.isFinite(r[a.metric]))rows.push({group:s.instrument,label:new Date(r.time*1000).toISOString().slice(0,16).replace('T',' '),[a.metric]:r[a.metric]});
  if(new Set(rows.map(r=>r.group)).size<2||new Set(rows.map(r=>r.label)).size<2)throw Error('The selected carry metric requires at least two usable contracts and two observed times.');
  return {kind:'thalex_carry_heatmap',source:'Thalex historical futures/perpetual marks and index',metric:a.metric,unit:a.metric.endsWith('_pct')?'%':'USD',resolution:a.resolution,rows,observed_times:times.length,shown_times:selected.length,missing_intervals:series.map(s=>({instrument:s.instrument,count:s.missing_requested_intervals})),errors,note:'Labels show UTC bar-close times. Each cell is a real aligned bar close, sampled evenly across available observation times; absent cells remain blank. Funding is cumulative since each contract’s first aligned close and incomplete when bars are missing. Index-hedged roll P&L uses an untradeable index reference, excludes execution costs and is not a fill.'};
 }}];
}
