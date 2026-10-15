import { evaluatePortfolio } from './portfolio-model.mjs';

// Original rules inspired by THELMA's thesis, allocation and review workflow.
// Catalog membership means the app has checked the token contract, not that
// the issuer, price feed or investment merit has been independently endorsed.
export const portfolioExamples = [
  {
    id: 'market-benchmark', name: 'Market benchmark', horizon: 'Investor · months to years',
    description: 'A transparent SPY-and-cash baseline for comparing deployment and stress loss.',
    rule: 'Allocate the requested invested budget to the unique verified SPY contract; retain the remainder as cash.',
    tradeoff: 'Single-ETF benchmark exception: the position and sector limits equal the invested budget. ETF holdings are not looked through.',
    reviewRule: 'Review monthly and when your cash needs change; the model does not time the market.',
  },
  {
    id: 'ai-value-chain', name: 'AI value chain', horizon: 'Investor · months to years',
    description: 'A thesis basket spanning chips, cloud and software, with explicit concentration constraints.',
    rule: 'Start with one-third of the invested budget per thesis sleeve, equally divided among its available verified candidates; then apply position and economic-sector caps.',
    tradeoff: 'Requires at least one name in every sleeve. Business roles are not independent sectors; caps can leave substantial cash.',
    reviewRule: 'Review quarterly and when the thesis changes. These rules do not assess valuation or forecast earnings.',
  },
  {
    id: 'momentum-leaders', name: 'Momentum leaders', horizon: 'Tactical · intraday, review every 15 minutes',
    description: 'A measured shortlist with positive short-window momentum and confirmed trading activity.',
    rule: 'Require positive 5m and 15m moves, 5m volume ratio ≥1 and positive measured 1m volatility. Choose the newest same-time cohort with at least three qualifying stocks; rank it by 15m move and equally budget up to five names.',
    tradeoff: 'Observed chain trades can differ from exchange prices. A momentum signal is not a return forecast, and sparse or stale data blocks the model.',
    reviewRule: 'Rebuild on fresh, aligned observations before acting and every 15 minutes. This is not a long-term investment signal.',
  },
  {
    id: 'inverse-volatility', name: 'Inverse-volatility basket', horizon: 'Tactical · intraday, review every 15 minutes',
    description: 'Allocate more of the starting budget to names with lower measured short-window volatility.',
    rule: 'Use scores of 1 / measured 1m volatility for a fixed single-stock universe; choose the newest same-time cohort with at least three fresh observations and apply position, sector and planned-risk caps.',
    tradeoff: 'This is not risk parity: correlations are unavailable, and minutes of volatility cannot estimate long-term portfolio risk.',
    reviewRule: 'Rebuild on fresh observations before acting and every 15 minutes. Low recent volatility does not mean low fundamental risk.',
  },
];

const tech = 'Technology';
const sectors = {
  AAPL: tech, NVDA: tech, AMD: tech, TSM: tech, ASML: tech, MSFT: tech, ORCL: tech,
  PLTR: tech, CRM: tech, ADBE: tech, NOW: tech, IBM: tech, MSTR: tech, SNDK: tech,
  AMZN: 'Consumer Discretionary', TSLA: 'Consumer Discretionary',
  GOOGL: 'Communication Services', META: 'Communication Services',
  JPM: 'Financials', V: 'Financials', XOM: 'Energy', JNJ: 'Healthcare',
  UNH: 'Healthcare', PG: 'Consumer Staples', CAT: 'Industrials',
};
const sleeves = [
  { role: 'Chips', symbols: ['NVDA', 'AMD', 'TSM', 'ASML'] },
  { role: 'Cloud', symbols: ['MSFT', 'AMZN', 'GOOGL', 'ORCL'] },
  { role: 'Software', symbols: ['PLTR', 'CRM', 'ADBE', 'NOW'] },
];
const finite = (value) => typeof value === 'number' && Number.isFinite(value);
const symbolOf = (row) => typeof row?.symbol === 'string' ? row.symbol.trim().toUpperCase() : '';
const defaults = { capital: 10000, investedPct: 80, positionCapPct: 20, sectorCapPct: 40, marketShockPct: -10 };

