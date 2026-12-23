// Historical option marks are observations, not fills. Bars are matched by their opening timestamps and
// valued at their closing timestamps; an incomplete last bar is never treated as known at the query endpoint.
const RESOLUTION = Object.freeze({'1h':3600, '1d':86400});
const LEG = {type:'object',additionalProperties:false,required:['instrument','quantity'],properties:{instrument:{type:'string',pattern:'^(BTC|ETH)-[0-9]{2}[A-Z]{3}[0-9]{2}-[0-9]+-[CP]$'},quantity:{type:'number',minimum:-1000,maximum:1000}}};
export function thalexHistoryTools(thalex,{now=()=>Date.now()}={}) {
  return [{name:'thalex_historical_pnl',description:'Replay a specified one-to-six-leg BTC or ETH Thalex option position over historical aligned mark closes, including per-leg and total mark-to-mark P&L. Requires exact instrument names, signed quantities, start and end Unix seconds and resolution. It is not a fill, settlement or delta-hedged backtest; report missing bars and excluded costs.',annotations:{readOnlyHint:true,openWorldHint:true},inputSchema:{type:'object',additionalProperties:false,required:['legs','from','to','resolution'],properties:{legs:{type:'array',minItems:1,maxItems:6,items:LEG},from:{type:'integer',minimum:0},to:{type:'integer',minimum:0},resolution:{type:'string',enum:['1h','1d']}}},handler:async({legs,from,to,resolution})=>{
    const step=RESOLUTION[resolution];
    if (!step || !Number.isSafeInteger(from) || !Number.isSafeInteger(to) || from>=to || to>Math.floor(now()/1000) || to-from>90*86400) throw Error('Provide a past time window of at most 90 days and resolution 1h or 1d.');
    if (!Array.isArray(legs) || legs.length<1 || legs.length>6 || legs.some(l=>! /^(BTC|ETH)-[0-9]{2}[A-Z]{3}[0-9]{2}-[0-9]+-[CP]$/.test(l.instrument||'') || !Number.isFinite(l.quantity) || l.quantity===0 || Math.abs(l.quantity)>1000)) throw Error('Provide one to six exact option instrument names and nonzero signed quantities.');
    if(new Set(legs.map(l=>l.instrument)).size!==legs.length || new Set(legs.map(l=>l.instrument.split('-')[0])).size!==1) throw Error('Legs must have distinct instruments on the same underlying.');
    const histories=[];
    for (const leg of legs) {
      const result=await thalex.markHistory(leg.instrument,resolution,from,to);
      if(result?.instrument_type!=='option' || !Array.isArray(result.mark)) throw Error(`Option mark history unavailable for ${leg.instrument}.`);
      const rows=new Map();
      for(const bar of result.mark){if(!Array.isArray(bar)||!Number.isFinite(bar[0])||!Number.isFinite(bar[4])||bar[0]<from||bar[0]+step>to)continue;if(rows.has(bar[0]))throw Error(`Duplicate historical bar for ${leg.instrument}.`);rows.set(bar[0],bar[4]);}
      histories.push(rows);
    }
    const times=[...histories[0].keys()].filter(t=>histories.every(h=>h.has(t))).sort((a,b)=>a-b);
    if(times.length<2) throw Error('Fewer than two aligned, fully closed option-mark bars were returned.');
    const start=times[0], rows=times.map(t=>({time:t+step,mark_pnl_usd:legs.reduce((sum,leg,i)=>sum+leg.quantity*(histories[i].get(t)-histories[i].get(start)),0)}));
    return {kind:'thalex_historical_pnl',source:'Thalex public historical option marks',underlying:legs[0].instrument.split('-')[0],resolution,requested_from:from,requested_to:to,legs:legs.map((leg,i)=>({...leg,first_mark_usd:histories[i].get(start),last_mark_usd:histories[i].get(times.at(-1)),pnl_usd:leg.quantity*(histories[i].get(times.at(-1))-histories[i].get(start)),available_bars:histories[i].size})),aligned_bars:times.length,first_close_at:times[0]+step,last_close_at:times.at(-1)+step,missing_requested_intervals:Math.max(0,Math.floor(to/step)-Math.ceil(from/step)-times.length),missing_aligned_intervals:Math.round((times.at(-1)-start)/step)+1-times.length,rows,total_mark_pnl_usd:rows.at(-1).mark_pnl_usd,note:'P&L is mark-to-mark per signed underlying-unit quantity between aligned bar closes; not executable fills, settlement cash flows, delta hedging, or a forecast. Fees, spread, slippage and funding are excluded. Missing intervals are not filled.'};
  }}];
}
