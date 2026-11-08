import {createHash} from 'node:crypto';

// Derive only from observed, available minute buckets for one exact contract.
export function deriveConsecutiveFlow(input,windows){
 if(input?.schema!=='research-dataset/v1'||input.product!=='ironflow_hip4'||input.provenance?.source_schema!=='ironflow-hyperliquid-outcomes/fills'||!/^#[0-9]+$/.test(input.provenance?.coin||'')||input.source_coverage?.coin!==input.provenance.coin||!Array.isArray(input.rows)||!input.rows.length||!Array.isArray(input.features)||!input.features.some(f=>f.id==='taker_flow_imbalance'&&f.unit==='dimensionless'))throw Error('A qualified single-contract flow dataset is required');
 if(!Array.isArray(windows)||!windows.length||windows.length>8||new Set(windows).size!==windows.length||windows.some(w=>!Number.isSafeInteger(w)||w<2||w>60))throw Error('Choose 1–8 distinct windows from 2 to 60 minutes');
 if(input.provenance.derived_features)throw Error('Dataset already contains derived features; start from the original intake');
 if(input.rows.some((row,i)=>row.entity!==input.provenance.coin||!row.facts||typeof row.facts!=='object'||Array.isArray(row.facts)||!Number.isSafeInteger(row.at)||row.at<0||row.at%60!==0||(i>0&&row.at<=input.rows[i-1].at)))throw Error('Ordered unique minute timestamps and facts for the exact contract are required');
 const ids=windows.map(w=>`taker_flow_imbalance_sma_${w}m`);if(input.features.some(f=>ids.includes(f.id))||input.rows.some(row=>ids.some(id=>Object.hasOwn(row.facts||{},id))))throw Error('A derived feature already exists');
 const output=structuredClone(input),source='Derived from consecutive Ironflow HIP-4 taker-flow imbalance';let history=[],last=null;
 for(const row of output.rows){const fact=row.facts?.taker_flow_imbalance;if(last!==null&&row.at-last!==60)history=[];if(!Number.isFinite(fact?.value)||fact.value< -1||fact.value>1||!Number.isFinite(fact.available_at)||fact.available_at>row.at||!fact.source)history=[];else history.push(fact.value);if(history.length>Math.max(...windows))history.shift();for(let i=0;i<windows.length;i++){const window=windows[i],values=history.slice(-window);row.facts[ids[i]]={value:values.length===window?values.reduce((a,b)=>a+b,0)/window:null,available_at:row.at,source};}last=row.at;}
 output.features.push(...windows.map((w,i)=>({id:ids[i],unit:'dimensionless',description:`Mean taker-flow imbalance over ${w} consecutive recorded one-minute buckets; unavailable across gaps or unavailable input.`})));
 output.provenance.derived_features={version:'ironflow-consecutive-flow/v1',input_dataset_sha256:createHash('sha256').update(JSON.stringify(input)).digest('hex'),windows_minutes:[...windows],method:'Arithmetic mean of available minute-end imbalance values; requires consecutive one-minute buckets.'};
 return output;
}
