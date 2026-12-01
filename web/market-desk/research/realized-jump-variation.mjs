// Barndorff-Nielsen & Shephard (2004): RV - bipower variation estimates jump variation under their assumptions.
// Input bars are FIVE-MINUTE Coinbase trade bars, with Unix seconds at bar open.
const STEP=300,DAY=86400,COUNT=DAY/STEP;
export function dailyJumpVariation(bars){
 const prices=new Map(bars.filter(x=>Number.isFinite(x.time)&&Number.isFinite(x.close)&&x.close>0).map(x=>[x.time+STEP,x.close]));
 const times=[...prices.keys()].sort((a,b)=>a-b);if(!times.length)return [];
 const first=Math.ceil(times[0]/DAY)*DAY,last=times.at(-1),rows=[];
 for(let day=first;day+DAY<=last;day+=DAY){
  const returns=[];let previous=prices.get(day);if(!(previous>0))continue;
  for(let i=1;i<=COUNT;i++){const current=prices.get(day+i*STEP);if(!(current>0)){returns.length=0;break}returns.push(Math.log(current/previous));previous=current}
  if(returns.length!==COUNT)continue;
  let rv=0,bp=0,up=0,down=0;for(let i=0;i<returns.length;i++){const square=returns[i]**2;rv+=square;if(returns[i]>=0)up+=square;else down+=square;if(i)bp+=Math.abs(returns[i]*returns[i-1])}
  bp*=Math.PI/2*COUNT/(COUNT-1);const jump=Math.max(rv-bp,0);
  rows.push({time:day+DAY,realized_variance:rv,bipower_variation:bp,jump_variation_estimate:jump,jump_share:rv>0?jump/rv:null,realized_vol_pct:Math.sqrt(rv)*100,continuous_vol_proxy_pct:Math.sqrt(bp)*100,jump_vol_proxy_pct:Math.sqrt(jump)*100,positive_semivariance:up,negative_semivariance:down,return_count:COUNT});
 }
 return rows;
}
