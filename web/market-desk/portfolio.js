import { portfolioNavigation } from './portfolio-navigation.mjs';
import { evaluatePortfolio } from './portfolio-model.mjs';
import { DEFAULT_RISK_BUDGET, validateRiskBudget, plannedPortfolioRisk, suggestPortfolioPosition } from './position-sizing.mjs';
import { portfolioExamples, buildExample } from './portfolio-examples.mjs';

const $ = (id) => document.getElementById(id);
const SAVED_KEY = 'rh-portfolio-models/v1';
const DRAFT_KEY = 'rh-portfolio-draft/v1';
const addressPattern = /^0x[0-9a-fA-F]{40}$/;
const freshModel = () => ({ schema: 'portfolio/v1', name: 'My portfolio', capital: 10000, positions: [], limits: { positionPct: 25, sectorPct: 40 }, scenario: { marketShockPct: 0, sector: '', sectorShockPct: 0 } });
const clone = (value) => JSON.parse(JSON.stringify(value));
const money = (value) => value.toLocaleString('en-US', { style: 'currency', currency: 'USD', maximumFractionDigits: 2 });
const pct = (value) => `${value.toFixed(2)}%`;
const signed = (value, format = pct) => `${value > 0 ? '+' : ''}${format(value)}`;
let model = freshModel();
let saved = [];
let catalog = [];
let savedBlocked = false;
let draftBlocked = false;
let catalogLoading = false;
let approachHorizon = 'investing';
const approachCopy = {
  'market-benchmark': ['Follow the broad market', 'SPY plus cash. A simple reference for longer-term investing.', 'One ETF; exempt from concentration caps.'],
  'ai-value-chain': ['Invest in the AI value chain', 'Spread an AI thesis across chips, cloud and software.', 'A focused theme; sector limits can leave extra cash.'],
  'momentum-leaders': ['Follow intraday momentum', 'Select stocks rising with supporting trading activity.', 'Short-term only · requires fresh measured data.'],
  'inverse-volatility': ['Balance recent price swings', 'Give smaller weights to stocks with larger recent swings.', 'Short-term only · does not account for correlations.'],
};
const storageWarnings = new Map();

