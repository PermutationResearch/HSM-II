import {createHash} from 'node:crypto';

// A bounded chart view of one contract and one recorded feature, not a fill simulation.
export function ironflowSeries(dataset,{feature,evaluated_at,limit=500,before_at=null,expected_dataset_sha256=null}){
 if(!Number.isFinite(evaluated_at)||evaluated_at>Date.now()/1000||!Number.isSafeInteger(limit)||limit<1||limit>500)throw Error('Provide a past evaluation time and a limit from 1 to 500');
 if(before_at!==null&&(!Number.isSafeInteger(before_at)||before_at<0||before_at>evaluated_at))throw Error('Invalid exclusive history cursor');
 const dataset_sha256=createHash('sha256').update(JSON.stringify(dataset)).digest('hex');
 if(before_at!==null&&expected_dataset_sha256===null)throw Error('A dataset fingerprint is required for a history cursor');
 if(expected_dataset_sha256!==null&&(!/^[a-f0-9]{64}$/.test(expected_dataset_sha256)||expected_dataset_sha256!==dataset_sha256))throw Error('Ironflow dataset changed; restart pagination');
 if(feature==='taker_flow_composition')return ironflowFlowComposition(dataset,{evaluated_at,limit,before_at,dataset_sha256});
 if(feature==='trade_candles')return ironflowTradeCandles(dataset,{evaluated_at,limit,before_at,dataset_sha256});
 const definition=dataset.features?.find(item=>item.id===feature),coin=dataset.provenance?.coin;
 if(typeof coin!=='string'||!/^#[0-9]+$/.test(coin)||dataset.source_coverage?.coin!==coin)throw Error('A qualified Ironflow contract is required');
 if(!definition||typeof definition.unit!=='string')throw Error('Choose an available Ironflow feature');
 if(!Number.isFinite(evaluated_at)||evaluated_at>Date.now()/1000||!Number.isSafeInteger(limit)||limit<1||limit>500)throw Error('Provide a past evaluation time and a limit from 1 to 500');
 const rows=dataset.rows.filter(row=>row.entity===coin&&Number.isFinite(row.at)&&row.at<=evaluated_at&&(before_at===null||row.at<before_at)).sort((a,b)=>a.at-b.at),counts=new Map();
 for(const row of rows)counts.set(row.at,(counts.get(row.at)||0)+1);
 const valid=rows.filter(row=>{const fact=row.facts?.[feature];return counts.get(row.at)===1&&Number.isFinite(fact?.value)&&Number.isFinite(fact.available_at)&&fact.available_at<=row.at&&typeof fact.source==='string'&&fact.source.length>0});
 if(!valid.length)throw Error('No available observations for this feature at the evaluation time');
 const selected=valid.slice(-limit),segments=[];
 for(const row of selected){let current=segments.at(-1);if(!current||row.at-current.rows.at(-1).at!==60){current={rows:[]};segments.push(current)}current.rows.push({at:row.at,value:row.facts[feature].value});}
 return {kind:'ironflow_series',coin,feature,unit:definition.unit,evaluated_at,before_at,dataset_sha256,next_before_at:valid.length>selected.length?selected[0].at:null,total:valid.length,returned:selected.length,truncated:valid.length>selected.length,segments,source:dataset.provenance,source_coverage:dataset.source_coverage,note:`${dataset.note||''} Exchange timestamps do not verify historical publication or revision availability.`.trim()};
}

// Both sides must be present at the same minute; never fill missing minutes.
function ironflowFlowComposition(dataset,{evaluated_at,limit,before_at,dataset_sha256}){
 const coin=dataset.provenance?.coin,ids=['taker_buy_notional_usd','taker_sell_notional_usd'];
 if(typeof coin!=='string'||!/^#[0-9]+$/.test(coin)||dataset.source_coverage?.coin!==coin)throw Error('A qualified Ironflow contract is required');
 if(ids.some(id=>!dataset.features?.some(feature=>feature.id===id&&feature.unit==='USDC per minute')))throw Error('Both comparable taker notional features are required');
 if(!Number.isFinite(evaluated_at)||evaluated_at>Date.now()/1000||!Number.isSafeInteger(limit)||limit<1||limit>500)throw Error('Provide a past evaluation time and a limit from 1 to 500');
 const rows=dataset.rows.filter(row=>row.entity===coin&&Number.isFinite(row.at)&&row.at>=0&&row.at<=evaluated_at&&(before_at===null||row.at<before_at)).sort((a,b)=>a.at-b.at),counts=new Map();for(const row of rows)counts.set(row.at,(counts.get(row.at)||0)+1);
 const valid=rows.filter(row=>counts.get(row.at)===1&&ids.every(id=>{const fact=row.facts?.[id];return Number.isFinite(fact?.value)&&fact.value>=0&&Number.isFinite(fact.available_at)&&fact.available_at<=row.at&&typeof fact.source==='string'&&fact.source.length>0})&&Number.isFinite(row.facts[ids[0]].value+row.facts[ids[1]].value));
 if(!valid.length)throw Error('No complete buy and sell observations at the evaluation time');
 const selected=valid.slice(-limit),segments=[];for(const row of selected){let current=segments.at(-1);if(!current||row.at-current.rows.at(-1).at!==60){current={rows:[]};segments.push(current)}current.rows.push({at:row.at,buy:row.facts[ids[0]].value,sell:row.facts[ids[1]].value})}
 return {kind:'ironflow_flow_composition',coin,feature:'taker_flow_composition',unit:'USDC per minute',evaluated_at,before_at,dataset_sha256,next_before_at:valid.length>selected.length?selected[0].at:null,total:valid.length,returned:selected.length,truncated:valid.length>selected.length,segments,source:dataset.provenance,source_coverage:dataset.source_coverage,note:`Buy and sell are observed taker notional, not hypothetical strategy fills. Exchange timestamps do not verify historical publication or revision availability. ${dataset.note||''}`.trim()};
}

function ironflowTradeCandles(dataset,{evaluated_at,limit,before_at,dataset_sha256}){
 const coin=dataset.provenance?.coin,ids=['open_trade_price','high_trade_price','low_trade_price','last_trade_price'];
 if(typeof coin!=='string'||!/^#[0-9]+$/.test(coin)||dataset.source_coverage?.coin!==coin)throw Error('A qualified Ironflow contract is required');
 if(ids.some(id=>!dataset.features?.some(feature=>feature.id===id&&feature.unit==='USDC per contract')))throw Error('OHLC features are unavailable; reimport original fills to derive trade candles');
 const rows=dataset.rows.filter(row=>row.entity===coin&&Number.isFinite(row.at)&&row.at>=0&&row.at<=evaluated_at&&(before_at===null||row.at<before_at)).sort((a,b)=>a.at-b.at),counts=new Map();for(const row of rows)counts.set(row.at,(counts.get(row.at)||0)+1);
 const valid=rows.filter(row=>{if(counts.get(row.at)!==1||!ids.every(id=>{const f=row.facts?.[id];return Number.isFinite(f?.value)&&f.value>=0&&f.value<=1&&Number.isFinite(f.available_at)&&f.available_at<=row.at&&typeof f.source==='string'&&f.source.length>0}))return false;const [open,high,low,close]=ids.map(id=>row.facts[id].value);return low<=Math.min(open,close)&&high>=Math.max(open,close)&&low<=high});
 if(!valid.length)throw Error('No complete trade candles are available at the evaluation time');
 const selected=valid.slice(-limit),segments=[];for(const row of selected){let current=segments.at(-1);if(!current||row.at-current.rows.at(-1).at!==60){current={rows:[]};segments.push(current)}const [open,high,low,close]=ids.map(id=>row.facts[id].value);current.rows.push({at:row.at,open,high,low,close})}
 return {kind:'ironflow_trade_candles',coin,feature:'trade_candles',unit:'USDC per contract',evaluated_at,before_at,dataset_sha256,next_before_at:valid.length>selected.length?selected[0].at:null,total:valid.length,returned:selected.length,truncated:valid.length>selected.length,segments,source:dataset.provenance,source_coverage:dataset.source_coverage,note:'Observed crossed taker trade prices, not strategy fills. Missing minutes and ambiguous opens or closes are excluded. Exchange timestamps do not verify historical publication or revision availability.'};
}