function validateOptions(options) {
  if (!options || typeof options !== 'object' || Array.isArray(options)) return ['Model options must be an object.'];
  const errors = [];
  if (!finite(options.capital) || options.capital <= 0 || options.capital > Number.MAX_SAFE_INTEGER) errors.push('Capital must be positive and within the safe numeric limit.');
  for (const key of ['investedPct', 'positionCapPct', 'sectorCapPct']) {
    if (!finite(options[key]) || options[key] <= 0 || options[key] > 100) errors.push(`${key} must be greater than zero and no greater than 100%.`);
  }
  if (!finite(options.marketShockPct) || Math.abs(options.marketShockPct) > 100) errors.push('Market shock must be from −100% to 100%.');
  if (!finite(options.nowMs) || options.nowMs <= 0 || options.nowMs > 8.64e15) errors.push('Observation clock must be a valid positive timestamp.');
  return errors;
}

function resolve(symbol, catalog, evidence) {
  const matches = catalog.filter((stock) => symbolOf(stock) === symbol);
  let reason;
  if (!matches.length) reason = 'Not in the verified catalog.';
  else if (matches.length !== 1) reason = 'Multiple contracts share this symbol; no contract was chosen.';
  else if (!/^0x[0-9a-f]{40}$/i.test(matches[0].token ?? '') || typeof matches[0].name !== 'string') reason = 'Catalog entry has invalid identity fields.';
  else if (catalog.filter((row) => typeof row?.token === 'string' && row.token.toLowerCase() === matches[0].token.toLowerCase()).length !== 1) reason = 'Contract appears more than once in the catalog.';
  if (reason) { evidence.excluded.push({ symbol, reason }); return null; }
  return { ...matches[0], symbol, token: matches[0].token.toLowerCase(), sector: sectors[symbol] ?? 'Broad-market ETF' };
}

function eligibleMeasurements(row, options, momentum) {
  const age = options.nowMs / 1000 - row.intraday_asof;
  if (row.intraday_status !== 'ready') return 'Intraday observations are not ready.';
  if (!finite(row.intraday_asof) || age < 0 || age > 180) return 'Observations must be no more than 180 seconds old and cannot be future-dated.';
  if (!finite(row.volatility_1m_pct) || row.volatility_1m_pct <= 0) return 'Needs positive measured 1m volatility (at least 16 contiguous minute observations).';
  if (2 * row.volatility_1m_pct * Math.sqrt(15) >= 100) return 'Observed volatility exceeds the supported planned-stop range.';
  if (momentum && (!finite(row.momentum_5m_pct) || !finite(row.momentum_15m_pct) || row.momentum_5m_pct <= 0 || row.momentum_15m_pct <= 0)) return 'Needs positive measured 5m and 15m momentum.';
  if (momentum && (!finite(row.volume_ratio_5m) || row.volume_ratio_5m < 1)) return 'Needs a measured 5m volume ratio of at least 1.';
  return null;
}

