// Align observed daily prices before normalizing; these are not point-in-time backtests.
import {createHash} from 'node:crypto';
import {matchedPriceRisk} from './asset-risk.mjs';
export async function compareCryptoAssets(marketData,{asset,benchmark,limit=60}){
 if(!/^[a-z0-9]{2,12}$/.test(asset||'')||!/^[a-z0-9]{2,12}$/.test(benchmark||''))throw Error('Use valid lowercase asset identifiers');
 if(!Number.isInteger(limit)||limit<2||limit>1000)throw Error('Choose 2–1000 observations');
 const [a,b]=await Promise.all([marketData.coinMetrics({asset,metrics:['PriceUSD'],limit}),marketData.coinMetrics({asset:benchmark,metrics:['PriceUSD'],limit})]);
 const valid=x=>typeof x==='number'&&Number.isFinite(x)&&x>0;
 const byTime=new Map(b.rows.filter(r=>typeof r.time==='string'&&valid(r.values?.PriceUSD)).map(r=>[r.time,r.values.PriceUSD]));
 const aligned=a.rows.filter(r=>typeof r.time==='string'&&valid(r.values?.PriceUSD)&&byTime.has(r.time)).map(r=>({time:r.time,asset_price:r.values.PriceUSD,benchmark_price:byTime.get(r.time)})).sort((x,y)=>x.time.localeCompare(y.time));
 const first=aligned[0],rows=first?aligned.map(r=>({...r,asset_index:100*r.asset_price/first.asset_price,benchmark_index:100*r.benchmark_price/first.benchmark_price})):[];
 const snapshot_digest=createHash('sha256').update(JSON.stringify(rows)).digest('hex');
 return {kind:'asset_comparison',asset,benchmark,limit,rows,risk:matchedPriceRisk(rows),snapshot_digest,calculation_version:'matched-price-risk/v1',observed_at:Math.min(a.observed_at,b.observed_at),source:'Coin Metrics Community API',coverage:{asset_rows:a.rows.length,benchmark_rows:b.rows.length,matched_rows:rows.length,asset_has_more:Boolean(a.has_more),benchmark_has_more:Boolean(b.has_more)},note:'Matched daily prices, indexed to 100 at the first shared observation. Not an executable price or point-in-time backtest; publication times and revisions are unknown. Community data is non-commercial.'};
}
