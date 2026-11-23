// Risk is measured at the replay's daily marks, not between them.
export function summarizePortfolioRisk(portfolio){
 const points=portfolio?.points,day=86400;
 if(portfolio?.schema!=='free-crypto-portfolio/v1'||!Array.isArray(points)||points.length<3)throw Error('A daily portfolio replay with at least two returns is required');
 if(points.some((point,i)=>!Number.isFinite(point.at)||(i>0&&point.at-points[i-1].at!==day)))throw Error('Risk requires consecutive daily equity observations');
 const strategies=[['Rule','rule_equity'],['Buy and hold','benchmark_equity']].map(([name,key])=>{
  if(points.some(point=>!Number.isFinite(point[key])||point[key]<=0))throw Error('Risk requires positive finite equity at every mark');
  const returns=points.slice(1).map((point,i)=>point[key]/points[i][key]-1),mean=returns.reduce((sum,value)=>sum+value,0)/returns.length;
  const variance=returns.reduce((sum,value)=>sum+(value-mean)**2,0)/(returns.length-1);
  let peak=points[0][key],peakAt=points[0].at,episode=null,maxDrawdown=0,longest=0;const drawdowns=[];
  for(const point of points.slice(1)){
   if(point[key]>=peak){if(episode){episode.recovered_at=point.at;episode.duration_days=(point.at-episode.peak_at)/day;longest=Math.max(longest,episode.duration_days);drawdowns.push(episode);episode=null;}peak=point[key];peakAt=point.at;}
   else {const change=(point[key]/peak-1)*100;maxDrawdown=Math.min(maxDrawdown,change);if(!episode)episode={peak_at:peakAt,trough_at:point.at,depth_pct:change,recovered_at:null,duration_days:0};if(change<episode.depth_pct){episode.depth_pct=change;episode.trough_at=point.at;}}
  }
  if(episode){episode.duration_days=(points.at(-1).at-episode.peak_at)/day;longest=Math.max(longest,episode.duration_days);drawdowns.push(episode);}
  return {name,observations:returns.length,annualized_volatility_pct:Math.sqrt(variance)*Math.sqrt(365)*100,max_drawdown_pct:maxDrawdown,longest_drawdown_days:longest,current_drawdown_days:episode?.duration_days??0,drawdowns};
 });
 return {schema:'free-crypto-portfolio-risk/v1',starts_at:points[0].at,ends_at:points.at(-1).at,strategies,note:`Daily marked equity only, not intraday drawdown. Volatility is sample standard deviation of daily returns annualized with 365 days; drawdown duration runs from the last peak to recovery or the last observation. ${portfolio.note??''}`};
}