// Start from proportional scores, clip per-name caps, then scale each sector
// proportionally. Do not redistribute capped amounts or favor earlier rows.
// A final common risk scale can only reduce allocations. Residual stays cash.
function capAllocations(rows, options, tactical) {
  let allocations = rows.map((row) => {
    const stopPct = tactical ? Math.max(2, 2 * row.volatility_1m_pct * Math.sqrt(15)) : null;
    return { ...row, stopPct, targetWeight: Math.min(row.baseWeight, options.positionCapPct, tactical ? 0.5 / stopPct * 100 : 100) };
  });
  const sectorTotals = new Map();
  for (const row of allocations) sectorTotals.set(row.sector, (sectorTotals.get(row.sector) ?? 0) + row.targetWeight);
  allocations = allocations.map((row) => ({ ...row, targetWeight: row.targetWeight * Math.min(1, options.sectorCapPct / sectorTotals.get(row.sector)) }));
  if (tactical) {
    const riskPct = allocations.reduce((sum, row) => sum + row.targetWeight * row.stopPct / 100, 0);
    const scale = riskPct > 3 ? 3 / riskPct : 1;
    allocations = allocations.map((row) => ({ ...row, targetWeight: row.targetWeight * scale }));
  }
  // Round downward to avoid floating-point cap breaches, never up to fill cash.
  return allocations.map((row) => ({ ...row, targetWeight: Math.floor(row.targetWeight * 1e10) / 1e10 }));
}

