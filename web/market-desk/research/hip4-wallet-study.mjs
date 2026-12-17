// Exploratory trade-price prediction only: no order book, hypothetical fills or maker P&L.
export function compareWalletSignals(rows, { split, horizonMs = 60000, maxWaitMs = 120000, minSamples = 10 } = {}) {
  if (!Array.isArray(rows) || !Number.isFinite(split) || !Number.isFinite(horizonMs) || horizonMs <= 0 || !Number.isFinite(maxWaitMs) || maxWaitMs < horizonMs || !Number.isSafeInteger(minSamples) || minSamples < 1) throw Error('Invalid study parameters');
  if (rows.some(r => !Number.isFinite(r.at) || !Number.isFinite(r.price) || r.price < 0 || r.price > 1 || !['buy','sell'].includes(r.side))) throw Error('Invalid trade observation');
  const sorted = [...rows].sort((a,b) => a.at - b.at), observations = [];
  let j = 0, ambiguous = 0;
  for (const r of sorted) {
    while (j < sorted.length && sorted[j].at < r.at + horizonMs) j++;
    if (j === sorted.length || sorted[j].at > r.at + maxWaitMs) continue;
    let k = j + 1;
    while (k < sorted.length && sorted[k].at === sorted[j].at) k++;
    if (sorted.slice(j,k).some(x => x.price !== sorted[j].price)) { ambiguous++; continue; }
    const sign = r.side === 'buy' ? 1 : -1;
    observations.push({ ...r, outcome_at: sorted[j].at, signed_move: sign * (sorted[j].price - r.price) });
  }
  const train = observations.filter(r => r.at < split && r.outcome_at < split), holdout = observations.filter(r => r.at >= split);
  const global = train.length ? train.reduce((a,r) => a+r.signed_move,0)/train.length : null, wallets = new Map();
  for (const r of train) if (typeof r.wallet === 'string' && r.wallet) { const s=wallets.get(r.wallet) || {n:0,sum:0}; s.n++; s.sum+=r.signed_move; wallets.set(r.wallet,s); }
  const eligible = holdout.filter(r => global !== null && typeof r.wallet === 'string' && r.wallet && (wallets.get(r.wallet)?.n || 0) >= minSamples);
  const mse = errors => errors.length ? errors.reduce((a,x)=>a+x*x,0)/errors.length : null;
  const baselineErrors = eligible.map(r => r.signed_move-global), walletErrors = eligible.map(r => r.signed_move-wallets.get(r.wallet).sum/wallets.get(r.wallet).n);
  return { schema:'hip4-wallet-signal-study/v1', training:{samples:train.length,qualified_wallets:[...wallets.values()].filter(x=>x.n>=minSamples).length}, holdout:{samples:eligible.length,excluded_unqualified:holdout.length-eligible.length,baseline:{samples:eligible.length,mse:mse(baselineErrors)},wallet:{samples:eligible.length,mse:mse(walletErrors)}}, coverage:{input_trades:sorted.length,valid_outcomes:observations.length,ambiguous_outcomes:ambiguous}, assumptions:{split,horizon_ms:horizonMs,max_wait_ms:maxWaitMs,min_samples:minSamples}, note:'Retrospective last-trade price changes, not midpoint markouts, order-book fills or maker P&L. Exchange timestamps are used; historical publication and local receipt times are unverified. Results use only the exact contract supplied; overlapping outcomes and event dependence limit inference.'};
}
