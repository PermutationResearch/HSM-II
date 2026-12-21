// Semantic projections of documented source contracts. Unknown records stay tables.
const finite = Number.isFinite;
const labelOf = (row, index) => String(row.label || [row.protocol, row.chain, row.collateral && row.loan ? `${row.collateral}/${row.loan}` : row.asset, row.market].filter(Boolean).join(' · ') || row.symbol || row.address || row.market_id || `Record ${index + 1}`);
const metric = (unit, scale = 1, label) => ({ unit, scale, ...(label ? { label } : {}) });
const percent = metric('%', 100);
const usd = metric('USD');
const pairs = symbol => String(symbol || '').replace(/_PERP$/, '').split(/[/_-]/);

export function domainProjection(record, { temporal, maxRows = 1000 } = {}) {
  const views = [], annotations = [], fieldAnnotations = {}, summaries = [], timeline = [];
  const root = record.payload;
  function table(path, columns) { annotations.push({ path, columns }); }
  function summary(id, label, value, unit, scale = 1) {
    if (finite(value)) summaries.push({ id, label, value: value * scale, unit });
  }
  function categories(id, title, rows, field, unit, scale = 1, keep = () => true) {
    const eligible = rows.filter(row => finite(row?.[field]) && keep(row));
    if (!eligible.length) return;
    views.push({ id, kind: 'comparison', title, unit, categories: eligible.slice(0, 50).map((row, index) => ({ id: String(index), label: labelOf(row, index), value: row[field] * scale })),
      coverage: { input_rows: rows.length, shown_rows: Math.min(50, eligible.length), excluded_by_limit: Math.max(0, eligible.length - 50) } });
  }
  function history(node, path, rows, fields, unit, title, scale = 1, bounds) {
    const curves = fields.map(([field, label]) => temporal({ ...record, payload: node }, rows,
      { field, label, title, unit, scale, bounds }, maxRows)).filter(Boolean);
    if (curves.length) views.push({ ...curves[0], id: `${path}:${title}`, series: curves.flatMap(curve => curve.series),
      summary: curves.flatMap(curve => curve.summary.map(item => ({ ...item, id: `${path}:${item.id}:${curve.series[0].id}`, label: curve.series[0].label }))) });
  }
  function visit(node, path = '', depth = 0) {
    if (depth > 5 || !node || typeof node !== 'object' || Array.isArray(node)) return;
    const at = key => path ? `${path}.${key}` : key;
    const rows = Array.isArray(node.rows) ? node.rows : [];
    const backtest = node.kind === 'series_backtest' || (!path && record.tool === 'series_backtest');
    function fields(specs) { for (const [key, spec] of Object.entries(specs)) fieldAnnotations[at(key)] = spec; }
    if (node.kind === 'perp_funding') {
      const interval = node.venue === 'hyperliquid' ? '1h' : finite(node.interval_hours) ? `${node.interval_hours}h` : 'provider interval';
      fields({ 'current.rate': metric(`% per ${interval}`, 100), mean_annualized: metric('% per year · no compounding', 100) });
    }
    if (node.kind === 'protocol_state') fields({ tvl: usd, market_cap: usd, change_1d_pct: metric('%'), change_7d_pct: metric('%'),
      'fees.h24': usd, 'fees.d7': usd, 'fees.d30': usd, 'fees.change_1d_pct': metric('%'),
      'revenue.h24': usd, 'revenue.d7': usd, 'revenue.d30': usd, 'revenue.change_1d_pct': metric('%') });
    if (backtest) fields({ win_rate: percent, exposure: percent,
      total_return_pct: metric('%'), cagr_pct: metric('%'), max_drawdown_pct: metric('%'), mean_trade_pct: metric('%'),
      buy_hold_return_pct: metric('%'), buy_hold_cagr_pct: metric('%') });
    if (node.series_kind === 'fx' || (node.venue === 'ecb' && node.kind === 'price_series')) {
      const [base, quote] = pairs(node.symbol);
      if (base && quote) { history(node, path, rows, [['close', `${base}/${quote}`]], `${quote} per ${base}`, `${node.symbol} · reference rate`); table(at('rows'), { close: metric(`${quote} per ${base}`) }); }
    }
    if (Array.isArray(node.quotes) && node.quotes.some(row => row && 'change_pct' in row)) {
      categories(`${path}:macro`, 'Change since previous day', node.quotes, 'change_pct', '%');
      table(at('quotes'), { change_pct: metric('%'), funding: metric('fraction per provider interval') });
    }
    const lending = node.reserves || node.markets || (node.kind === 'lending_compare' ? rows : null);
    if (Array.isArray(lending) && lending.some(row => finite(row?.supply_apy) || finite(row?.borrow_apy))) {
      const key = node.reserves ? 'reserves' : node.markets ? 'markets' : 'rows';
      const usable = row => row.rate_meaningful !== false && !row.frozen && !row.paused;
      categories(`${path}:supply`, 'Supply APY', lending, 'supply_apy', '% APY', 100, usable);
      categories(`${path}:borrow`, 'Borrow APY', lending, 'borrow_apy', '% APY', 100, usable);
      categories(`${path}:liquidity`, 'Supplied capital', lending, 'supply_usd', 'USD');
      table(at(key), { supply_apy: metric('% APY', 100), borrow_apy: metric('% APY', 100), utilization: percent, lltv: percent,
        supply_usd: usd, borrow_usd: usd, liquidity_usd: usd });
    }
    if (node.kind === 'morpho_history') {
      fields({ 'current.supply_apy': metric('% APY', 100), 'current.borrow_apy': metric('% APY', 100),
        'current.utilization': percent, 'current.supply_usd': usd, 'current.borrow_usd': usd, 'current.liquidity_usd': usd });
      history(node, path, rows, [['supply_apy', 'Supply APY'], ['borrow_apy', 'Borrow APY']], '% APY', 'Lending rates', 100);
      history(node, path, rows, [['utilization', 'Utilization']], '%', 'Utilization', 100);
      history(node, path, rows, [['supply_usd', 'Supply']], 'USD', 'Supplied capital');
      table(at('rows'), { supply_apy: metric('% APY', 100), borrow_apy: metric('% APY', 100), utilization: percent, supply_usd: usd });
    }
    if (node.kind === 'protocol_state') {
      if (Array.isArray(node.chains)) { categories(`${path}:chains`, 'TVL by chain', node.chains, 'tvl', 'USD'); table(at('chains'), { tvl: usd }); }
      summary(`${path}:tvl`, 'Total value locked', node.tvl, 'USD');
      summary(`${path}:change`, 'TVL change · 1 day', node.change_1d_pct, '%');
      summary(`${path}:fees`, 'Fees · 24 hours', node.fees?.h24, 'USD');
      summary(`${path}:revenue`, 'Revenue · 24 hours', node.revenue?.h24, 'USD');
    }
    if (node.kind === 'perp_funding') {
      const interval = node.venue === 'hyperliquid' ? '1h' : finite(node.interval_hours) ? `${node.interval_hours}h` : 'provider interval';
      table(at('history'), { rate: metric(`% per ${interval}`, 100) });
    }
    if (/^(polymarket|kalshi)_history$/.test(node.kind || '') || (!path && /^(get_polymarket_price_history|get_kalshi_history)$/.test(record.tool))) table(at('rows'), { price: metric('¢', 100) });
    if (/^(polymarket|kalshi|backpack)_book$/.test(node.kind || '')) {
      const prediction = node.kind !== 'backpack_book', [base, quote] = pairs(node.symbol);
      fields(Object.fromEntries(['best_bid', 'best_ask', 'midpoint', 'spread'].map(key => [key, metric(prediction ? '¢' : quote || 'provider quote units', prediction ? 100 : 1)])));
      const columns = { [prediction ? 'price' : '0']: metric(prediction ? '¢' : quote || 'provider quote units', prediction ? 100 : 1, 'Price'),
        [prediction ? 'size' : '1']: metric(prediction ? node.kind === 'polymarket_book' ? 'shares' : 'contracts' : base || 'base units', 1, 'Size') };
      table(at('bids'), columns); table(at('asks'), columns);
      summary(`${path}:bid`, 'Best bid', node.best_bid, prediction ? '¢' : quote || 'provider quote units', prediction ? 100 : 1);
      summary(`${path}:ask`, 'Best ask', node.best_ask, prediction ? '¢' : quote || 'provider quote units', prediction ? 100 : 1);
    }
    if (node.kind === 'perp_trades' && Array.isArray(node.trades)) {
      const [base, quote] = pairs(node.symbol);
      history(node, path, node.trades, [['price', 'Trade price']], quote || 'provider quote units', 'Recent trades');
      table(at('trades'), { price: metric(quote || 'provider quote units'), size: metric(base || 'base units'), notional: metric(quote || 'provider quote units') });
    }
    if (node.kind === 'onchain_metrics') {
      const metrics = { AdrActCnt: ['Active addresses', 'addresses'], TxCnt: ['Transactions', 'transactions'], FeeTotNtv: ['Fees', `${node.asset || 'native units'}/day`], SplyCur: ['Supply', node.asset || 'native units'] };
      for (const [key, [label, unit]] of Object.entries(metrics)) {
        history(node, path, rows, [[row => row.values?.[key], label]], unit, label);
        table(at('rows'), { [`values.${key}`]: metric(unit) });
      }
    }
    if (backtest && Array.isArray(node.curve) && node.curve.some(row => finite(row?.equity))) history(node, path, node.curve, [['equity', 'Equity multiple']], '×', 'Backtest equity');
    if (backtest && Array.isArray(node.curve)) table(at('curve'), { equity: metric('×') });
    if (Array.isArray(node.recent_trades)) table(at('recent_trades'), { return_pct: metric('%') });
    if (Array.isArray(node.rolling) && node.rolling.some(row => finite(row.corr))) history(node, path, node.rolling, [['corr', 'Correlation']], 'correlation', 'Rolling correlation', 1, [-1, 1]);
    if (Array.isArray(node.lead_lag)) {
      categories(`${path}:lags`, 'Lead / lag correlation', node.lead_lag.map(row => ({ ...row, label: `${row.lag} shared bars` })), 'corr', 'correlation');
      table(at('lead_lag'), { corr: metric('correlation'), lag: metric('shared bars') });
    }
    if (backtest) {
      for (const [key, label] of [['total_return_pct', 'Total return'], ['max_drawdown_pct', 'Maximum drawdown'], ['buy_hold_return_pct', 'Buy and hold return']]) summary(`${path}:${key}`, label, node[key], '%');
      summary(`${path}:win_rate`, 'Winning trades', node.win_rate, '%', 100);
    }
    if (node.kind === 'token_holders' && Array.isArray(node.holders)) {
      categories(`${path}:holders`, 'Observed holder balances', node.holders, 'balance', node.symbol || 'token units');
      table(at('holders'), { balance: metric(node.symbol || 'token units'), share: percent });
    }
    if (node.kind === 'market_reference' && ['polymarket', 'kalshi'].includes(node.venue)) fields({ price: metric('¢', 100) });
    if (node.kind === 'chain_transfers') {
      fields(Object.fromEntries(['volume', 'minted', 'burned'].map(key => [key, metric(node.symbol || 'token units')])));
      table(at('recent'), { amount: metric(node.symbol || 'token units') }); table(at('largest'), { amount: metric(node.symbol || 'token units') });
      summary(`${path}:volume`, 'Observed transfer volume', node.volume, node.symbol || 'token units');
    }
    if (node.kind === 'earnings_calendar' && Array.isArray(node.reports)) {
      timeline.push(...node.reports.filter(row => typeof row.date === 'string' && /^\d{4}-\d{2}-\d{2}$/.test(row.date)).slice(0, 100).map(row => ({ time: row.date, title: `${row.symbol || ''}${row.name ? ` · ${row.name}` : ''}`, detail: row.time || undefined })));
    }
    for (const [key, raw] of Object.entries(node)) {
      let child = raw;
      if (typeof child === 'string' && /^(spec|request|result|payload|config|definition|selection|arguments)$/.test(key)) { try { child = JSON.parse(child); } catch { continue; } }
      if (child && typeof child === 'object' && !Array.isArray(child)) visit(child, at(key), depth + 1);
    }
  }
  visit(root);
  return { views: views.slice(0, 16), annotations, fieldAnnotations, summary: summaries.slice(0, 20), ...(timeline.length ? { timeline } : {}) };
}

export function annotateTables(tables, annotations) {
  return tables.map(table => {
    const specs = Object.assign({}, ...annotations.filter(item => item.path === table.path).map(item => item.columns));
    if (!Object.keys(specs).length) return table;
    return { ...table, columns: table.columns.map(column => specs[column.key] ? { ...column, unit: specs[column.key].unit, ...(specs[column.key].label ? { label: specs[column.key].label } : {}) } : column),
      rows: table.rows.map(row => Object.fromEntries(Object.entries(row).map(([key, value]) => [key, specs[key] && finite(value) ? value * specs[key].scale : value]))) };
  });
}
