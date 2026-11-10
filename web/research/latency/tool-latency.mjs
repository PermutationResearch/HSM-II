// Moved from core/ on 2026-11-08 to sit with the source deadlines; the host imports it from here.
// Measurements are process-local and contain only tool names and durations.
export function summarizeToolLatency(samples,threshold){
 const values=samples.map(x=>x.duration_ms).filter(x=>Number.isFinite(x)&&x>=0).sort((a,b)=>a-b);
 const percentile=p=>values.length?values[Math.ceil(values.length*p)-1]:null;
 const max=values.at(-1)||0,width=max?max/10:1,bins=Array.from({length:10},(_,i)=>({from:i*width,to:(i+1)*width,count:0}));
 for(const n of values)bins[Math.min(9,Math.floor(n/width))].count++;
 const validThreshold=Number.isFinite(threshold)&&threshold>0?threshold:null;
 return {kind:'tool_latency',count:values.length,p50:percentile(.5),p95:percentile(.95),p99:percentile(.99),bins,threshold_ms:validThreshold,over_threshold:validThreshold===null?null:values.filter(n=>n>validThreshold).length,scope:'Tool calls recorded in this workspace process since startup.'};
}
