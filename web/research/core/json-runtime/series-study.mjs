// Studies on recorded observations. Window lengths count observations, not days; no resampling or interpolation.
export function seriesStudy(points, {mode='values', window=20}={}) {
  if (!Array.isArray(points) || !['values','average','bands','change','drawdown'].includes(mode)) throw new Error('Unknown series study');
  if (!Number.isInteger(window) || window < 2 || window > 250) throw new Error('Window must be between 2 and 250 observations');
  if (points.some(p => !Number.isFinite(p.at) || !Number.isFinite(p.value))) throw new Error('Every observation needs a time and a numeric value');
  const rows=[...points].sort((a,b)=>a.at-b.at);
  if (rows.some((p,i)=>i && p.at===rows[i-1].at)) throw new Error('Duplicate timestamps need separate series');
  if (['change','drawdown'].includes(mode) && rows.some(p=>p.value<=0)) throw new Error('Relative change requires positive values');
  let peak=-Infinity;
  return rows.map((p,i)=>{
    peak=Math.max(peak,p.value);
    const out={...p};
    if(mode==='change') out.value=(p.value/rows[0].value-1)*100;
    if(mode==='drawdown') out.value=(p.value/peak-1)*100;
    if(['average','bands'].includes(mode) && i>=window-1){
      const values=rows.slice(i-window+1,i+1).map(x=>x.value);
      const mean=values.reduce((a,b)=>a+b,0)/window;
      const deviation=Math.sqrt(values.reduce((a,v)=>a+(v-mean)**2,0)/window);
      out.mean=mean;out.upper=mean+2*deviation;out.lower=mean-2*deviation;
    }
    return out;
  });
}

// Closed-trade equity is a step series; hold its last value only within the overlap of the two recorded curves.
export function compareEquity(first, second) {
  const valid=rows=>rows.filter(r=>Number.isFinite(r.time)&&Number.isFinite(r.equity)).sort((a,b)=>a.time-b.time);
  const a=valid(first),b=valid(second);if(!a.length||!b.length)return [];
  const start=Math.max(a[0].time,b[0].time),end=Math.min(a.at(-1).time,b.at(-1).time);
  if(start>=end)return [];
  const times=[...new Set([...a,...b].map(r=>r.time).filter(t=>t>=start&&t<=end).concat([start,end]))].sort((x,y)=>x-y);
  let i=0,j=0;const result=[];for(const at of times){while(i+1<a.length&&a[i+1].time<at)i++;while(j+1<b.length&&b[j+1].time<at)j++;if(result.length)result.push({at,value:a[i].equity,after:b[j].equity});while(i+1<a.length&&a[i+1].time<=at)i++;while(j+1<b.length&&b[j+1].time<=at)j++;result.push({at,value:a[i].equity,after:b[j].equity});}return result;
}

// Simple, constant-APR illustration. The input APR is already expressed in percentage points.
export function poolYieldProjection(principal, aprPct, days) {
  if(!Number.isFinite(principal)||principal<=0||!Number.isFinite(aprPct)||!Number.isFinite(days)||days<=0||days>3650)throw new Error('Enter a positive amount and a horizon of 1–3650 days; the pool must have an observed APR.');
  return principal*aprPct/100*days/365;
}

// Intrinsic expiry payout at each supplied strike using only the snapshot's recorded call and put OI.
export function optionInterestPayout(rows) {
  if(!Array.isArray(rows)||rows.some(r=>!Number.isFinite(r.strike)||!Number.isFinite(r.call_oi)||!Number.isFinite(r.put_oi)||r.call_oi<0||r.put_oi<0))throw new Error('Complete nonnegative call and put open interest by strike is required.');
  return [...new Set(rows.map(r=>r.strike))].sort((a,b)=>a-b).map(price=>[price,rows.reduce((sum,r)=>sum+r.call_oi*Math.max(price-r.strike,0)+r.put_oi*Math.max(r.strike-price,0),0)]);
}

// V-Lab supplies cumulative-average annual volatility by trading-day horizon in decimal units.
export function forecastMove(volatility, tradingDays, price=null) {
  if(!Number.isFinite(volatility)||volatility<0||!Number.isInteger(tradingDays)||tradingDays<=0)throw new Error('The selected horizon needs a nonnegative annual volatility.');
  if(price!==null&&(!Number.isFinite(price)||price<=0))throw new Error('Reference price must be positive.');
  const fraction=volatility*Math.sqrt(tradingDays/252);
  return {percent:fraction*100,dollars:price===null?null:price*fraction};
}
