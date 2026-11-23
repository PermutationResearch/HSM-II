import {prepare,scoreRule} from './common-engine.mjs';

// Daily close-to-close illustration over one retained, uninterrupted segment.
export function replayFreeCryptoPortfolio(dataset,settings){
 const {features,rule,split,evaluated_at,holdout_end=null,initial_cash_usd,fee_bps}=settings;
 if(dataset?.product!=='free_crypto'||dataset.outcome?.unit!=='daily_return_pct')throw Error('A retained free-crypto daily-return dataset is required');
 if(!Number.isFinite(initial_cash_usd)||initial_cash_usd<=0||initial_cash_usd>1e9||!Number.isFinite(fee_bps)||fee_bps<0||fee_bps>1000)throw Error('Provide positive initial USD capital and fee_bps between 0 and 1000');
 scoreRule(dataset,{features,rule,split,evaluated_at,holdout_end});
 const prepared=prepare(dataset,features,evaluated_at),rows=prepared.rows.filter(row=>row.at>=split&&(holdout_end===null||(row.at<holdout_end&&row.outcome_end<holdout_end)));
 if(rows.length<2)throw Error('At least two complete daily outcomes are required');
 const entity=rows[0].entity,day=86400,needed=[...new Set(rule.flatMap(c=>[c.id,...(c.right_id===undefined?[]:[c.right_id])]))];
 if(rows.some((row,i)=>row.entity!==entity||row.outcome_end!==row.at+day||(i&&row.at!==rows[i-1].at+day)||row.outcome<=-100))throw Error('Replay requires one consecutive daily segment without gaps or duplicate observations');
 const observations=prepared.observed.filter(row=>row.at>=split&&row.at<=rows.at(-1).at);
 if(observations.length!==rows.length||observations.some((row,i)=>row.entity!==entity||row.at!==rows[i].at))throw Error('Recorded gaps, duplicates or unavailable outcomes prevent a continuous replay');
 if(rows.some(row=>needed.some(key=>!Number.isFinite(row.values[key]))))throw Error('Rule features are unavailable in the replay window');
 const fee=fee_bps/10000,states=[{name:'Rule',equity:initial_cash_usd,position:false,trades:0,peak:initial_cash_usd,max_drawdown_pct:0,returns:[]},{name:'Buy and hold',equity:initial_cash_usd,position:false,trades:0,peak:initial_cash_usd,max_drawdown_pct:0,returns:[]}],points=[{at:rows[0].at,rule_equity:initial_cash_usd,benchmark_equity:initial_cash_usd,rule_drawdown_pct:0,benchmark_drawdown_pct:0}];
 const matches=row=>rule.every(c=>{const right=c.right_id===undefined?c.value:row.values[c.right_id];return c.op==='>'?row.values[c.id]>right:row.values[c.id]<=right;});
 for(let i=0;i<rows.length;i++){
  const row=rows[i];for(const [index,state] of states.entries()){
   const before=state.equity,wanted=index===0?matches(row):true;
   if(wanted!==state.position){state.equity*=1-fee;state.position=wanted;state.trades++;}
   if(state.position)state.equity*=1+row.outcome/100;
   if(i===rows.length-1&&state.position){state.equity*=1-fee;state.position=false;state.trades++;}
   state.returns.push(state.equity/before-1);state.peak=Math.max(state.peak,state.equity);state.max_drawdown_pct=Math.min(state.max_drawdown_pct,(state.equity/state.peak-1)*100);
  }
  points.push({at:row.outcome_end,rule_equity:states[0].equity,benchmark_equity:states[1].equity,rule_drawdown_pct:(states[0].equity/states[0].peak-1)*100,benchmark_drawdown_pct:(states[1].equity/states[1].peak-1)*100});
 }
 const strategies=states.map(state=>{const mean=state.returns.reduce((a,b)=>a+b,0)/state.returns.length,variance=state.returns.length>1?state.returns.reduce((sum,value)=>sum+(value-mean)**2,0)/(state.returns.length-1):0;return {name:state.name,final_equity:state.equity,return_pct:(state.equity/initial_cash_usd-1)*100,max_drawdown_pct:state.max_drawdown_pct,annualized_sharpe:variance>0?mean/Math.sqrt(variance)*Math.sqrt(365):null,trades:state.trades};});
 return {schema:'free-crypto-portfolio/v1',entity,initial_cash_usd,fee_bps,periods:rows.length,starts_at:rows[0].at,ends_at:rows.at(-1).outcome_end,strategies,points,note:'Modeled long-or-cash close-to-close replay, not actual fills. Enters and exits at assumed daily closes; each buy or sell costs the specified basis points, including final liquidation. Assumes fractional units and zero cash yield; excludes spread, slippage, taxes and intraday drawdown. Sharpe uses daily modeled returns, a zero risk-free rate and 365-day annualization. Provider historical availability is assumed, not verified; selection and holdout are exploratory.'};
}
