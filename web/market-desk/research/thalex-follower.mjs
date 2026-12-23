import {thalexHedgeTools} from './thalex-hedge.mjs';
export function thalexFollowerTools(thalex,options={}){
 const hedge=thalexHedgeTools(thalex,options)[0];
 return [{...hedge,name:'thalex_delta_follower_replay',description:'Replay a modeled perpetual position that follows the delta of a specified Thalex option, using aligned hourly option marks and IV plus perpetual marks and funding. Supply the exact option instrument, signed reference quantity, window, hedge period, threshold, tolerance and explicit cost_bps. It does not model an option hedge instrument.',handler:async a=>{
  const r=await hedge.handler({...a,quantity:-a.quantity});
  const rows=r.rows.map(x=>({time:x.time,reference_option_delta:-x.option_delta,perpetual_mark:x.perpetual_mark,follower_units:x.hedge_units,tracking_error:x.hedge_units+x.option_delta,price_pnl_usd:x.hedge_price_pnl_usd,funding_pnl_usd:x.funding_pnl_usd,cost_usd:x.cost_usd,total_pnl_usd:x.hedge_price_pnl_usd+x.funding_pnl_usd-x.cost_usd}));
  return {kind:'thalex_delta_follower_replay',source:r.source,instrument:a.instrument,reference_quantity:a.quantity,from:a.from,to:a.to,assumptions:{...r.assumptions,reference:'option delta is a target, not a held position'},aligned_bars:r.aligned_bars,rebalances:r.hedge_trades,rows,summary:rows.at(-1),note:'Modeled perpetual delta follower, not an actual bot or order. The reference option is not held and its P&L is excluded. Perpetual mark proxies the option forward for Black-76 delta; hourly bars may miss intrabar breaches. Funding and supplied turnover costs are included; the final perpetual remains open and its closing cost is excluded.'};
 }}];
}
