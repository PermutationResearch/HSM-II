// Compare observed book midpoints after each sampled condition, not executable returns.
import {createHash} from 'node:crypto';
export function reviewPolymarketWatch(watch, samples, {horizon_seconds=3600,evaluated_at=Math.floor(Date.now()/1000),truncated=false,evidence=null,expected_source_sha256=null}={}) {
 if(!Number.isSafeInteger(horizon_seconds)||horizon_seconds<300||horizon_seconds>604800)throw Error('Horizon must be between 300 and 604800 seconds');
 if(!Number.isSafeInteger(evaluated_at)||evaluated_at<0||evaluated_at>Math.floor(Date.now()/1000))throw Error('Evaluation time must not be in the future');
 const rows=samples.filter(s=>s.observed_at<=evaluated_at).sort((a,b)=>a.observed_at-b.observed_at);
 const source_sha256=createHash('sha256').update(JSON.stringify({watch:{id:watch.id,token_id:watch.token_id,threshold:watch.threshold,op:watch.op,frozen_at:watch.frozen_at},truncated,rows})).digest('hex');
 if(expected_source_sha256!==null&&expected_source_sha256!==source_sha256)throw Error('Recorded watch data changed; run a fresh review before inspecting observations');
 const usable=s=>typeof s.midpoint==='number'&&Number.isFinite(s.midpoint)&&s.midpoint>=0&&s.midpoint<=1;
 const breaks=[0];for(let i=1;i<rows.length;i++)breaks[i]=breaks[i-1]+(!usable(rows[i-1])||!usable(rows[i])||rows[i].observed_at-rows[i-1].observed_at>900?1:0);
 const group=()=>({observations:0,eligible:0,pending:0,no_exit:0,excluded_gap_or_missing:0,mean_change:null,mean_change_unit:'outcome token price',positive:0});
 const firing=group(),not_firing=group(),sums={true:0,false:0};let unavailable=0,end=0;
 const observations=[];
 const record=(i,status,extra={})=>{if(evidence&&i>=evidence.offset&&i<evidence.offset+evidence.limit){const row=rows[i];observations.push({observed_at:row.observed_at,midpoint:usable(row)?row.midpoint:null,firing:typeof row.firing==='boolean'?row.firing:null,status,...extra});}};
 for(let i=0;i<rows.length;i++){
  const row=rows[i];if(!usable(row)||typeof row.firing!=='boolean'){unavailable++;record(i,'unavailable');continue}
  const g=row.firing?firing:not_firing;g.observations++;const target=row.observed_at+horizon_seconds;
  if(target>evaluated_at){g.pending++;record(i,'pending',{target_at:target});continue}
  end=Math.max(end,i+1);while(end<rows.length&&rows[end].observed_at<target)end++;
  if(end===rows.length){g.no_exit++;record(i,'no_exit',{target_at:target});continue}
  if(rows[end].observed_at-target>900||breaks[end]!==breaks[i]){g.excluded_gap_or_missing++;record(i,'excluded_gap_or_missing',{target_at:target,exit_at:rows[end].observed_at});continue}
  const change=rows[end].midpoint-row.midpoint;g.eligible++;g.positive+=Number(change>0);sums[row.firing]+=change;record(i,'eligible',{target_at:target,exit_at:rows[end].observed_at,exit_midpoint:rows[end].midpoint,change});
 }
 for(const [key,g] of [['true',firing],['false',not_firing]])if(g.eligible)g.mean_change=sums[key]/g.eligible;
 return {schema:'polymarket-watch-forward/v1',watch,horizon_seconds,evaluated_at,source_sha256,coverage:{samples:rows.length,unavailable,truncated,first_at:rows[0]?.observed_at??null,last_at:rows.at(-1)?.observed_at??null},firing,not_firing,...(evidence?{observations,next_offset:evidence.offset+observations.length<rows.length?evidence.offset+observations.length:null}:{}),note:'Observed midpoint changes after sampled states, not fills, trading returns or paper P&L. Each observation is evaluated separately; horizons can overlap. Fees and execution costs are not modeled. The source hash identifies local recorded inputs.'};
}
