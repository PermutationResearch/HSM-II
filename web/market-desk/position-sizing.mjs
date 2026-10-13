export const DEFAULT_RISK_BUDGET = Object.freeze({ riskPct: 0.5, stopPct: 2, totalRiskPct: 3, volatilityMode: 'intraday' });
const finite = (value) => typeof value === 'number' && Number.isFinite(value);

export function validateRiskBudget(value = DEFAULT_RISK_BUDGET) {
  const errors = [];
  if (!value || typeof value !== 'object') return ['Risk budget must be an object.'];
  for (const field of ['riskPct', 'stopPct', 'totalRiskPct']) {
    if (!finite(value[field]) || value[field] <= 0 || value[field] >= 100) errors.push(`${field} must be greater than 0 and less than 100%.`);
  }
  if (value.volatilityMode !== undefined && !['intraday', 'manual'].includes(value.volatilityMode)) errors.push('Sizing method must be intraday or manual.');
  return errors;
}

export function sizePosition({ capital, riskPct, stopPct, maxPositionPct, cashPct, volatility1mPct = null } = {}) {
  const errors = [];
  if (!finite(capital) || capital <= 0 || capital > Number.MAX_SAFE_INTEGER) errors.push('Portfolio value must be positive and no greater than the safe numeric limit.');
  for (const [name, value] of [['riskPct', riskPct], ['stopPct', stopPct]]) {
    if (!finite(value) || value <= 0 || value >= 100) errors.push(`${name} must be greater than 0 and less than 100%.`);
  }
  for (const [name, value] of [['maxPositionPct', maxPositionPct], ['cashPct', cashPct]]) {
    if (!finite(value) || value < 0 || value > 100) errors.push(`${name} must be between 0 and 100%.`);
  }
  if (volatility1mPct !== null && (!finite(volatility1mPct) || volatility1mPct < 0)) errors.push('One-minute volatility must be a nonnegative finite number or null.');
  if (errors.length) return { valid: false, errors };
  const effectiveStop = Math.max(stopPct, volatility1mPct === null ? 0 : 2 * volatility1mPct * Math.sqrt(15));
  if (!finite(effectiveStop) || effectiveStop >= 100) return { valid: false, errors: ['Effective stop must be less than 100%; observed volatility is too high for this sizing rule.'] };
  const caps = [{ value: riskPct / effectiveStop * 100, label: 'risk budget' }, { value: maxPositionPct, label: 'position / sector cap' }, { value: cashPct, label: 'available allocation' }];
  const limiting = caps.reduce((a, b) => b.value < a.value ? b : a);
  const positionPct = limiting.value;
  const positionUsd = capital * (positionPct / 100);
  return { valid: true, errors: [], positionPct, positionUsd, riskUsd: positionUsd * (effectiveStop / 100), stopPct: effectiveStop, limitingFactor: limiting.label };
}

// Intraday measurements are deliberately ephemeral; saved models retain assumptions only.
// A volatility of exactly zero is an idle market (identical prints), not a measurement: it is unavailable, as in the screener.
export function measuredVolatility(stock, nowMs = Date.now()) {
  const timestamp = stock?.intraday_asof;
  const age = nowMs / 1000 - timestamp;
  return stock?.intraday_status === 'ready' && finite(timestamp) && age >= -30 && age <= 180 && finite(stock.volatility_1m_pct) && stock.volatility_1m_pct > 0 ? stock.volatility_1m_pct : null;
}

export function plannedPortfolioRisk({ model, catalog = [], nowMs = Date.now() }) {
  const budget = model.riskBudget ?? DEFAULT_RISK_BUDGET;
  const errors = validateRiskBudget(budget);
  if (errors.length) return { valid: false, errors };
  const positions = model.positions.map((position) => {
    const stock = catalog.find((item) => item.token.toLowerCase() === position.token.toLowerCase());
    const volatility = budget.volatilityMode === 'manual' ? null : measuredVolatility(stock, nowMs);
    const missing = budget.volatilityMode !== 'manual' && volatility === null;
    const sizing = missing ? { valid: false, errors: ['Fresh intraday volatility is unavailable. Refresh data or explicitly choose Investor / manual downside.'] }
      : sizePosition({ capital: model.capital, riskPct: budget.riskPct, stopPct: budget.stopPct, maxPositionPct: 100, cashPct: 100, volatility1mPct: volatility });
    // Zero allocation has no exposure, but it still needs data before a target
    // can be suggested. Unknown risk in an invested holding blocks headroom.
    const sizingError = sizing.valid ? null : `${position.symbol}: ${sizing.errors.join(' ')}`;
    if (sizingError && position.targetWeight > 0) errors.push(sizingError);
    return { ...position, stopPct: sizing.valid ? sizing.stopPct : null, measured: volatility !== null, sizingError,
      exposurePct: position.targetWeight === 0 ? 0 : sizing.valid ? position.targetWeight * sizing.stopPct / 100 : null };
  });
  if (errors.length) return { valid: false, errors };
  const exposurePct = positions.reduce((sum, position) => sum + position.exposurePct, 0);
  return { valid: true, errors: [], positions, exposurePct, exposureUsd: model.capital * exposurePct / 100, budgetPct: budget.totalRiskPct, breached: exposurePct > budget.totalRiskPct + 1e-9 };
}

export function suggestPortfolioPosition({ model, token, catalog = [], nowMs = Date.now() }) {
  const plan = plannedPortfolioRisk({ model, catalog, nowMs });
  if (!plan.valid) return plan;
  const position = plan.positions.find((item) => item.token.toLowerCase() === token.toLowerCase());
  if (!position) return { valid: false, errors: ['Choose a holding to preview its allocation.'] };
  if (position.sizingError) return { valid: false, errors: [position.sizingError] };
  const other = plan.positions.filter((item) => item !== position);
  const remainingPct = Math.max(0, 100 - other.reduce((sum, item) => sum + item.targetWeight, 0));
  const sectorKey = (value) => value.trim().toLowerCase() || 'unclassified';
  const sectorRoom = Math.max(0, model.limits.sectorPct - other.filter((item) => sectorKey(item.sector) === sectorKey(position.sector)).reduce((sum, item) => sum + item.targetWeight, 0));
  const riskRoom = Math.max(0, plan.budgetPct - other.reduce((sum, item) => sum + item.exposurePct, 0));
  const budget = model.riskBudget ?? DEFAULT_RISK_BUDGET;
  const suggestion = sizePosition({ capital: model.capital, riskPct: budget.riskPct, stopPct: position.stopPct,
    maxPositionPct: Math.min(model.limits.positionPct, sectorRoom, riskRoom / position.stopPct * 100), cashPct: remainingPct });
  if (suggestion.valid && riskRoom / position.stopPct * 100 <= suggestion.positionPct + 1e-9) suggestion.limitingFactor = 'aggregate risk budget';
  return { ...suggestion, measured: position.measured, symbol: position.symbol };
}
