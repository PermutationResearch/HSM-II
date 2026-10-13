/* Read-only stock screener. Untrusted API values are rendered as text. */
import { sizePosition } from './position-sizing.mjs';
(() => {
  const $ = (id) => document.getElementById(id);
  const search = $("stock-search"), sort = $("stock-sort"), active = $("stock-active");
  const direction = $("stock-direction");
  const signal = $('stock-signal');
  const momentumButtons = [...document.querySelectorAll('[data-momentum-window]')];
  let momentumWindow = 'momentum_15m_pct';
  const sortButtons = [...document.querySelectorAll('button[data-sort]')];
  const refresh = $("stock-refresh"), body = $("stock-body"), buyersBody = $("stock-buyers-body"), message = $("stock-message"), status = $("stock-status");
  const addressPattern = /^0x[0-9a-fA-F]{40}$/;
  let snapshot = null, failure = false, pending = false;
  const finite = (value) => typeof value === "number" && Number.isFinite(value);
  const percent = (value) => finite(value) ? `${value > 0 ? '+' : ''}${value.toFixed(2)}%` : '—';
  const fresh = (stock) => !failure && stock.intraday_status === 'ready' && finite(stock.intraday_asof) && Date.now() / 1000 - stock.intraday_asof >= 0 && Date.now() / 1000 - stock.intraday_asof <= 180;
  const sizingInputs = () => ({ capital: $('size-capital').valueAsNumber, riskPct: $('size-risk').valueAsNumber, stopPct: $('size-stop').valueAsNumber, maxPositionPct: $('size-cap').valueAsNumber, cashPct: $('size-cash').valueAsNumber });
  const stale = (stock) => failure || stock.intraday_status === 'stale' || (stock.intraday_status === 'ready' && !fresh(stock));
  const missingReason = (stock, required) => stale(stock) ? 'Stale observations' : finite(stock.intraday_coverage_minutes) && stock.intraday_coverage_minutes < required
    ? `${stock.intraday_coverage_minutes}/${required} consecutive priced min` : 'Insufficient price history';
  // Quote history is the fallback for every momentum cell: fresh, ready, and carrying the value. Never for candidates.
  const quoteReady = (stock) => !failure && stock.identity_status === 'verified' && stock.quote_status === 'ready' && finite(stock.quote_asof) && Date.now() / 1000 - stock.quote_asof >= 0 && Date.now() / 1000 - stock.quote_asof <= 180;
  const QUOTE_KEYS = { momentum_5m_pct: 'quote_move_5m_pct', momentum_15m_pct: 'quote_move_15m_pct', momentum_60m_pct: 'quote_move_60m_pct', volatility_1m_pct: 'quote_volatility_1m_pct' };
  const QUOTE_WINDOW_MINUTES = { momentum_5m_pct: 5, momentum_15m_pct: 15, momentum_60m_pct: 60, volatility_1m_pct: 16 };
  const shortReason = (stock, key, required) => {
    if (stock.quote_status === 'stale') return 'Quotes stale';
    if (stock.identity_status === 'verified' && ['warming', 'ready'].includes(stock.quote_status) && finite(stock.quote_since) && finite(stock.quote_asof)) {
      const need = QUOTE_WINDOW_MINUTES[key], have = key === 'volatility_1m_pct' ? stock.quote_coverage_minutes : Math.min(need, Math.floor((stock.quote_asof - stock.quote_since) / 60));
      if (key === 'volatility_1m_pct' && finite(stock.quote_flat_seconds) && stock.quote_flat_seconds >= 600) return `Quotes flat ${Math.round(stock.quote_flat_seconds / 60)} min`;
      return `Quotes ${count(have)}/${need} min`;
    }
    return stale(stock) ? 'Stale' : finite(stock.intraday_coverage_minutes) && stock.intraday_coverage_minutes < required ? `Trades ${stock.intraday_coverage_minutes}/${required} min` : 'No history';
  };
  // A zero move on a midpoint that has not changed for ten minutes is a closed or idle market, and says so.
  // A quote move spans from the base quote to the latest one, which can exceed its nominal window; show the true span.
  const QUOTE_SPAN = { momentum_5m_pct: ['quote_span_5m_seconds', 300], momentum_15m_pct: ['quote_span_15m_seconds', 900], momentum_60m_pct: ['quote_span_60m_seconds', 3600] };
  const spanNote = (stock, key) => {
    const [field, nominal] = QUOTE_SPAN[key] || [];
    const span = field ? stock[field] : null;
    return stock.source[key] === 'quotes' && finite(span) && Math.abs(span - nominal) >= 15 ? ` · ${Math.floor(span / 60)}m${String(Math.round(span % 60)).padStart(2, '0')}s span` : '';
  };
  const sourceNote = (stock, key) => (stock.source[key] === 'quotes' && stock[key] === 0 && finite(stock.quote_flat_seconds) && stock.quote_flat_seconds >= 600 ? `Quotes flat ${Math.round(stock.quote_flat_seconds / 60)} min` : SOURCE_LABEL[stock.source[key]]) + spanNote(stock, key);
  // A 5m and 15m signal must come from one measurement source; a trade 5m next to a quote 15m is not one signal.
  const sameMomentumSource = (row) => row.source.momentum_5m_pct === row.source.momentum_15m_pct;
  const CONVERSION_REASON = { quote_unavailable: 'quote not current', multiplier_unavailable: 'multiplier not in catalog', catalog_stale: 'catalog metadata expired', corporate_action_pending: 'corporate action pending' };
  const SOURCE_LABEL = { trades: 'On-chain trades', quotes: 'Robinhood quotes' };
  const money = (value) => {
    if (!finite(value)) return "—";
    if (value !== 0 && Math.abs(value) < 0.000001) return `$${value.toExponential(3)}`;
    return value.toLocaleString("en-US", { style: "currency", currency: "USD", minimumFractionDigits: 2, maximumFractionDigits: Math.abs(value) < 1 ? 6 : 2 });
  };
  const count = (value) => finite(value) ? value.toLocaleString("en-US") : "—";
  const date = (value) => finite(value) && value > 0 ? window.desktopPreferences.formatDate(value * 1000) : "—";
  const cell = (row, value, className = "") => {
    const td = document.createElement("td");
    td.textContent = value;
    if (className) td.className = className;
    row.append(td);
    return td;
  };
  const detail = (parent, value, className = "") => {
    const span = document.createElement("span");
    span.className = `stock-detail ${className}`.trim();
    span.textContent = value;
    parent.append(span);
    return span;
  };
  const link = (parent, label, href, external = false) => {
    const a = document.createElement("a");
    a.textContent = label;
    a.href = href;
    if (external) { a.target = "_blank"; a.rel = "noopener noreferrer"; }
    parent.append(a);
  };
  const empty = (text) => {
    const row = document.createElement("tr");
    const td = cell(row, text, "stock-empty");
    td.colSpan = 19;
    body.replaceChildren(row);
  };
  function renderBuyers() {
    const report = snapshot?.stock_buyers;
    const rows = Array.isArray(report?.rows) ? report.rows : [];
    const coverage = report?.coverage || {};
    const fragment = document.createDocumentFragment();
    for (const buyer of rows) {
      const tr = document.createElement("tr");
      const wallet = String(buyer?.wallet || "");
      const walletCell = cell(tr, "", "stock-buyer-wallet");
      if (addressPattern.test(wallet)) {
        const label = `${wallet.slice(0, 6)}…${wallet.slice(-4)}`;
        link(walletCell, label, `https://robinhoodchain.blockscout.com/address/${wallet}`, true);
        walletCell.title = wallet;
      } else walletCell.textContent = "Unknown wallet";
      cell(tr, count(buyer?.stock_buy_transactions), "num");
      cell(tr, count(buyer?.distinct_stocks), "num");
      cell(tr, money(buyer?.observed_spend_usd), "num");
      cell(tr, date(buyer?.latest_buy_ts));
      const stocks = cell(tr, "", "stock-buyer-stocks");
      const tokens = Array.isArray(buyer?.stocks) ? buyer.stocks : [];
      for (const entry of tokens.slice(0, 8)) {
        const token = String(entry?.token || "");
        if (!addressPattern.test(token)) continue;
        link(stocks, String(entry.symbol || `${token.slice(0, 6)}…${token.slice(-4)}`), `/verify/${token}`);
      }
      if (!stocks.childNodes.length) stocks.textContent = "—";
      const inspect = cell(tr, "", "stock-links");
      if (addressPattern.test(wallet)) link(inspect, "Wallet ↗", `https://robinhoodchain.blockscout.com/address/${wallet}`, true);
      fragment.append(tr);
    }
    if (!rows.length) {
      const row = document.createElement("tr");
      const td = cell(row, "No repeat stock buyers in the retained confirmed observations yet.", "stock-empty");
      td.colSpan = 7;
      fragment.append(row);
    }
    buyersBody.replaceChildren(fragment);
    $("stock-buyers-summary").textContent = `${count(coverage.qualified_wallets)} observed repeat buyers · ${coverage.note || "Confirmed direct wallet purchases only."}`;
  }
  function updateSortControls() {
    const labels = sort.value === 'symbol' ? ['A–Z', 'Z–A'] : sort.value === 'trade_ts' ? ['Oldest first', 'Newest first'] : ['Lowest first', 'Highest first'];
    direction.options[0].textContent = labels[0];
    direction.options[1].textContent = labels[1];
    for (const button of sortButtons) {
      const selected = button.dataset.sort === sort.value;
      if (selected) button.parentElement.setAttribute('aria-sort', direction.value === 'asc' ? 'ascending' : 'descending');
      else button.parentElement.removeAttribute('aria-sort');
      button.querySelector('.sort-arrow').textContent = selected ? (direction.value === 'asc' ? '▲' : '▼') : '↕';
      button.title = selected ? 'Click to reverse order' : 'Click to sort';
    }
  }
  function renderMomentumBoard(filteredRows) {
    const stocks = filteredRows.filter((row) => row.identity_status === 'verified');
    const measured = stocks.filter((row) => finite(row[momentumWindow]));
    const gainers = measured.filter((row) => row[momentumWindow] > 0).sort((a, b) => b[momentumWindow] - a[momentumWindow] || String(a.symbol).localeCompare(String(b.symbol))).slice(0, 5);
    const decliners = measured.filter((row) => row[momentumWindow] < 0).sort((a, b) => a[momentumWindow] - b[momentumWindow] || String(a.symbol).localeCompare(String(b.symbol))).slice(0, 5);
    const rising = measured.filter((row) => row[momentumWindow] > 0).length;
    const falling = measured.filter((row) => row[momentumWindow] < 0).length;
    const flat = measured.length - rising - falling;
    const unavailable = stocks.length - measured.length;
    const scale = Math.max(0, ...gainers.map((row) => row[momentumWindow]), ...decliners.map((row) => Math.abs(row[momentumWindow])));
    const windowLabel = momentumWindow === 'momentum_5m_pct' ? '5m' : momentumWindow === 'momentum_60m_pct' ? '60m' : '15m';
    const breadth = $('stock-momentum-breadth');
    breadth.replaceChildren();
    const summary = document.createElement('span');
    summary.className = 'stock-momentum-breadth-label';
    summary.textContent = `${windowLabel} breadth · ${stocks.length} verified shown`;
    breadth.append(summary);
    for (const [value, label, kind] of [[rising, 'rising', 'up'], [falling, 'falling', 'down'], [flat, 'flat', 'flat'], [unavailable, 'unavailable', 'missing']]) {
      const item = document.createElement('span');
      item.className = `stock-momentum-count ${kind}`;
      const number = document.createElement('strong');
      number.textContent = count(value);
      item.append(number, ` ${label}`);
      breadth.append(item);
    }
    $('stock-momentum-breadth-rate').textContent = measured.length
      ? `${rising} of ${measured.length} measured stocks rising`
      : 'No fresh moves measured';
    const breadthPlot = $('stock-momentum-breadth-plot');
    breadthPlot.replaceChildren();
    breadthPlot.setAttribute('aria-label', `${windowLabel} breadth among ${stocks.length} verified stocks: ${rising} rising, ${falling} falling, ${flat} flat, ${unavailable} unavailable`);
    for (const [kind, amount] of [['up', rising], ['down', falling], ['flat', flat], ['missing', unavailable]]) {
      const segment = document.createElement('span');
      segment.dataset.breadthKind = kind;
      segment.style.flexGrow = String(amount);
      segment.hidden = amount === 0;
      breadthPlot.append(segment);
    }
    renderMomentumMap(stocks, windowLabel);
    for (const button of momentumButtons) button.setAttribute('aria-pressed', String(button.dataset.momentumWindow === momentumWindow));
    const renderSide = (id, movers, kind) => {
      const container = $(id);
      const fragment = document.createDocumentFragment();
      for (const [index, stock] of movers.entries()) {
        const row = document.createElement('div');
        row.className = `stock-mover ${kind}`;
        const rank = document.createElement('span');
        rank.className = 'stock-mover-rank';
        rank.textContent = String(index + 1).padStart(2, '0');
        const badge = document.createElement('span');
        badge.className = 'stock-mover-badge';
        badge.setAttribute('aria-hidden', 'true');
        badge.textContent = String(stock.symbol || '?').slice(0, 2).toUpperCase();
        const identity = document.createElement('span');
        identity.className = 'stock-mover-identity';
        link(identity, String(stock.symbol || 'Unknown'), `/verify/${stock.token}`);
        identity.querySelector('a').className = 'stock-mover-symbol';
        const name = document.createElement('span');
        name.className = 'stock-mover-name';
        const displayed = finite(stock.display_price_usd) ? stock.display_price_usd : stock.trade_price_usd;
        name.textContent = `${stock.name || 'Name unavailable'}${finite(displayed) ? ` · ${money(displayed)}${finite(stock.display_price_usd) && stock.display_price_unit === 'share' ? ' per share' : ''}` : ''}`;
        identity.append(name);
        const track = document.createElement('span');
        track.className = 'stock-mover-track';
        track.setAttribute('aria-hidden', 'true');
        const bar = document.createElement('span');
        bar.className = 'stock-mover-bar';
        const width = scale > 0 ? Math.abs(stock[momentumWindow]) / scale * 46 : 0;
        bar.style.width = `${width}%`;
        bar.style.left = `${kind === 'up' ? 50 : 50 - width}%`;
        track.append(bar);
        const value = document.createElement('span');
        value.className = 'stock-mover-value';
        const move = document.createElement('strong');
        move.textContent = percent(stock[momentumWindow]);
        const source = document.createElement('span');
        source.textContent = sourceNote(stock, momentumWindow);
        value.append(move, source);
        row.append(rank, badge, identity, track, value);
        fragment.append(row);
      }
      if (!movers.length) {
        const emptyState = document.createElement('p');
        emptyState.className = 'stock-momentum-empty';
        emptyState.textContent = stocks.length && !measured.length ? `No fresh ${windowLabel} moves for the current selection.` : `No ${kind === 'up' ? 'rising' : 'falling'} stocks in the current selection.`;
        fragment.append(emptyState);
      }
      container.replaceChildren(fragment);
    };
    renderSide('stock-momentum-gainers', gainers, 'up');
    renderSide('stock-momentum-decliners', decliners, 'down');
  }
  function renderMomentumMap(stocks, windowLabel) {
    const windows = [['momentum_5m_pct', '5m'], ['momentum_15m_pct', '15m'], ['momentum_60m_pct', '60m']];
    const mapped = stocks.filter((row) => finite(row[momentumWindow]))
      .sort((a, b) => Math.abs(b[momentumWindow]) - Math.abs(a[momentumWindow]) || String(a.symbol).localeCompare(String(b.symbol)))
      .slice(0, 8);
    const map = $('stock-momentum-map');
    $('stock-momentum-map-context').textContent = `Top ${mapped.length} by ${windowLabel} move`;
    if (!mapped.length) {
      const emptyState = document.createElement('p');
      emptyState.className = 'stock-momentum-empty';
      emptyState.textContent = `No fresh ${windowLabel} moves for the current selection.`;
      map.replaceChildren(emptyState);
      return;
    }
    const maxMove = Math.max(...mapped.flatMap((row) => windows.map(([key]) => finite(row[key]) ? Math.abs(row[key]) : 0)), 0.001);
    const header = document.createElement('div');
    header.className = 'stock-momentum-map-row stock-momentum-map-labels';
    header.setAttribute('role', 'row');
    for (const label of ['Stock', ...windows.map(([, short]) => short)]) {
      const cell = document.createElement('span');
      cell.setAttribute('role', 'columnheader');
      cell.textContent = label;
      header.append(cell);
    }
    const fragment = document.createDocumentFragment();
    fragment.append(header);
    for (const stock of mapped) {
      const row = document.createElement('div');
      row.className = 'stock-momentum-map-row';
      row.dataset.symbol = String(stock.symbol || '');
      row.setAttribute('role', 'row');
      const name = document.createElement('span');
      name.className = 'stock-momentum-map-stock';
      name.setAttribute('role', 'rowheader');
      link(name, String(stock.symbol || 'Unknown'), `/verify/${stock.token}`);
      row.append(name);
      for (const [key] of windows) {
        const value = stock[key];
        const cell = document.createElement('span');
        cell.className = `stock-momentum-map-cell ${finite(value) ? value > 0 ? 'up' : value < 0 ? 'down' : 'flat' : 'missing'}`;
        cell.dataset.window = key;
        cell.dataset.selected = String(key === momentumWindow);
        cell.setAttribute('role', 'cell');
        cell.textContent = percent(value);
        if (finite(value)) {
          cell.style.setProperty('--heat-alpha', String(0.1 + 0.38 * Math.abs(value) / maxMove));
          const source = document.createElement('small');
          source.textContent = stock.source[key] === 'trades' ? 'T' : 'Q';
          source.setAttribute('aria-label', SOURCE_LABEL[stock.source[key]] || 'Unknown source');
          cell.append(source);
          cell.title = `${stock.symbol} ${key.replace('momentum_', '').replace('_pct', '')}: ${percent(value)} · ${sourceNote(stock, key)}`;
        } else cell.title = `${stock.symbol}: no fresh move for this window`;
        row.append(cell);
      }
      fragment.append(row);
    }
    map.replaceChildren(fragment);
  }
  function render() {
    updateSortControls();
    if (!snapshot) return;
    const query = search.value.trim().toLowerCase();
    const inputs = sizingInputs();
    const manual = $('size-method').value === 'manual';
    const sizingCheck = sizePosition(inputs);
    $('stock-sizing-error').hidden = sizingCheck.valid;
    $('stock-sizing-error').textContent = sizingCheck.valid ? '' : sizingCheck.errors.join(' ');
    const universe = [...snapshot.rows, ...($('stock-candidates').checked ? snapshot.candidates || [] : [])];
    const decorated = universe.map((stock) => {
      const row = { ...stock, source: {} };
      if (!fresh(row)) for (const key of ['momentum_5m_pct', 'momentum_15m_pct', 'momentum_60m_pct', 'volume_ratio_5m', 'volatility_1m_pct']) row[key] = null;
      // Identical trade prices are an idle market, not a measured zero volatility (same rule as the quote path below).
      if (!(row.volatility_1m_pct > 0)) row.volatility_1m_pct = null;
      for (const [key, quoteKey] of Object.entries(QUOTE_KEYS)) {
        if (finite(row[key])) row.source[key] = 'trades';
        else if (quoteReady(row) && finite(row[quoteKey]) && !(key === 'volatility_1m_pct' && (row[quoteKey] <= 0 || row.quote_flat_seconds >= 600))) { row[key] = row[quoteKey]; row.source[key] = 'quotes'; }
      }
      const measured = finite(row.volatility_1m_pct);
      const sizing = sizePosition({ ...inputs, volatility1mPct: !manual && measured ? row.volatility_1m_pct : null });
      const canSize = row.identity_status === 'verified' && sizing.valid && (manual || measured);
      return { ...row, sizing, measured, canSize, position_usd: canSize ? sizing.positionUsd : null };
    });
    const rows = decorated.filter((row) => (!active.checked || row.observed_trades > 0)
      && (signal.value === 'all' || (signal.value === 'rising' && row.momentum_5m_pct > 0 && row.momentum_15m_pct > 0 && sameMomentumSource(row))
        || (signal.value === 'falling' && row.momentum_5m_pct < 0 && row.momentum_15m_pct < 0 && sameMomentumSource(row))
        || (signal.value === 'volume' && row.volume_ratio_5m >= 1.5))
      && [row.symbol, row.name, row.token].some((value) => String(value ?? "").toLowerCase().includes(query)));
    rows.sort((a, b) => {
      const sign = direction.value === 'asc' ? 1 : -1;
      const tie = String(a.symbol ?? "").localeCompare(String(b.symbol ?? "")) || a.token.localeCompare(b.token);
      if (sort.value === "symbol") return sign * tie;
      const av = a[sort.value], bv = b[sort.value];
      // Unknown values stay last in either direction; zero and negatives are real values.
      if (finite(av) !== finite(bv)) return finite(av) ? -1 : 1;
      return (finite(av) ? sign * (av - bv) : 0) || tie;
    });
    renderMomentumBoard(rows);
    const fragment = document.createDocumentFragment();
    for (const stock of rows) {
      const tr = document.createElement("tr");
      const identity = cell(tr, "", "stock-symbol");
      link(identity, stock.symbol || "Unknown symbol", `/verify/${stock.token}`);
      if (stock.identity_status !== 'verified') detail(identity, 'Unverified candidate · issuer not authenticated');
      detail(identity, stock.name || "Name unavailable");
      detail(identity, `${stock.token.slice(0, 6)}…${stock.token.slice(-4)}`, "stock-address").title = stock.token;
      const displayed = finite(stock.display_price_usd) ? stock.display_price_usd : stock.trade_price_usd;
      const tradePrice = cell(tr, money(displayed), "num stock-main-price");
      const label = ({token_quote:'Robinhood midpoint · per token',share_quote:'Robinhood midpoint · per share',oracle:`Chainlink reference${stock.display_price_unit === 'token' ? ' · per token' : stock.display_price_unit === 'share' ? ' · per share' : ''}`,observed:'Observed trade median'})[stock.display_price_kind];
      if (label) detail(tradePrice, label);
      if (finite(displayed) && stock.display_price_unit === 'share') {
        detail(tradePrice, `Per share, not per token · ${CONVERSION_REASON[stock.token_conversion_status] || CONVERSION_REASON[stock.oracle_conversion_status] || 'token conversion unavailable'}`, 'oracle-warning');
        tradePrice.title = 'This price is for one share of the underlying stock. The token price needs the official catalog share multiplier, which is not currently usable.';
      }
      if (stock.reference_quote?.status === 'halted') detail(tradePrice, 'Trading halted · reference only');
      if (stock.display_price_at) detail(tradePrice, date(stock.display_price_at));
      if (stock.display_price_kind !== 'observed' && finite(stock.trade_price_usd)) detail(tradePrice, `Observed ${money(stock.trade_price_usd)}`);
      if (!finite(displayed)) detail(tradePrice, ({pending:'Quote loading…',halted:'Trading halted',stale:'Quote expired',unavailable:'Quote unavailable'})[stock.reference_quote?.status] || (stock.observed_trades > 0 ? 'No recent priced trade' : 'No trades observed'));
      if (!stock.observed_trades) detail(tradePrice, 'No trades observed locally');
      for (const [key, required] of [['momentum_5m_pct', 6], ['momentum_15m_pct', 16], ['momentum_60m_pct', 61]]) {
        const metric = cell(tr, percent(stock[key]), `num${stock[key] > 0 ? ' positive' : stock[key] < 0 ? ' negative' : ''}`);
        if (finite(stock[key])) { detail(metric, sourceNote(stock, key)); metric.title = stock.source[key] === 'quotes' ? `${stock.quote_note || ''}${stock.quote_flat_seconds >= 600 ? ' The midpoint has not changed; the market may be closed.' : ''}`.trim() : 'Median of observed on-chain trade prices per completed minute.'; }
        else { detail(metric, shortReason(stock, key, required)); metric.title = `${missingReason(stock, required)}. ${stock.quote_note || ''}`.trim(); }
      }
      const ratio = cell(tr, finite(stock.volume_ratio_5m) ? `${stock.volume_ratio_5m.toFixed(2)}×` : '—', 'num');
      if (!finite(stock.volume_ratio_5m)) detail(ratio, stale(stock) ? 'Stale observations' : 'Needs 10 complete USD minutes');
      const volatility = cell(tr, finite(stock.volatility_1m_pct) ? `${stock.volatility_1m_pct.toFixed(2)}%` : '—', 'num');
      if (finite(stock.volatility_1m_pct)) { detail(volatility, SOURCE_LABEL[stock.source.volatility_1m_pct]); volatility.title = stock.source.volatility_1m_pct === 'quotes' ? 'Sample deviation of consecutive one-minute log returns of the Robinhood quote midpoint.' : 'Sample deviation of consecutive one-minute log returns of observed trade prices.'; }
      else { detail(volatility, shortReason(stock, 'volatility_1m_pct', 16)); volatility.title = `${missingReason(stock, 16)}. ${stock.quote_note || ''}`.trim(); }
      const sizingCell = cell(tr, stock.canSize ? money(stock.sizing.positionUsd) : '—', 'num stock-size');
      if (stock.canSize) {
        detail(sizingCell, `${stock.sizing.positionPct.toFixed(2)}% · planned loss ${money(stock.sizing.riskUsd)}`);
        detail(sizingCell, `${manual ? 'Manual what-if' : stock.sizing.stopPct > inputs.stopPct ? 'Vol-adjusted stop' : 'Stop floor'} ${stock.sizing.stopPct.toFixed(2)}%`);
        detail(sizingCell, `Limited by ${stock.sizing.limitingFactor}`);
        if (!manual && stock.source.volatility_1m_pct === 'quotes') detail(sizingCell, 'Vol from Robinhood quotes');
        sizingCell.title = `Limited by ${stock.sizing.limitingFactor}. Evaluate total portfolio risk in Portfolio Lab.`;
      } else if (stock.identity_status !== 'verified') {
        detail(sizingCell, 'Issuer not authenticated');
      } else if (sizingCheck.valid) {
        detail(sizingCell, stock.sizing.valid ? shortReason(stock, 'volatility_1m_pct', 16) : 'Sizing unavailable');
        sizingCell.title = stock.sizing.valid ? 'Fresh measured volatility is required. Manual what-if is available only by choosing that sizing method.' : stock.sizing.errors.join(' ');
      }
      const oracle = cell(tr, money(stock.oracle_usd), "num");
      if (stock.oracle_paused === true || stock.oracle_stale === true) detail(oracle, [stock.oracle_paused === true && "Paused", stock.oracle_stale === true && "Stale"].filter(Boolean).join(" · "), "oracle-warning");
      if (finite(stock.oracle_usd)) { detail(oracle, stock.oracle_unit === 'token' ? 'Per token' : `Per share · ${CONVERSION_REASON[stock.oracle_conversion_status] || 'token conversion unavailable'}`); detail(oracle, `Updated ${date(stock.oracle_updated_at)}`); }
      else detail(oracle, ({ issuer_unverified: 'Issuer not authenticated', no_feed: 'No matching Chainlink feed', contract_state_unavailable: 'Contract check pending', paused: 'Reference paused', round_unavailable: 'Oracle read unavailable' })[stock.oracle_status] || 'Reference unavailable');
      const delta = stock.trade_vs_oracle_pct;
      cell(tr, finite(delta) ? `${delta > 0 ? "+" : ""}${delta.toFixed(2)}%` : "—", "num");
      cell(tr, money(stock.observed_volume_usd), "num");
      cell(tr, money(stock.net_usd), `num${finite(stock.net_usd) && stock.net_usd !== 0 ? stock.net_usd > 0 ? " positive" : " negative" : ""}`);
      cell(tr, count(stock.observed_trades), "num");
      const events = cell(tr, count(stock.activity_events_1h), "num");
      events.title = 'Official-stock tape rows for this contract in the last hour: claims, airdrops, transfers and swaps.';
      cell(tr, count(stock.buyers), "num");
      cell(tr, count(stock.pools), "num");
      cell(tr, date(stock.trade_ts));
      const evidence = cell(tr, fresh(stock) ? 'Recent observations' : failure || stock.intraday_status === 'ready' || stock.intraday_status === 'stale' ? 'Stale observations' : 'Collecting history', 'stock-intraday');
      detail(evidence, `As of ${date(stock.intraday_asof)}`);
      if (finite(stock.intraday_coverage_minutes)) detail(evidence, `${stock.intraday_coverage_minutes} observed minutes`);
      if (stock.quote_points > 0) detail(evidence, `${count(stock.quote_points)} quotes since ${date(stock.quote_since)}`);
      if (stock.intraday_note) evidence.title = stock.intraday_note;
      const links = cell(tr, "", "stock-links");
      // Portfolio Lab sizes only from trade-derived volatility and refuses quote-only rows, so the link is offered only then.
      if (stock.identity_status === "verified" && stock.source.volatility_1m_pct === 'trades') link(links, "Size in Portfolio Lab", `/portfolio?add=${stock.token}&size=1`);
      if (stock.identity_status === "verified") link(links, "Add to portfolio", `/portfolio?add=${stock.token}`);
      if (stock.identity_status === "verified") link(links, "View trades", `/stocks?stock=${stock.token}#tape`);
      link(links, "Verify token", `/verify/${stock.token}`);
      link(links, "Explorer ↗", `https://robinhoodchain.blockscout.com/address/${stock.token}`, true);
      fragment.append(tr);
    }
    body.replaceChildren(fragment);
    if (!rows.length) empty(snapshot.rows.length ? "No stocks match these filters. Clear the search, choose all momentum, or turn off the observed-trades filter." : "No current official stock catalog is available. Check catalog status or include unverified candidates to inspect observations.");
    const ready = decorated.filter((row) => finite(row.momentum_15m_pct)).length;
    const fromQuotes = decorated.filter((row) => row.source.momentum_15m_pct === 'quotes').length;
    $('stock-signal-summary').textContent = `${ready} of ${snapshot.rows.length} stocks have fresh 15m momentum (${fromQuotes} from Robinhood quotes, ${ready - fromQuotes} from on-chain trades) · ${decorated.filter((row) => row.measured).length} have measured volatility. Quote history builds while this server runs; a dash means not enough fresh evidence.`;
    if (!failure) { message.hidden = true; message.classList.remove("error"); }
    renderBuyers();
    const coverage = snapshot.coverage || {};
    const catalog = coverage.catalog || {};
    const official = catalog.official;
    const catalogStatus = $('stock-catalog-progress');
    catalogStatus.replaceChildren();
    if (official) {
      catalogStatus.append(`Official directory: ${official.state} · ${count(official.listed_contracts)} listed contracts · checked ${date(official.fetched_at)}. `);
      link(catalogStatus, 'Robinhood source ↗', 'https://docs.robinhood.com/chain/contracts', true);
      if (official.error) catalogStatus.append(' Refresh failed; retaining the last successful snapshot.');
      if (official.state === 'stale') catalogStatus.append(' Snapshot expired: issuer verification is suspended until refresh succeeds.');
    } else catalogStatus.textContent = 'Official catalog status unavailable.';
    $("stock-coverage").textContent = `${rows.length} shown · ${count(coverage.verified_contracts)} verified contracts · ${count(coverage.candidate_contracts || 0)} unverified candidates · ${count(coverage.observed_contracts)} with observed activity`;
    const quotes = snapshot.quote_coverage;
    $('stock-price-status').textContent = quotes ? `Robinhood quotes: ${count(quotes.available)}/${count(quotes.verified_contracts)} available${quotes.pending ? ` · ${count(quotes.pending)} loading` : ''}${quotes.retry_at ? ' · source rate limit; retrying automatically' : quotes.unavailable ? ` · ${count(quotes.unavailable)} unavailable` : ''}${quotes.stale ? ` · ${count(quotes.stale)} expired` : ''}. Prices can appear before any local trade.` : '';
    $("stock-coverage-note").textContent = coverage.note || "";
    $("stock-coverage-details").hidden = !coverage.note;
    $("stock-period").textContent = `Observed since ${date(snapshot.observed_since)}. Volume and activity cover retained observations, not a full market or daily session.`;
    status.textContent = `${failure ? "Stale data" : snapshot.head_live ? "Live feed" : "Feed not live"} · Updated ${date(snapshot.generated_at)}`;
    status.title = status.textContent;
  }
  async function load() {
    if (pending || document.hidden || $('stock-screener-view').hidden || location.hash === '#tape') return;
    pending = true;
    refresh.disabled = true;
    refresh.textContent = "Refreshing…";
    const controller = new AbortController();
    const timeout = setTimeout(() => controller.abort(), 12000);
    try {
      const response = await fetch("/api/stocks", { signal: controller.signal, cache: "no-store" });
      if (!response.ok) throw new Error(`HTTP ${response.status}`);
      const data = await response.json();
      if (data.schema !== "stocks/v1" || data.chain_id !== 4663 || !Array.isArray(data.rows) || (data.candidates !== undefined && (!Array.isArray(data.candidates) || data.candidates.some(row => !row || !addressPattern.test(row.token)))) || data.rows.some((row) => !row || !addressPattern.test(row.token)) || (data.stock_buyers !== undefined && !Array.isArray(data.stock_buyers?.rows))) throw new Error("Invalid stock data");
      snapshot = data;
      failure = false;
      render();
    } catch (error) {
      failure = true;
      message.hidden = false;
      message.classList.add("error");
      const reason = error.name === "AbortError" ? "The request timed out." : "The stock feed is unavailable.";
      message.textContent = `${reason} ${snapshot ? "Showing the last successful data, which may be stale." : "Stocks could not be loaded."} Select Retry to try again; automatic refresh continues every 15 seconds.`;
      if (snapshot) render();
      else { status.textContent = "Unable to load stocks"; empty("Stock data is unavailable. Use Retry to reconnect."); }
    } finally {
      clearTimeout(timeout);
      pending = false;
      refresh.disabled = false;
      refresh.textContent = failure ? "Retry" : "Refresh";
    }
  }
  $("stock-controls").addEventListener("submit", (event) => event.preventDefault());
  search.addEventListener("input", render);
  for (const button of momentumButtons) button.addEventListener('click', () => { momentumWindow = button.dataset.momentumWindow; render(); });
  signal.addEventListener('change', render);
  $('size-method').addEventListener('change', render);
  for (const id of ['size-capital', 'size-risk', 'size-stop', 'size-cap', 'size-cash']) $(id).addEventListener('input', render);
  sort.addEventListener("change", () => {
    direction.value = sort.value === 'symbol' ? 'asc' : 'desc';
    render();
  });
  direction.addEventListener('change', render);
  for (const button of sortButtons) button.addEventListener('click', () => {
    if (sort.value === button.dataset.sort) direction.value = direction.value === 'asc' ? 'desc' : 'asc';
    else {
      sort.value = button.dataset.sort;
      direction.value = sort.value === 'symbol' ? 'asc' : 'desc';
    }
    render();
  });
  $('stock-candidates').addEventListener('change', render);
  active.addEventListener("change", render);
  refresh.addEventListener("click", load);
  empty("Loading verified stocks…");
  updateSortControls();
  load();
  window.addEventListener("desktop-preferences-change", render);
  window.addEventListener('stock-view-change',event=>{if(event.detail==='screener')void load();});
  document.addEventListener('visibilitychange',()=>{if(!document.hidden)void load();});
  setInterval(load, 15000);
})();
