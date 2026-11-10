// Public, bounded rule vocabulary. Liquidity is the pool model's virtual USD reserve, not TVL.
const choices = { pool_quote_gap_bps: [-50, -20, 0, 20, 50], virtual_usd_reserve: [100000, 1000000, 10000000], estimated_flow_15m_usd: [0] };
export const GAP_RULES = choices.pool_quote_gap_bps.flatMap(value => ['<=', '>'].map(op => ({ feature: 'pool_quote_gap_bps', op, value })));
const liquidityRules = choices.virtual_usd_reserve.flatMap(value => ['<=', '>'].map(op => ({ feature: 'virtual_usd_reserve', op, value })));
const flowRules = choices.estimated_flow_15m_usd.flatMap(value => ['<=', '>'].map(op => ({ feature: 'estimated_flow_15m_usd', op, value })));
export const RESEARCH_RULES = [...GAP_RULES, ...liquidityRules, ...GAP_RULES.flatMap(gap => liquidityRules.map(liquidity => ({ conditions: [gap, liquidity] }))), ...flowRules, ...GAP_RULES.flatMap(gap => flowRules.map(flow => ({ conditions: [gap, flow] })))];
export function validResearchRule(rule) {
  const conditions = rule?.conditions ?? [rule];
  return Array.isArray(conditions) && conditions.length >= 1 && conditions.length <= 2
    && conditions.every(c => choices[c?.feature]?.includes(c.value) && ['<=', '>'].includes(c.op))
    && (conditions.length === 1 || new Set(conditions.map(c => c.feature)).size === conditions.length);
}
export function validCustomResearchRule(rule) {
  if (!rule || typeof rule !== 'object' || Array.isArray(rule)) return false;
  const conditions = rule.conditions ?? [rule];
  return Array.isArray(conditions) && conditions.length >= 1 && conditions.length <= 2
    && conditions.every(c => c && Object.keys(c).every(k => ['feature', 'op', 'value'].includes(k))
      && Object.hasOwn(choices, c.feature) && ['<=', '>'].includes(c.op) && Number.isFinite(c.value))
    && (conditions.length === 1 || new Set(conditions.map(c => c.feature)).size === conditions.length)
    && (rule.conditions === undefined || Object.keys(rule).length === 1);
}
export function validSensitivitySpec(spec) {
  if (!spec || typeof spec !== 'object' || Array.isArray(spec) || Object.keys(spec).some(k => !['x', 'y'].includes(k))) return false;
  const validAxis = axis => axis && typeof axis === 'object' && !Array.isArray(axis)
    && Object.keys(axis).every(k => ['feature', 'op', 'thresholds'].includes(k))
    && Object.hasOwn(choices, axis.feature) && ['<=', '>'].includes(axis.op)
    && Array.isArray(axis.thresholds) && axis.thresholds.length > 0 && axis.thresholds.length <= 11
    && axis.thresholds.every(Number.isFinite);
  return validAxis(spec.x) && (spec.y === undefined || (validAxis(spec.y) && spec.x.feature !== spec.y.feature));
}
export function matchesResearchRule(rule, sample) {
  return (rule.conditions ?? [rule]).every(c => Number.isFinite(sample[c.feature]) && (c.op === '<=' ? sample[c.feature] <= c.value : sample[c.feature] > c.value));
}