export function buildExample(example, catalog, suppliedOptions = {}) {
  const selectedExample = portfolioExamples.find((entry) => entry.id === example?.id);
  const evidence = { eligibleCount: 0, selectedCount: 0, excluded: [], asof: null, ruleSummary: selectedExample?.rule ?? '', notes: [] };
  if (!suppliedOptions || typeof suppliedOptions !== 'object' || Array.isArray(suppliedOptions)) return { problems: ['Model options must be an object.'], evidence };
  const options = { ...defaults, nowMs: Date.now(), ...suppliedOptions };
  const problems = validateOptions(options);
  if (!selectedExample) problems.push('Choose a recognized strategy.');
  if (!Array.isArray(catalog)) problems.push('Verified stock catalog is unavailable.');
  if (problems.length) return { problems, evidence };
  const id = selectedExample.id;
  const tactical = id === 'momentum-leaders' || id === 'inverse-volatility';
  let rows = [];
  let limits = { positionPct: options.positionCapPct, sectorPct: options.sectorCapPct };
  if (id === 'market-benchmark') {
    const spy = resolve('SPY', catalog, evidence);
    if (!spy) problems.push('The benchmark requires one unique verified SPY contract.');
    else rows = [{ ...spy, targetWeight: options.investedPct }];
    limits = { positionPct: options.investedPct, sectorPct: options.investedPct };
    evidence.notes.push('ETF benchmark exception: position and sector limits equal the invested budget; underlying ETF exposure is not measured.');
    evidence.eligibleCount = rows.length;
  } else if (id === 'ai-value-chain') {
    for (const sleeve of sleeves) {
      const matches = sleeve.symbols.map((symbol) => resolve(symbol, catalog, evidence)).filter(Boolean);
      if (!matches.length) problems.push(`${sleeve.role} sleeve requires at least one verified candidate (${sleeve.symbols.join(', ')}).`);
      rows.push(...matches.map((row) => ({ ...row, thesisRole: sleeve.role, baseWeight: options.investedPct / 3 / matches.length })));
    }
    evidence.eligibleCount = rows.length;
    rows = capAllocations(rows, options, false);
    evidence.notes.push('Thesis sleeves start equally budgeted; caps can reduce them unequally. Chips, cloud and software can share Technology sector exposure. Missing candidates are not substituted.');
  } else {
    for (const symbol of Object.keys(sectors).sort()) {
      const row = resolve(symbol, catalog, evidence);
      if (!row) continue;
      const reason = eligibleMeasurements(row, options, id === 'momentum-leaders');
      if (reason) evidence.excluded.push({ symbol, reason });
      else rows.push(row);
    }
    const cohorts = new Map();
    for (const row of rows) {
      if (!cohorts.has(row.intraday_asof)) cohorts.set(row.intraday_asof, []);
      cohorts.get(row.intraday_asof).push(row);
    }
    const endpoint = [...cohorts.keys()].sort((a, b) => b - a).find((time) => cohorts.get(time).length >= 3);
    if (endpoint === undefined) {
      problems.push('At least three eligible stocks must share one fresh observation endpoint. No manual fallback is used.');
      for (const row of rows) evidence.excluded.push({ symbol: row.symbol, reason: 'Observation endpoint has fewer than three qualifying stocks.' });
      rows = [];
    } else {
      for (const row of rows) if (row.intraday_asof !== endpoint) evidence.excluded.push({ symbol: row.symbol, reason: 'Different observation endpoint from the newest qualifying same-time cohort.' });
      rows = cohorts.get(endpoint);
      evidence.asof = endpoint;
    }
    evidence.eligibleCount = rows.length;
    if (id === 'momentum-leaders') {
      rows.sort((a, b) => b.momentum_15m_pct - a.momentum_15m_pct || a.token.localeCompare(b.token));
      for (const row of rows.slice(5)) evidence.excluded.push({ symbol: row.symbol, reason: 'Eligible but outside the top five 15m momentum ranks.' });
      rows = rows.slice(0, 5).map((row) => ({ ...row, baseWeight: options.investedPct / Math.min(5, evidence.eligibleCount) }));
    } else {
      rows.sort((a, b) => a.token.localeCompare(b.token));
      // Normalize by the smallest volatility to avoid overflowing 1 / tiny vol.
      const minimumVol = Math.min(...rows.map((row) => row.volatility_1m_pct));
      const scoreSum = rows.reduce((sum, row) => sum + minimumVol / row.volatility_1m_pct, 0);
      rows = rows.map((row) => ({ ...row, baseWeight: options.investedPct * (minimumVol / row.volatility_1m_pct) / scoreSum }));
      evidence.notes.push('Inverse volatility is not risk parity: no correlations, covariance estimates or long-term risk estimates are used.');
    }
    rows = capAllocations(rows, options, true);
    evidence.notes.push('Planning rule: stop distance = max(2%, 2 × measured 1m volatility × √15); per-name planned loss ≤0.5% of capital, aggregate ≤3%. Stops are assumptions, not guaranteed maximum losses.');
    evidence.notes.push('Measurements are observed token trades, not consolidated equity exchange data. Saved observations are a historical snapshot and must be refreshed before reuse.');
  }
  evidence.notes.push('Capped amounts stay in cash; no optimizer reallocates the unused budget. All current holdings start at zero for a cash-funded deployment preview.');
  evidence.selectedCount = problems.length ? 0 : rows.length;
  if (problems.length) return { problems, evidence };
  const model = {
    schema: 'portfolio/v1', name: `Model · ${selectedExample.name}`, capital: options.capital,
    positions: rows.map((row) => ({ token: row.token, symbol: row.symbol, name: row.name, sector: row.sector, currentWeight: 0, targetWeight: row.targetWeight, shockPct: 0, ...(row.thesisRole ? { thesisRole: row.thesisRole } : {}) })),
    limits, scenario: { marketShockPct: options.marketShockPct, sector: '', sectorShockPct: 0 },
    riskBudget: { riskPct: 0.5, stopPct: 2, totalRiskPct: 3, volatilityMode: tactical ? 'intraday' : 'manual' },
    exampleOrigin: {
      id, label: selectedExample.name, source: 'https://www.thelmafinance.com/portfolio',
      note: 'Original rules inspired by THELMA workflow; not THELMA holdings, performance or forecasts.',
      generatedAt: options.nowMs, options: { ...options }, rules: { ...selectedExample }, evidence: structuredClone(evidence),
      observations: tactical ? rows.map((row) => ({ token: row.token, symbol: row.symbol, asof: row.intraday_asof, volatility1mPct: row.volatility_1m_pct, momentum5mPct: row.momentum_5m_pct ?? null, momentum15mPct: row.momentum_15m_pct ?? null, volumeRatio5m: row.volume_ratio_5m ?? null, stopPct: row.stopPct })) : [],
    },
  };
  const checked = evaluatePortfolio(model);
  return checked.valid ? { problems: [], model, evidence } : { problems: checked.errors, evidence };
}