function element(tag, text, className) {
  const node = document.createElement(tag);
  if (text !== undefined) node.textContent = text;
  if (className) node.className = className;
  return node;
}
function action(text, error = false) {
  const message = $('portfolio-action-message');
  message.textContent = text;
  message.classList.toggle('error', error);
  message.hidden = false;
}
function strategyOptions() {
  return { capital: $('model-capital').valueAsNumber, investedPct: $('strategy-invested').valueAsNumber,
    positionCapPct: $('strategy-position-cap').valueAsNumber, sectorCapPct: $('strategy-sector-cap').valueAsNumber,
    marketShockPct: $('strategy-shock').valueAsNumber, nowMs: Date.now() };
}
function renderExamples() {
  const options = strategyOptions();
  const comparison = [];
  const cards = portfolioExamples.map((example) => {
    const card = element('article', undefined, 'example-card');
    const availability = buildExample(example, catalog, options);
    const result = availability.model && evaluatePortfolio(availability.model);
    const ready = result?.valid && !availability.problems.length;
    const selected = model.exampleOrigin?.id === example.id;
    const copy = approachCopy[example.id];
    const button = element('button', selected ? 'Rebuild portfolio' : 'Choose this portfolio', 'btn98');
    button.setAttribute('aria-label', `${selected ? 'Rebuild' : 'Use'} ${example.name}`);
    card.classList.toggle('is-selected', selected);
    card.dataset.horizon = example.id === 'market-benchmark' || example.id === 'ai-value-chain' ? 'investing' : 'trading';
    card.hidden = card.dataset.horizon !== approachHorizon;
    button.type = 'button';
    button.dataset.example = example.id;
    button.disabled = !ready;
    card.append(element('p', `${example.id === 'market-benchmark' || example.id === 'ai-value-chain' ? 'Investing · months to years' : 'Trading · review every 15 min'}${selected ? ' · Current approach' : ''}`, 'strategy-horizon'), element('h3', copy[0]), element('p', copy[1]));
    if (ready) {
      card.append(element('p', `${availability.model.positions.length} ${availability.model.positions.length === 1 ? 'holding' : 'holdings'} · ${Math.round(result.targetCashPct)}% cash`, 'example-weights'));
    } else card.append(element('p', 'Unavailable — see why in “How it works”.', 'example-availability'));
    card.append(element('p', copy[2], 'fine-print'));
    const method = element('details', undefined, 'strategy-method');
    method.append(element('summary', 'How it works'), element('p', example.name), element('p', example.rule), element('p', example.tradeoff), element('p', example.reviewRule));
    if (!ready) method.append(element('p', availability.problems.join(' '), 'example-availability'));
    if (ready) method.append(element('p', `${availability.model.positions.map((position) => `${position.symbol} ${pct(position.targetWeight)}`).join(' · ')} · Cash ${pct(result.targetCashPct)}`));
    const evidence = availability.evidence;
    if (evidence) {
      if (evidence.asof) method.append(element('p', `Observation snapshot: ${window.desktopPreferences.formatDate(evidence.asof * 1000)}. Freshness is checked again when loading.`, 'fine-print'));
      method.append(element('p', `${evidence.eligibleCount} eligible · ${evidence.selectedCount} selected${evidence.asof ? ` · Data as of ${window.desktopPreferences.formatDate(evidence.asof * 1000)}` : ''}`));
      for (const note of evidence.notes || []) method.append(element('p', note));
      if (evidence.excluded?.length) {
        const excluded = element('ul');
        for (const item of evidence.excluded) excluded.append(element('li', `${item.symbol}: ${item.reason}`));
        method.append(excluded);
      }
    }
    card.append(method);
    card.append(button);
    const row = element('tr');
    row.dataset.strategy = example.id;
    const sector = result?.valid ? result.concentration.sectors[0] : null;
    for (const value of [example.name, example.horizon, ready ? String(availability.model.positions.length) : 'Unavailable',
      ready ? pct(result.targetCashPct) : '—', ready ? pct(result.concentration.largestPct) : '—',
      ready && sector ? `${sector.sector} ${pct(sector.weightPct)}` : '—', ready ? signed(result.scenario.pnlUsd, money) : '—']) row.append(element('td', value));
    comparison.push(row);
    return card;
  });
  $('portfolio-examples').replaceChildren(...cards);
  $('strategy-comparison-body').replaceChildren(...comparison);
}
document.querySelector('.horizon-switch').addEventListener('click', (event) => {
  const button = event.target.closest('button[data-horizon]');
  if (!button) return;
  approachHorizon = button.dataset.horizon;
  for (const item of document.querySelectorAll('.horizon-switch button')) item.setAttribute('aria-pressed', String(item === button));
  for (const card of document.querySelectorAll('.example-card')) card.hidden = card.dataset.horizon !== approachHorizon;
  $('horizon-description').textContent = approachHorizon === 'investing' ? 'Plan for months to years. Start with the broad market or an AI theme.' : 'Short-term models using observed chain trades. Review every 15 minutes; fresh data is required.';
});
function storageMessage(key, message) {
  if (message) storageWarnings.set(key, message);
  else storageWarnings.delete(key);
  const node = $('portfolio-storage-message');
  node.classList.toggle('error', storageWarnings.size > 0);
  node.textContent = storageWarnings.size ? [...storageWarnings.values()].join(' ') : 'Valid drafts are kept in this browser. Export a copy to keep a backup.';
}
function validate(value) {
  try {
    const result = evaluatePortfolio(value);
    const errors = validateRiskBudget(value?.riskBudget ?? DEFAULT_RISK_BUDGET);
    return errors.length ? { valid: false, errors: [...(result.errors || []), ...errors] } : result;
  }
  catch { return { valid: false, errors: ['The model could not be evaluated. Check its structure and numeric fields.'] }; }
}
function restoreStorage() {
  try {
    const raw = localStorage.getItem(SAVED_KEY);
    if (raw !== null) {
      const parsed = JSON.parse(raw);
      if (!Array.isArray(parsed) || parsed.some((entry) => !entry || typeof entry.id !== 'string' || !entry.id || typeof entry.savedAt !== 'string' || !Number.isFinite(Date.parse(entry.savedAt)) || !validate(entry.model).valid) || new Set(parsed.map((entry) => entry.id)).size !== parsed.length) throw new Error('Invalid saved library');
      saved = parsed;
    }
  } catch {
    savedBlocked = true;
    storageMessage('library', 'Saved models cannot be read. The stored library will not be overwritten; you can still edit and export models.');
  }
  try {
    const raw = localStorage.getItem(DRAFT_KEY);
    if (raw !== null) {
      const parsed = JSON.parse(raw);
      if (!validate(parsed).valid) throw new Error('Invalid draft');
      model = parsed;
    }
  } catch {
    draftBlocked = true;
    storageMessage('draft', 'The stored draft could not be read. Automatic draft saving is paused to preserve it; export your changes to keep them.');
  }
}
function persistDraft() {
  if (draftBlocked) return;
  try {
    localStorage.setItem(DRAFT_KEY, JSON.stringify(model));
    storageMessage('draft-write', '');
  } catch {
    storageMessage('draft-write', 'Draft storage is unavailable or full. Changes remain in this page only; export a copy before leaving.');
  }
}
function savedOptions(selected = '') {
  const options = [new Option(saved.length ? 'Choose a saved model…' : 'No saved models', '')];
  for (const entry of saved) options.push(new Option(`${entry.model.name} · ${window.desktopPreferences.formatDate(entry.savedAt)}`, entry.id));
  $('saved-models').replaceChildren(...options);
  $('saved-models').value = selected;
  $('model-load').disabled = !selected;
}
function setFields() {
  $('model-name').value = model.name;
  $('model-capital').value = model.capital;
  $('position-limit').value = model.limits.positionPct;
  $('sector-limit').value = model.limits.sectorPct;
  $('market-shock').value = model.scenario.marketShockPct;
  $('scenario-sector').value = model.scenario.sector;
  $('sector-shock').value = model.scenario.sectorShockPct;
  const budget = model.riskBudget ?? DEFAULT_RISK_BUDGET;
  $('risk-per-position').value = budget.riskPct;
  $('risk-stop').value = budget.stopPct;
  $('risk-total').value = budget.totalRiskPct;
  $('risk-mode').value = budget.volatilityMode ?? 'intraday';
}
function readFields() {
  model.name = $('model-name').value;
  model.capital = $('model-capital').valueAsNumber;
  model.limits.positionPct = $('position-limit').valueAsNumber;
  model.limits.sectorPct = $('sector-limit').valueAsNumber;
  model.scenario.marketShockPct = $('market-shock').valueAsNumber;
  model.scenario.sector = $('scenario-sector').value;
  model.scenario.sectorShockPct = $('sector-shock').valueAsNumber;
  const riskBudget = { riskPct: $('risk-per-position').valueAsNumber, stopPct: $('risk-stop').valueAsNumber, totalRiskPct: $('risk-total').valueAsNumber, volatilityMode: $('risk-mode').value };
  if (model.riskBudget || Object.keys(riskBudget).some((key) => riskBudget[key] !== DEFAULT_RISK_BUDGET[key])) model.riskBudget = riskBudget;
  for (const row of $('positions-body').querySelectorAll('tr[data-token]')) {
    const position = model.positions.find((item) => item.token.toLowerCase() === row.dataset.token.toLowerCase());
    for (const input of row.querySelectorAll('[data-field]')) position[input.dataset.field] = input.type === 'number' ? input.valueAsNumber : input.value;
  }
}
function positionInput(row, position, field, label, type = 'number') {
  const td = element('td');
  const input = element('input');
  input.type = type;
  input.value = position[field];
  input.dataset.field = field;
  input.setAttribute('aria-label', `${position.symbol} ${label}`);
  if (type === 'number') {
    input.step = 'any';
    input.min = field === 'shockPct' ? '-100' : '0';
    input.max = '100';
  } else {
    input.setAttribute('list', 'sector-tags');
    input.maxLength = 80;
  }
  td.append(input);
  row.append(td);
}
function renderRows() {
  const fragment = document.createDocumentFragment();
  for (const position of model.positions) {
    const row = element('tr');
    row.dataset.token = position.token;
    const identity = element('td');
    const link = element('a', position.symbol, 'stock-symbol');
    link.href = `/verify/${position.token}`;
    identity.append(link, element('span', position.name, 'stock-detail'));
    const address = element('span', `${position.token.slice(0, 6)}…${position.token.slice(-4)}`, 'stock-detail stock-address');
    address.title = position.token;
    identity.append(address);
    row.append(identity);
    positionInput(row, position, 'currentWeight', 'current weight %');
    positionInput(row, position, 'targetWeight', 'target weight %');
    positionInput(row, position, 'sector', 'sector tag', 'text');
    positionInput(row, position, 'shockPct', 'stock shock %');
    for (const field of ['deltaPct', 'deltaUsd', 'scenarioContributionPct']) {
      const td = element('td', '—', 'num');
      td.dataset.result = field;
      row.append(td);
    }
    const removeCell = element('td');
    const button = element('button', 'Remove', 'btn98');
    button.type = 'button';
    button.dataset.remove = position.token;
    button.setAttribute('aria-label', `Remove ${position.symbol}`);
    removeCell.append(button);
    row.append(removeCell);
    fragment.append(row);
  }
  if (!model.positions.length) {
    const row = element('tr');
    const td = element('td', 'Your model starts with 100% cash. Add a stock above, then enter current and target weights.', 'portfolio-empty');
    td.colSpan = 9;
    row.append(td);
    fragment.append(row);
  }
  $('positions-body').replaceChildren(fragment);
  const selected = $('risk-holding').value;
  $('risk-holding').replaceChildren(...(model.positions.length ? model.positions.map((position) => new Option(`${position.symbol} · ${position.token.slice(0, 6)}…${position.token.slice(-4)}`, position.token)) : [new Option('Add a holding first', '')]));
  if (model.positions.some((position) => position.token === selected)) $('risk-holding').value = selected;
}
function metrics(pairs) {
  const dl = element('dl', undefined, 'metrics');
  for (const [label, value] of pairs) {
    const line = element('div');
    line.append(element('dt', label), element('dd', value));
    dl.append(line);
  }
  return dl;
}
function renderOverview(result) {
  const overview = $('portfolio-overview');
  if (!result.valid) {
    overview.replaceChildren(element('p', 'Check the highlighted inputs to update your preview.', 'notice error'));
    return;
  }
  if (!model.positions.length) {
    overview.replaceChildren(element('p', 'Your money starts in cash. Choose an approach above, or add your own holdings.', 'overview-empty'));
    return;
  }
  const layout = element('div', undefined, 'overview-layout');
  const allocation = element('div');
  allocation.append(element('h3', 'Where your money goes'));
  const table = element('table', undefined, 'overview-table');
  const head = element('thead');
  const headings = element('tr');
  for (const text of ['Holding', 'Weight', 'Amount']) { const th = element('th', text); th.scope = 'col'; headings.append(th); }
  head.append(headings);
  const body = element('tbody');
  const positions = [...model.positions].filter((p) => p.targetWeight > 0).sort((a, b) => b.targetWeight - a.targetWeight);
  for (const position of [...positions, { symbol: 'Cash', targetWeight: result.targetCashPct }]) {
    const row = element('tr');
    row.append(element('td', position.symbol), element('td', pct(position.targetWeight)), element('td', money(model.capital * position.targetWeight / 100)));
    body.append(row);
  }
  table.append(head, body);
  allocation.append(table);
  const impact = element('div', undefined, 'overview-impact');
  impact.append(element('h3', 'What to know'));
  impact.append(metrics([['Kept in cash', money(model.capital * result.targetCashPct / 100)], ['Largest holding', pct(result.concentration.largestPct)]]));
  const sector = result.concentration.sectors[0];
  if (sector) impact.append(element('p', `Largest sector: ${sector.sector} (${pct(sector.weightPct)}).`, 'fine-print'));
  const shock = model.scenario.marketShockPct;
  impact.append(element('h3', `If the market ${shock < 0 ? 'falls' : shock > 0 ? 'rises' : 'moves'} ${pct(Math.abs(shock))}`));
  impact.append(element('p', signed(result.scenario.pnlUsd, money), 'scenario-impact'));
  impact.append(element('p', `Modeled value: ${money(result.scenario.endingValue)}. Cash is unchanged.`, 'fine-print'));
  if (model.scenario.sectorShockPct !== 0 || model.positions.some((p) => p.shockPct !== 0)) impact.append(element('p', 'Includes your additional sector or stock shocks.', 'fine-print'));
  impact.append(element('p', 'A hypothetical scenario, not a forecast or maximum loss.', 'fine-print'));
  const edit = element('button', 'Change stress test', 'btn98');
  edit.id = 'edit-stress';
  edit.type = 'button'; edit.addEventListener('click', () => openTool('scenario-tools', 'market-shock'));
  impact.append(edit);
  for (const breach of result.concentration.breaches) impact.append(element('p', `${breach.label} exceeds your ${breach.kind} limit: ${pct(breach.weightPct)} versus ${pct(breach.limitPct)}.`, 'notice error'));
  if (model.exampleOrigin?.id === 'market-benchmark') impact.append(element('p', 'SPY is a single-ETF benchmark, exempt from stock and sector caps.', 'fine-print'));
  if (model.exampleOrigin?.evidence?.asof) impact.append(element('p', `Intraday snapshot: ${window.desktopPreferences.formatDate(model.exampleOrigin.evidence.asof * 1000)}. Rebuild to check fresh data.`, 'fine-print'));
  impact.append(element('p', 'Model rules are unbacktested. Review the assumptions before using this allocation.', 'fine-print'));
  layout.append(allocation, impact);
  overview.replaceChildren(layout);
}
function openTool(id, focusId) {
  showPortfolioView('portfolio');
  $(id).open = true;
  $(focusId).focus();
  $(focusId).scrollIntoView({ block: 'center', behavior: 'instant' });
}
$('edit-portfolio').addEventListener('click', () => openTool('holdings-tools', 'stock-picker'));
function renderSummary(result) {
  const c = result.concentration;
  const nodes = [metrics([
    ['Largest position · total portfolio', pct(c.largestPct)],
    ['Top five · total portfolio', pct(c.top5Pct)],
    ['Invested concentration · HHI', c.hhi.toFixed(0)],
    ['Effective invested positions', c.effectivePositions.toFixed(2)],
    ['Target cash', pct(result.targetCashPct)],
  ])];
  nodes.push(element('p', 'HHI and effective positions exclude cash and normalize invested weights. Fewer effective positions means more concentration.', 'fine-print'));
  if (c.breaches.length) {
    const list = element('ul', undefined, 'limit-list');
    for (const breach of c.breaches) list.append(element('li', `${breach.label}: ${pct(breach.weightPct)} exceeds ${pct(breach.limitPct)} ${breach.kind} limit.`));
    nodes.push(list);
  } else nodes.push(element('p', 'No target concentration limit breaches.'));
  if (c.sectors.length) {
    const list = element('ul', undefined, 'sector-list');
    for (const sector of c.sectors) list.append(element('li', `${sector.sector}: ${pct(sector.weightPct)}`));
    nodes.push(element('p', 'Target exposure by manual sector tag:', 'fine-print'), list);
  }
  $('portfolio-summary').replaceChildren(...nodes);
  const r = result.rebalance;
  $('portfolio-rebalance').replaceChildren(
    element('p', pct(r.turnoverPct), 'result-primary'),
    element('p', 'One-way allocation turnover', 'result-caption'),
    metrics([['Add to stocks', money(r.buysUsd)], ['Reduce stocks', money(r.sellsUsd)], ['Cash change', signed(r.cashDeltaUsd, money)], ['Current cash', money(model.capital * result.currentCashPct / 100)], ['Target cash', money(model.capital * result.targetCashPct / 100)]]),
  );
  const s = result.scenario;
  const scenarioNodes = [element('p', signed(s.returnPct), 'result-primary'), element('p', 'Hypothetical target portfolio return', 'result-caption'), metrics([['Portfolio gain / loss', signed(s.pnlUsd, money)], ['Ending model value', money(s.endingValue)]])];
  if (model.scenario.sector.trim() && !model.positions.some((position) => position.sector.trim().toLowerCase() === model.scenario.sector.trim().toLowerCase())) scenarioNodes.push(element('p', 'No position matches the scenario sector tag. Its additional shock affects no holdings.', 'notice'));
  if (!model.scenario.sector.trim() && model.scenario.sectorShockPct !== 0) scenarioNodes.push(element('p', 'Choose a sector tag to apply the additional sector shock.', 'notice'));
  $('portfolio-scenario').replaceChildren(...scenarioNodes);
}
function calculate(persist = false) {
  const origin = $('portfolio-example-origin');
  origin.hidden = !model.exampleOrigin || typeof model.exampleOrigin.label !== 'string';
  origin.textContent = origin.hidden ? '' : `Started from ${model.exampleOrigin.label}.${Number.isFinite(model.exampleOrigin.generatedAt) ? ` Rule snapshot generated ${window.desktopPreferences.formatDate(model.exampleOrigin.generatedAt)}; rebuild the model to refresh its selections.` : ''} Weights remain editable. These are original model assumptions, not THELMA holdings or forecasts.`;
  const result = validate(model);
  renderOverview(result);
  const errors = $('portfolio-errors');
  errors.hidden = result.valid;
  $('model-save').disabled = !result.valid || savedBlocked;
  $('model-export').disabled = !result.valid;
  if (!result.valid) {
    const list = element('ul');
    for (const message of result.errors) list.append(element('li', message));
    errors.replaceChildren(list);
    for (const id of ['portfolio-summary', 'portfolio-rebalance', 'portfolio-scenario']) $(id).replaceChildren(element('p', 'Correct the inputs above to calculate this model.'));
    for (const node of $('positions-body').querySelectorAll('[data-result]')) node.textContent = '—';
    for (const id of ['current-cash', 'target-cash', 'cash-delta']) $(id).textContent = '—';
    renderRisk(false);
    $('portfolio-status').textContent = 'Invalid inputs · calculations and saving paused';
    return result;
  }
  errors.replaceChildren();
  $('current-cash').textContent = pct(result.currentCashPct);
  $('target-cash').textContent = pct(result.targetCashPct);
  $('cash-delta').textContent = signed(result.rebalance.cashDeltaUsd, money);
  for (const row of $('positions-body').querySelectorAll('tr[data-token]')) {
    const position = result.positions.find((item) => item.token.toLowerCase() === row.dataset.token.toLowerCase());
    row.querySelector('[data-result="deltaPct"]').textContent = signed(position.deltaPct);
    row.querySelector('[data-result="deltaUsd"]').textContent = signed(position.deltaUsd, money);
    const contribution = row.querySelector('[data-result="scenarioContributionPct"]');
    contribution.textContent = `${signed(position.scenarioContributionPct)} · ${signed(position.scenarioPnlUsd, money)}`;
    contribution.title = `Combined position shock: ${signed(position.scenarioShockPct)}`;
  }
  renderSummary(result);
  renderRisk(true);
  $('portfolio-status').textContent = `${model.positions.length} positions · current cash ${pct(result.currentCashPct)} · target cash ${pct(result.targetCashPct)}`;
  if (persist) persistDraft();
  return result;
}
function renderRisk(valid = validate(model).valid) {
  const total = $('portfolio-risk-total');
  const preview = $('portfolio-risk-preview');
  $('risk-apply').disabled = true;
  if (!valid) {
    total.textContent = 'Correct model inputs to calculate planned risk.';
    preview.textContent = 'Sizing is paused while the model is invalid.';
    return;
  }
  const plan = plannedPortfolioRisk({ model, catalog });
  if (!plan.valid) {
    total.textContent = plan.errors.join(' ');
    total.classList.add('error');
    preview.textContent = plan.errors.join(' ');
    return;
  }
  total.classList.toggle('error', plan.breached);
  const manual = model.riskBudget?.volatilityMode === 'manual';
  total.textContent = `Combined planned stop exposure: ${pct(plan.exposurePct)} · ${money(plan.exposureUsd)} of portfolio value. Budget: ${pct(plan.budgetPct)}.${plan.breached ? ' Risk budget exceeded.' : ' Within the planned risk budget.'} ${manual ? 'Investor mode: all holdings use your holding-horizon downside assumption; minute volatility is ignored.' : `${plan.positions.filter((position) => position.targetWeight > 0 && position.measured).length} invested holdings use fresh measured volatility. Zero-weight holdings have no planned exposure; sizing them still requires fresh data.`}`;
  const suggestion = suggestPortfolioPosition({ model, catalog, token: $('risk-holding').value });
  if (!suggestion.valid) { preview.textContent = suggestion.errors.join(' '); return; }
  preview.textContent = `${suggestion.symbol}: suggested target ${pct(suggestion.positionPct)} · ${money(suggestion.positionUsd)}. Planned stop ${pct(suggestion.stopPct)}; modeled loss at stop ${money(suggestion.riskUsd)}. Limited by ${suggestion.limitingFactor}. ${manual ? 'Investor downside assumption: uses your entered distance for your intended holding horizon; intraday volatility is ignored.' : 'Uses fresh one-minute volatility and your stop floor.'} Other target weights stay unchanged.`;
  $('risk-apply').disabled = false;
}
$('risk-holding').addEventListener('change', () => renderRisk());
$('risk-apply').addEventListener('click', () => {
  readFields();
  if (!calculate().valid) return;
  const token = $('risk-holding').value;
  const suggestion = suggestPortfolioPosition({ model, catalog, token });
  if (!suggestion.valid) return;
  const position = model.positions.find((item) => item.token === token);
  // Round downward so displayed precision never consumes more than the budget.
  position.targetWeight = Math.floor(suggestion.positionPct * 1000000) / 1000000;
  renderRows();
  calculate(true);
  action(`Applied ${pct(position.targetWeight)} target for ${position.symbol}. Other holdings were preserved. Review the rebalance preview before saving.`);
});
function replaceModel(next) {
  model = clone(next);
  setFields();
  renderRows();
  calculate(true);
  renderExamples();
  showPortfolioView('portfolio');
}
function addStock(token) {
  const stock = catalog.find((item) => item.token.toLowerCase() === token.toLowerCase());
  if (!stock) { action('That stock is not available in the verified catalog. Existing model positions remain editable.', true); return false; }
  if (model.positions.some((item) => item.token.toLowerCase() === token.toLowerCase())) { action(`${stock.symbol} is already in this model.`); return true; }
  readFields();
  model.positions.push({ token: stock.token, symbol: stock.symbol, name: stock.name, sector: 'Unclassified', currentWeight: 0, targetWeight: 0, shockPct: 0 });
  renderRows();
  calculate(true);
  action(`${stock.symbol} added. Enter its current and target weights.`);
  return true;
}
async function loadCatalog() {
  if (catalogLoading) return;
  catalogLoading = true;
  $('catalog-retry').disabled = true;
  $('strategy-refresh').disabled = true;
  const controller = new AbortController();
  const timeout = setTimeout(() => controller.abort(), 12000);
  try {
    const response = await fetch('/api/stocks', { cache: 'no-store', signal: controller.signal });
    if (!response.ok) throw new Error(`HTTP ${response.status}`);
    const data = await response.json();
    if (data.schema !== 'stocks/v1' || data.chain_id !== 4663 || !Array.isArray(data.rows) || data.rows.some((row) => !row || !addressPattern.test(row.token) || typeof row.symbol !== 'string' || !row.symbol.trim() || typeof row.name !== 'string')) throw new Error('Invalid catalog');
    catalog = data.rows.sort((a, b) => a.symbol.localeCompare(b.symbol));
    $('stock-picker').replaceChildren(new Option(catalog.length ? 'Choose a stock…' : 'No verified stocks available', ''), ...catalog.map((stock) => new Option(`${stock.symbol} · ${stock.name} · ${stock.token.slice(0, 6)}…${stock.token.slice(-4)}`, stock.token)));
    $('stock-picker').disabled = !catalog.length;
    $('add-stock').disabled = true;
    $('catalog-status').classList.remove('error');
    $('catalog-status').textContent = `${catalog.length} verified stocks / ETFs available. Portfolio calculations use your weights and capital, not live execution prices.`;
    const url = new URL(window.location.href);
    const requested = url.searchParams.get('add');
    if (requested) {
      if (addressPattern.test(requested)) { addStock(requested); showPortfolioView('portfolio'); $('holdings-tools').open = true; }
      else action('The requested stock address is invalid.', true);
      if (url.searchParams.get('size') === '1' && model.positions.some((position) => position.token.toLowerCase() === requested.toLowerCase())) {
        $('risk-holding').value = model.positions.find((position) => position.token.toLowerCase() === requested.toLowerCase()).token;
        action('Portfolio Lab uses this model’s value and risk assumptions. Review them before applying a suggested target; no allocation has been applied from the screener.');
        $('risk-tools').open = true;
        $('risk-holding').focus();
        $('risk-heading').scrollIntoView({ block: 'center' });
      }
      url.searchParams.delete('size');
      url.searchParams.delete('add');
      history.replaceState(null, '', `${url.pathname}${url.search}${window.location.hash}`);
    }
  } catch (error) {
    catalog = [];
    $('stock-picker').disabled = true;
    $('add-stock').disabled = true;
    $('catalog-status').classList.add('error');
    $('catalog-status').textContent = `${error.name === 'AbortError' ? 'Stock catalog request timed out.' : 'Stock catalog unavailable.'} ${catalog.length ? 'The previous catalog remains available and may be stale.' : 'Existing models remain editable. Use Refresh catalog to retry.'}`;
    if (!catalog.length) $('stock-picker').replaceChildren(new Option('Catalog unavailable — retry above', ''));
  } finally {
    clearTimeout(timeout);
    catalogLoading = false;
    $('catalog-retry').disabled = false;
    $('strategy-refresh').disabled = false;
    renderExamples();
    renderRisk();
  }
}

