const ENDPOINT='https://api.kraken.com/0/public/OHLC';
export function createKrakenSpot({fetchImpl=fetch,now=()=>Date.now()}={}){
 const cache=new Map();return {async candles(underlying,minutes){
  if(!['BTC','ETH'].includes(underlying)||![5,1440].includes(minutes))throw Error('Kraken spot supports BTC or ETH and 5-minute or daily bars.');const key=`${underlying}:${minutes}`,hit=cache.get(key);if(hit&&now()-hit.at<60000)return hit.promise;
  const promise=(async()=>{const params=new URLSearchParams({pair:underlying==='BTC'?'XBTUSD':'ETHUSD',interval:String(minutes)}),response=await fetchImpl(`${ENDPOINT}?${params}`,{signal:AbortSignal.timeout(15000)}),body=await response.json();if(!response.ok||body.error?.length)throw Error(`Kraken OHLC unavailable: ${body.error?.join(', ')||response.status}`);const key=Object.keys(body.result||{}).find(k=>k!=='last'),raw=body.result?.[key];if(!Array.isArray(raw))throw Error('Kraken returned no OHLC array.');return raw.map(r=>({time:Number(r[0]),open:Number(r[1]),high:Number(r[2]),low:Number(r[3]),close:Number(r[4]),volume:Number(r[6])})).filter(r=>Number.isFinite(r.time)&&r.close>0).sort((a,b)=>a.time-b.time)})();cache.set(key,{at:now(),promise});try{return await promise}catch(e){cache.delete(key);throw e}
 }};
}
