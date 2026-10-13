/**
 * Deterministic allocation math; weights and shocks are percentage points.
 * Concentration uses target equity weights as a share of total capital. HHI is
 * normalized within invested equities (0–10,000), excluding residual cash.
 * Turnover includes the cash leg, so investing 100% cash has 100% turnover.
 * Scenarios apply additive, user-entered shocks to target holdings, with cash
 * unchanged. They describe hypothetical outcomes, not predicted returns.
 * Capital is capped at Number.MAX_SAFE_INTEGER dollars; bounded weights and
 * shocks then keep all derived financial figures finite. Dollar amounts are
 * floating-point modeling estimates, not settlement accounting.
 * Sector tags match without case or surrounding whitespace; concentration
 * retains the first trimmed display label for each sector group.
 */
export function evaluatePortfolio(model) {
  const errors = [];
  const object = (value) => value !== null && typeof value === "object" && !Array.isArray(value);
  const number = (value, path, min, max) => {
    if (typeof value !== "number" || !Number.isFinite(value) || value < min || value > max) {
      errors.push(`${path} must be a finite number from ${min} to ${max}.`);
      return false;
    }
    return true;
  };
  if (!object(model)) return { valid: false, errors: ["Portfolio must be an object."] };
  if (model.schema !== "portfolio/v1") errors.push("Portfolio schema must be portfolio/v1.");
  if (typeof model.name !== "string") errors.push("Portfolio name must be text.");
  if (typeof model.capital !== "number" || !Number.isFinite(model.capital) || model.capital <= 0 || model.capital > Number.MAX_SAFE_INTEGER) {
    errors.push(`Portfolio capital must be a finite number greater than zero and no more than ${Number.MAX_SAFE_INTEGER} dollars.`);
  }
  if (!Array.isArray(model.positions) || model.positions.length > 100) {
    errors.push("Portfolio positions must be an array of at most 100 holdings.");
  }
  if (!object(model.limits)) errors.push("Concentration limits must be an object.");
  else {
    number(model.limits.positionPct, "Position limit", 0, 100);
    number(model.limits.sectorPct, "Sector limit", 0, 100);
  }
  if (!object(model.scenario)) errors.push("Scenario must be an object.");
  else {
    number(model.scenario.marketShockPct, "Market shock", -100, 100);
    number(model.scenario.sectorShockPct, "Sector shock", -100, 100);
    if (typeof model.scenario.sector !== "string") errors.push("Scenario sector must be text.");
  }
  const seen = new Set();
  const inputPositions = Array.isArray(model.positions) ? model.positions : [];
  for (const [index, position] of inputPositions.entries()) {
    const label = `Holding ${index + 1}`;
    if (!object(position)) { errors.push(`${label} must be an object.`); continue; }
    if (typeof position.token !== "string" || !/^0x[0-9a-f]{40}$/i.test(position.token)) {
      errors.push(`${label} needs a valid token contract address.`);
    } else {
      const token = position.token.toLowerCase();
      if (seen.has(token)) errors.push(`${label} repeats a token contract address.`);
      seen.add(token);
    }
    for (const field of ["symbol", "name", "sector"]) {
      if (typeof position[field] !== "string") errors.push(`${label} ${field} must be text.`);
    }
    number(position.currentWeight, `${label} current weight`, 0, 100);
    number(position.targetWeight, `${label} target weight`, 0, 100);
    number(position.shockPct, `${label} shock`, -100, 100);
  }
  if (errors.length) return { valid: false, errors };

  const currentWeight = inputPositions.reduce((sum, position) => sum + position.currentWeight, 0);
  const targetWeight = inputPositions.reduce((sum, position) => sum + position.targetWeight, 0);
  if (currentWeight > 100 + 1e-8) errors.push("Current holding weights exceed 100%.");
  if (targetWeight > 100 + 1e-8) errors.push("Target holding weights exceed 100%.");
  const sector = model.scenario.sector.trim().toLowerCase();
  const positions = inputPositions.map((position, index) => {
    const scenarioShockPct = model.scenario.marketShockPct + position.shockPct
      + (sector && position.sector.trim().toLowerCase() === sector ? model.scenario.sectorShockPct : 0);
    if (scenarioShockPct < -100) errors.push(`Holding ${index + 1} combined scenario shock is below -100%.`);
    const deltaPct = position.targetWeight - position.currentWeight;
    const scenarioContributionPct = position.targetWeight / 100 * scenarioShockPct;
    return {
      ...position, deltaPct, deltaUsd: model.capital * (deltaPct / 100),
      currentUsd: model.capital * (position.currentWeight / 100),
      targetUsd: model.capital * (position.targetWeight / 100),
      scenarioShockPct, scenarioContributionPct,
      scenarioPnlUsd: model.capital * (scenarioContributionPct / 100),
    };
  });
  if (errors.length) return { valid: false, errors };

  const currentCashPct = Math.max(0, 100 - currentWeight);
  const targetCashPct = Math.max(0, 100 - targetWeight);
  const sectors = new Map();
  const breaches = [];
  for (const position of positions) {
    const label = position.sector.trim() || "Unclassified";
    const key = label.toLowerCase();
    const group = sectors.get(key) || { sector: label, weightPct: 0 };
    group.weightPct += position.targetWeight;
    sectors.set(key, group);
    if (position.targetWeight > model.limits.positionPct) {
      breaches.push({ kind: "position", label: position.symbol || position.token,
        weightPct: position.targetWeight, limitPct: model.limits.positionPct });
    }
  }
  const sectorWeights = [...sectors.values()]
    .sort((a, b) => b.weightPct - a.weightPct || a.sector.localeCompare(b.sector));
  for (const item of sectorWeights) {
    if (item.weightPct > model.limits.sectorPct) {
      breaches.push({ kind: "sector", label: item.sector, weightPct: item.weightPct, limitPct: model.limits.sectorPct });
    }
  }
  const descending = positions.map((position) => position.targetWeight).sort((a, b) => b - a);
  const hhi = targetWeight ? positions.reduce((sum, position) => sum + (position.targetWeight / targetWeight * 100) ** 2, 0) : 0;
  const returnPct = positions.reduce((sum, position) => sum + position.scenarioContributionPct, 0);
  const pnlUsd = model.capital * (returnPct / 100);
  return {
    valid: true, errors: [], currentCashPct, targetCashPct, positions,
    concentration: { largestPct: descending[0] || 0, top5Pct: descending.slice(0, 5).reduce((sum, weight) => sum + weight, 0),
      hhi, effectivePositions: hhi ? 10000 / hhi : 0, sectors: sectorWeights, breaches },
    rebalance: {
      buysUsd: positions.reduce((sum, position) => sum + Math.max(0, position.deltaUsd), 0),
      sellsUsd: positions.reduce((sum, position) => sum + Math.max(0, -position.deltaUsd), 0),
      cashDeltaUsd: model.capital * ((targetCashPct - currentCashPct) / 100),
      turnoverPct: 0.5 * (positions.reduce((sum, position) => sum + Math.abs(position.deltaPct), 0) + Math.abs(targetCashPct - currentCashPct)),
    },
    scenario: { returnPct, pnlUsd, endingValue: model.capital + pnlUsd },
  };
}