for (const id of ['model-name', 'model-capital', 'position-limit', 'sector-limit', 'market-shock', 'scenario-sector', 'sector-shock', 'risk-per-position', 'risk-stop', 'risk-total', 'risk-mode']) $(id).addEventListener('input', () => { readFields(); calculate(true); if (id === 'model-capital') renderExamples(); });
for (const id of ['strategy-invested', 'strategy-position-cap', 'strategy-sector-cap', 'strategy-shock']) $(id).addEventListener('input', renderExamples);
$('strategy-refresh').addEventListener('click', loadCatalog);
$('positions-body').addEventListener('input', () => { readFields(); calculate(true); });
$('positions-body').addEventListener('click', (event) => {
  const button = event.target.closest('button[data-remove]');
  if (!button) return;
  readFields();
  model.positions = model.positions.filter((position) => position.token !== button.dataset.remove);
  renderRows();
  calculate(true);
  $('stock-picker').focus();
});
$('stock-picker').addEventListener('change', () => { $('add-stock').disabled = !$('stock-picker').value; });
$('add-stock').addEventListener('click', () => { if ($('stock-picker').value) addStock($('stock-picker').value); });
$('catalog-retry').addEventListener('click', loadCatalog);
$('saved-models').addEventListener('change', () => { $('model-load').disabled = !$('saved-models').value; });
function saveModelVersion() {
  readFields();
  if (!calculate().valid || savedBlocked) return false;
  const entry = { id: crypto.randomUUID(), savedAt: new Date().toISOString(), model: clone(model) };
  const next = [...saved, entry];
  try {
    localStorage.setItem(SAVED_KEY, JSON.stringify(next));
    saved = next;
    savedOptions(entry.id);
    storageMessage('save-write', '');
    action(`Saved a new copy of “${model.name}” in this browser. Earlier saved models are retained.`);
    return true;
  } catch {
    storageMessage('save-write', 'The model could not be saved: browser storage is unavailable or full. Export JSON to keep a copy.');
    action('Save failed. Your edited model is still available on this page.', true);
    return false;
  }
}
$('model-save').addEventListener('click', saveModelVersion);
$('portfolio-examples').addEventListener('click', (event) => {
  const button = event.target.closest('button[data-example]');
  const example = button && portfolioExamples.find((item) => item.id === button.dataset.example);
  if (!example) return;
  const next = buildExample(example, catalog, strategyOptions());
  if (next.problems.length || !validate(next.model).valid) {
    action(`This model is unavailable. ${next.problems.join(' ')} Refresh model data to check again.`, true);
    renderExamples();
    return;
  }
  readFields();
  if (!calculate().valid) {
    action('Correct the current model’s invalid inputs before loading an example. Your edits have been preserved.', true);
    return;
  }
  const needsBackup = JSON.stringify(model) !== JSON.stringify(freshModel());
  if (needsBackup && !saveModelVersion()) {
    action('The current model could not be backed up. The example was not loaded; export your model to keep a copy.', true);
    return;
  }
  replaceModel(next.model);
  $('saved-models').value = '';
  $('model-load').disabled = true;
  action(`Loaded ${example.name} using ${money(model.capital)} of portfolio value, starting from cash. ${needsBackup ? 'Your previous model was saved as a version. ' : ''}Review the rule, weights and assumptions before saving your version.`);
  $('view-title').focus({ preventScroll: true });
  document.querySelector('.lab-header').scrollIntoView({ block: 'start', behavior: 'instant' });
});
$('model-load').addEventListener('click', () => {
  const entry = saved.find((item) => item.id === $('saved-models').value);
  if (!entry) return;
  replaceModel(entry.model);
  action(`Loaded “${model.name}”, saved ${window.desktopPreferences.formatDate(entry.savedAt)}.`);
});
$('model-new').addEventListener('click', () => {
  replaceModel(freshModel());
  $('saved-models').value = '';
  $('model-load').disabled = true;
  action('Started an empty cash model. Saved models are retained.');
});
$('model-export').addEventListener('click', () => {
  readFields();
  if (!calculate().valid) return;
  const blob = new Blob([JSON.stringify(model, null, 2)], { type: 'application/json' });
  const url = URL.createObjectURL(blob);
  const a = element('a');
  a.href = url;
  a.download = `${model.name.replace(/[^a-z0-9_-]+/gi, '-').slice(0, 70) || 'portfolio'}.json`;
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
  action('Model export requested. The JSON file contains your assumptions and weights.');
});
$('model-import').addEventListener('change', async () => {
  const file = $('model-import').files[0];
  if (!file) return;
  try {
    if (file.size > 1000000) throw new Error('The file must be smaller than 1 MB.');
    const parsed = JSON.parse(await file.text());
    const result = validate(parsed);
    if (!result.valid) throw new Error(result.errors.join(' '));
    replaceModel(parsed);
    $('saved-models').value = '';
    $('model-load').disabled = true;
    action(`Imported “${model.name}”. Save a named copy to add it to your local library.`);
  } catch (error) {
    action(`Import failed; the current model was preserved. ${error instanceof SyntaxError ? 'The file is not valid JSON.' : error.message}`, true);
  } finally { $('model-import').value = ''; }
});
restoreStorage();
const showPortfolioView = portfolioNavigation(model.positions.length ? 'portfolio' : 'choose');
savedOptions();
setFields();
renderRows();
calculate();
renderExamples();
loadCatalog();

// Freshness expires even when the user leaves the page idle.
setInterval(() => renderRisk(), 15000);

window.addEventListener("desktop-preferences-change", () => { renderExamples(); savedOptions($("saved-models").value); calculate(); });
