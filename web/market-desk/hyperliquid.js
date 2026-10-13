(() => {
  const $ = id => document.getElementById(id);
  const money = value => Number.isFinite(value)
    ? '$' + new Intl.NumberFormat('en-US', { notation: 'compact', maximumFractionDigits: 1 }).format(Math.abs(value))
    : '—';
  const signedMoney = value => Number.isFinite(value) ? `${value > 0 ? '+' : value < 0 ? '−' : ''}${money(value)}` : '—';
  // Only events whose meaning is known get a verb; anything else shows the source's own (truncated) name.
  const KNOWN_MOVES = { FLIPPED: 'switched', CLOSED: 'closed', OFFLOADING: 'cut' };
  const eventName = row => String(row.event || '').slice(0, 24) || 'other';
  const moveSize = row => !Number.isFinite(row.delta_usd) ? '—'
    : KNOWN_MOVES[row.event] ? `${money(row.delta_usd)} ${KNOWN_MOVES[row.event]}`
      : `${money(row.delta_usd)} · ${eventName(row)}`;
  const BIAS_LABELS = { bullish: 'Bullish', bearish: 'Bearish', 'long-exit': 'Long exit', 'short-exit': 'Short exit', pending: 'Pending', unknown: 'Unknown', unclear: 'Unclear' };
  const positionBias = row => {
    // Hyperliquid's own fill record wins; the source's walker runs hours behind the tape.
    if (row.venue?.state === 'matched') return BIAS_LABELS[row.venue.bias] ? row.venue.bias : 'unclear';
    if (!['anchored', 'inferred'].includes(row.anchor_state) || !row.effect) return row.venue?.state === 'not_found' ? 'unknown' : row.venue ? 'pending' : 'unclear';
    const action = /^(opened|added|increased)\s+(long|short)\b/i.exec(row.effect.trim());
    return action ? action[2].toLowerCase() === 'long' ? 'bullish' : 'bearish' : 'unclear';
  };
  // Times follow the desktop time-zone setting and always name the zone; without it they fall back to UTC.
  const prefs = () => window.desktopPreferences;
  const utcStamp = (milliseconds, timeOnly) => {
    const iso = new Date(milliseconds).toISOString();
    return `${timeOnly ? iso.slice(11, 19) : iso.slice(0, 16).replace('T', ' ')} UTC`;
  };
  const time = milliseconds => Number.isFinite(milliseconds)
    ? (prefs() ? prefs().formatDate(milliseconds) : utcStamp(milliseconds, false)) : '—';
  const zoneLabel = () => {
    const stamp = prefs() ? prefs().formatDate(Date.now(), { timeOnly: true }) : utcStamp(Date.now(), true);
    return stamp.split(' ').pop() || 'UTC';
  };
  const setText = (node, text) => { if (node.textContent !== text) node.textContent = text; };
  const reducedMotion = () => window.matchMedia?.('(prefers-reduced-motion: reduce)').matches === true;
  const getJson = async url => {
    const response = await fetch(url, { cache: 'no-store', signal: AbortSignal.timeout(10_000) });
    if (!response.ok) throw new Error(`HTTP ${response.status}`);
    return response.json();
  };
  const lookbackLabel = milliseconds => Number.isFinite(milliseconds) ? `${Math.round(milliseconds / 60_000)}-minute` : 'recent';
  const gapLabel = milliseconds => milliseconds < 90_000 ? `${Math.round(milliseconds / 1000)}s` : `${Math.round(milliseconds / 60_000)} min`;
  const shortWallet = addr => addr ? `${addr.slice(0, 6)}…${addr.slice(-4)}` : 'unknown wallet';
  const el = (tag, className, value) => {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (value != null) node.textContent = value;
    return node;
  };
  const emptyTable = (target, message, columns) => {
    const row = el('tr');
    const cell = el('td', 'hyper-data-empty', message);
    cell.colSpan = columns;
    row.append(cell);
    target.replaceChildren(row);
  };

  let tapeData = null;
  let displayedTape = null;
  let forecastData = null;
  let forecastLiveSignature = null;
  let following = true;
  let tapeSide = 'all';
  let chartMode = 'volume';
  let tapeBusy = false;
  let renderedSignature = null;
  let booksLoaded = false;
  let lastEventsKey = null;
  let lastBooksKey = null;
  let lastEventsLane = null;
  let lastBooksLane = null;
  const rowNodes = new Map();
  const tapePrice = value => Number.isFinite(value) ? new Intl.NumberFormat('en-US', {
    maximumFractionDigits: value < 1 ? 6 : value < 100 ? 4 : 2,
  }).format(value) : '—';
  const tapeAge = milliseconds => {
    if (!Number.isFinite(milliseconds)) return 'Latest fill —';
    const seconds = Math.max(0, Math.floor((Date.now() - milliseconds) / 1000));
    const ago = seconds < 60 ? `${seconds}s` : seconds < 3600 ? `${Math.floor(seconds / 60)}m`
      : `${Math.floor(seconds / 3600)}h ${Math.floor(seconds % 3600 / 60)}m`;
    return `Latest fill ${ago} ago · ${time(milliseconds)}`;
  };
  const tapeClock = (milliseconds, withZone = false) => {
    if (!Number.isFinite(milliseconds)) return '—';
    if (prefs()) return prefs().formatDate(milliseconds, { timeOnly: true, zone: withZone });
    return withZone ? utcStamp(milliseconds, true) : utcStamp(milliseconds, true).slice(0, 8);
  };
  const spanLabel = milliseconds => milliseconds < 60_000 ? `${Math.max(0, Math.round(milliseconds / 1000))}s`
    : `${Math.ceil(milliseconds / 60_000)}m`;

  function selectCoin(coin) {
    $('hyper-tape-search').value = coin;
    tapeSide = 'all';
    renderTape(displayedTape || tapeData);
    document.querySelector('.hyper-tape-section').scrollIntoView({ behavior: reducedMotion() ? 'auto' : 'smooth', block: 'start' });
    $('hyper-tape-search').focus({ preventScroll: true });
  }

  function activeCoins(data) {
    return new Set((data?.rows || []).filter(row => $('hyper-tape-bots').checked || !row.bot).map(row => row.coin.toUpperCase()));
  }

  function renderRadar(data) {
    const rows = (data?.rows || []).filter(row => $('hyper-tape-bots').checked || !row.bot);
    const byCoin = new Map();
    for (const row of rows) {
      const coin = row.coin.toUpperCase();
      if (!byCoin.has(coin)) byCoin.set(coin, { coin, buy: 0, sell: 0, count: 0, wallets: new Set() });
      const item = byCoin.get(coin);
      item[row.side] += row.usd;
      item.count++;
      item.wallets.add(row.addr);
    }
    const leaders = [...byCoin.values()].sort((a, b) => (b.buy + b.sell) - (a.buy + a.sell)).slice(0, 6);
    const first = leaders[0];
    const healthy = data?.state === 'current' || data?.state === 'quiet';
    const focus = $('hyper-brief-action');
    focus.disabled = !first || !healthy;
    focus.dataset.coin = first?.coin || '';
    setText($('hyper-brief-heading'), !healthy && data?.state !== 'loading' ? 'Wait for a fresh tape read.'
      : first ? `Start with ${first.coin}.` : 'First, find the active market.');
    setText($('hyper-brief-explanation'), !healthy && data?.state !== 'loading'
      ? 'The source is delayed or unavailable. Use the retained rows as history until the tape refreshes.'
      : first ? `${money(first.buy + first.sell)} across ${first.count} retained fills from ${first.wallets.size} wallets. This is the largest observed fill total here, not a market-wide signal.`
        : 'Waiting for enough retained fills to highlight a coin.');
    setText(focus, first ? `Inspect ${first.coin} fills →` : 'Inspect fills →');
    const target = $('hyper-radar-list');
    if (!leaders.length) target.replaceChildren(el('p', 'hyper-radar-empty', 'No retained fills to rank yet. The source may be delayed.'));
    else {
      const fragment = document.createDocumentFragment();
      leaders.forEach((item, index) => {
        const total = item.buy + item.sell;
        const button = el('button', 'hyper-radar-row');
        button.type = 'button';
        button.dataset.coin = item.coin;
        button.setAttribute('aria-label', `Inspect ${item.coin} fills; ${money(total)} observed`);
        button.append(el('span', 'hyper-radar-rank', String(index + 1).padStart(2, '0')),
          el('strong', 'hyper-radar-coin', item.coin),
          el('span', 'hyper-radar-volume', money(total)),
          el('span', 'hyper-radar-meta', `${item.count} fills · ${item.wallets.size} wallets`));
        const bar = el('span', 'hyper-radar-bar');
        bar.setAttribute('role', 'img');
        bar.setAttribute('aria-label', `${money(item.buy)} reported buy, ${money(item.sell)} reported sell`);
        const buy = el('i', 'is-buy');
        buy.style.width = `${100 * item.buy / total}%`;
        const sell = el('i', 'is-sell');
        sell.style.width = `${100 * item.sell / total}%`;
        bar.append(buy, sell);
        button.append(bar);
        fragment.append(button);
      });
      target.replaceChildren(fragment);
    }
    const scanScope = $('hyper-tape-bots').checked ? `${rows.length} fills incl. bots` : `${rows.length} non-bot fills`;
    const radarState = data?.state;
    setText($('hyper-radar-status'), radarState === 'current' ? `${scanScope} · live source`
      : radarState === 'quiet' ? `${scanScope} · source OK, no new fills`
        : radarState === 'loading' ? 'Reading source…'
          : `${scanScope} · source ${radarState === 'stale' ? 'stale' : radarState || 'unavailable'}`);
    if (Number.isFinite(data?.max_rows)) setText($('hyper-radar-cap'), String(data.max_rows));
    if (Number.isFinite(data?.min_usd)) setText($('hyper-radar-min'), money(data.min_usd));
    if (Number.isFinite(data?.max_rows)) setText($('hyper-cap-rows'), String(data.max_rows));
    const live = new Set(byCoin.keys());
    const matches = [...(forecastData?.bullish || []).map(row => ({ ...row, direction: 'bullish' })),
      ...(forecastData?.bearish || []).map(row => ({ ...row, direction: 'bearish' }))].filter(row => live.has(row.coin));
    $('hyper-radar-overlap-count').textContent = forecastData?.state === 'unavailable' || !forecastData ? '—' : String(matches.length).padStart(2, '0');
    $('hyper-radar-overlap-text').textContent = !forecastData ? 'Checking daily forecast symbols against the live tape.'
      : forecastData.state === 'unavailable' ? 'Daily source unavailable; live activity remains visible.'
        : matches.length ? 'Exact forecast pair symbols with retained live fills' : 'No exact forecast symbols in the retained live tape.';
    const overlapTarget = $('hyper-radar-overlaps');
    const overlapFragment = document.createDocumentFragment();
    matches.slice(0, 5).forEach(row => {
      const button = el('button', `hyper-radar-overlap is-${row.direction}`, `${row.coin}  ${row.score > 0 ? '+' : ''}${row.score.toFixed(2)}`);
      button.type = 'button';
      button.dataset.coin = row.coin;
      overlapFragment.append(button);
    });
    overlapTarget.replaceChildren(overlapFragment);
  }

  function renderForecast(data, liveTape = displayedTape || tapeData) {
    const valid = data?.state !== 'unavailable' && data?.bullish?.length && data?.bearish?.length;
    const currentDay = valid && data.is_current_day !== false;
    setText($('hyper-forecast-heading'), currentDay || !valid ? 'Today’s pairs to investigate'
      : `Pairs to investigate · list retrieved ${data.list_day_utc || time(data.retrieved_at_ms)}`);
    setText($('hyper-forecast-summary-status'), !valid ? 'Source unavailable'
      : `${data.bullish.length} bullish · ${data.bearish.length} bearish${data.state === 'stale' ? ' · stale' : ''}${currentDay ? '' : ' · not today’s list'}`);
    setText($('hyper-forecast-retrieved'), valid
      ? `Retrieved ${time(data.retrieved_at_ms)}${data.state === 'stale' ? ' · source currently unavailable' : ''}${currentDay ? '' : ' · older than the source’s current daily list'}`
      : data?.retrieved_at_ms ? `No current list. The last retrieval (${time(data.retrieved_at_ms)}) is too old to show.`
        : 'Could not retrieve the public forecast page. Try again later.');
    const live = activeCoins(liveTape);
    for (const direction of ['bullish', 'bearish']) {
      const rows = data?.[direction] || [];
      $('hyper-forecast-' + direction + '-count').textContent = valid ? `${rows.length} pairs` : '—';
      const target = $('hyper-forecast-' + direction);
      if (!rows.length) { target.replaceChildren(el('p', 'hyper-radar-empty', 'No source rows available.')); continue; }
      const fragment = document.createDocumentFragment();
      rows.forEach((row, index) => {
        const item = el('div', 'hyper-forecast-row');
        item.append(el('span', 'hyper-forecast-rank', String(index + 1).padStart(2, '0')),
          el('strong', 'hyper-forecast-pair', row.pair),
          el('span', `hyper-forecast-score is-${direction}`, `${row.score > 0 ? '+' : ''}${row.score.toFixed(2)}`));
        if (live.has(row.coin)) {
          const button = el('button', 'hyper-forecast-tape-link', 'View tape ↗');
          button.type = 'button';
          button.dataset.coin = row.coin;
          item.append(button);
        }
        fragment.append(item);
      });
      target.replaceChildren(fragment);
    }
  }

  function renderFlow(rows, data) {
    const total = rows.reduce((sum, row) => sum + row.usd, 0);
    const buy = rows.reduce((sum, row) => sum + (row.side === 'buy' ? row.usd : 0), 0);
    const sell = total - buy;
    const newest = rows[0]?.ts_ms;
    const oldest = rows.at(-1)?.ts_ms;
    const span = rows.length > 1 ? Math.max(0, newest - oldest) : 0;
    $('hyper-flow-board').dataset.state = data.state;
    setText($('hyper-flow-scope'), `${rows.length} matching / ${data.rows?.length || 0} retained`);
    $('hyper-flow-total').textContent = rows.length ? money(total) : '—';
    $('hyper-flow-buy').textContent = rows.length ? money(buy) : '—';
    $('hyper-flow-sell').textContent = rows.length ? money(sell) : '—';
    $('hyper-flow-buy-bar').style.width = total ? `${100 * buy / total}%` : '50%';
    $('hyper-flow-sell-bar').style.width = total ? `${100 * sell / total}%` : '50%';
    $('hyper-flow-split').setAttribute('aria-label', rows.length
      ? `${money(buy)} reported buy volume and ${money(sell)} reported sell volume in ${rows.length} matching retained fills`
      : 'No matching fills');
    $('hyper-flow-span').textContent = rows.length ? `${spanLabel(span)} observed` : '—';
    $('hyper-flow-from').textContent = tapeClock(oldest, true);
    $('hyper-flow-to').textContent = tapeClock(newest, true);
    const largest = rows.reduce((best, row) => !best || row.usd > best.usd ? row : best, null);
    $('hyper-flow-largest-usd').textContent = largest ? money(largest.usd) : '—';
    $('hyper-flow-largest-coin').textContent = largest ? `${largest.side.toUpperCase()} · ${largest.coin}` : 'Waiting for fills';
    $('hyper-flow-largest-note').textContent = largest ? `${tapeClock(largest.ts_ms, true)} · ${shortWallet(largest.addr)}` : 'From this retained view';

    const chart = $('hyper-flow-chart');
    chart.dataset.mode = chartMode;
    setText($('hyper-flow-chart-title'), chartMode === 'net' ? 'REPORTED BUY − SELL FLOW' : 'VOLUME THROUGH THE RETAINED SPAN');
    setText($('hyper-flow-chart-note'), chartMode === 'net'
      ? 'Above zero: more reported buy USD. Below zero: more reported sell USD. This is fill-side difference, not a position change.'
      : 'Each bar is reported fill volume in a time slice. Hover or focus for time and amounts.');
    chart.setAttribute('aria-label', chartMode === 'net' ? 'Reported buy minus sell volume over the retained span' : 'Buy and sell volume over the retained span');
    document.querySelectorAll('[data-chart-mode]').forEach(button => button.setAttribute('aria-pressed', String(button.dataset.chartMode === chartMode)));
    if (!rows.length) {
      chart.replaceChildren(el('span', 'hyper-flow-no-data', 'No matching volume to plot'));
      return;
    }
    const bucketCount = 16;
    const buckets = Array.from({ length: bucketCount }, () => ({ buy: 0, sell: 0, count: 0 }));
    for (const row of rows) {
      const index = span ? Math.min(bucketCount - 1, Math.floor((row.ts_ms - oldest) * bucketCount / (span + 1))) : bucketCount - 1;
      buckets[index][row.side] += row.usd;
      buckets[index].count++;
    }
    const ceiling = Math.max(...buckets.map(bucket => bucket.buy + bucket.sell), 1);
    const netCeiling = Math.max(...buckets.map(bucket => Math.abs(bucket.buy - bucket.sell)), 1);
    const fragment = document.createDocumentFragment();
    buckets.forEach((bucket, index) => {
      const start = oldest + span * index / bucketCount;
      const end = index === bucketCount - 1 ? newest : oldest + span * (index + 1) / bucketCount;
      const bar = el('span', 'hyper-flow-bin');
      bar.tabIndex = 0;
      bar.setAttribute('role', 'img');
      const net = bucket.buy - bucket.sell;
      const label = `${tapeClock(start, true)}–${tapeClock(end, true)} · ${bucket.count} ${bucket.count === 1 ? 'fill' : 'fills'} · Buy ${money(bucket.buy)} · Sell ${money(bucket.sell)} · Net ${signedMoney(net)}`;
      bar.setAttribute('aria-label', label);
      if (chartMode === 'net') {
        const netPart = el('span', `hyper-flow-bin-net ${net < 0 ? 'is-sell' : 'is-buy'}`);
        netPart.style.height = `${50 * Math.abs(net) / netCeiling}%`;
        bar.append(netPart);
      } else {
        const buyPart = el('span', 'hyper-flow-bin-buy');
        buyPart.style.height = `${100 * bucket.buy / ceiling}%`;
        const sellPart = el('span', 'hyper-flow-bin-sell');
        sellPart.style.height = `${100 * bucket.sell / ceiling}%`;
        bar.append(buyPart, sellPart);
      }
      bar.append(el('span', 'hyper-flow-bin-tooltip', label));
      fragment.append(bar);
    });
    chart.replaceChildren(fragment);
  }

  function buildRow(row, largestShown) {
    const tr = el('tr', `hyper-tape-row is-${row.side}`);
    tr.dataset.tid = row.tid;
    const clock = el('td', 'hyper-tape-time', tapeClock(row.ts_ms));
    clock.title = row.ts_future ? `${time(row.ts_ms)} · source timestamp is ahead of this server's clock` : time(row.ts_ms);
    clock.dataset.label = 'Time';
    tr.append(clock);
    const side = el('td', `hyper-tape-side is-${row.side}`, row.side.toUpperCase());
    side.dataset.label = 'Side';
    side.title = 'Side as reported by Hyperliquidated';
    tr.append(side);
    const coin = el('td', 'hyper-tape-coin', row.coin);
    coin.dataset.label = 'Coin';
    tr.append(coin);
    const usd = el('td', 'hyper-tape-usd');
    usd.dataset.label = 'Fill USD';
    const amount = el('span', 'hyper-tape-usd-value', money(row.usd));
    const track = el('span', 'hyper-tape-usd-track');
    track.style.width = `${Math.max(3, 100 * row.usd / Math.max(largestShown, 1))}%`;
    usd.append(track, amount);
    tr.append(usd);
    const price = el('td', 'hyper-tape-price', tapePrice(row.px));
    price.dataset.label = 'Price';
    tr.append(price);
    const wallet = el('td', 'hyper-tape-wallet');
    wallet.dataset.label = 'Wallet';
    const link = el('a', '', row.label || shortWallet(row.addr));
    link.href = `https://hypurrscan.io/address/${encodeURIComponent(row.addr)}`;
    link.target = '_blank';
    link.rel = 'noopener noreferrer';
    link.title = row.addr;
    wallet.append(link);
    if (row.bot) wallet.append(el('span', 'hyper-tape-bot', 'BOT · source flag'));
    tr.append(wallet);
    const effect = el('td', 'hyper-tape-effect');
    effect.dataset.label = 'Position bias';
    const bias = positionBias(row);
    effect.append(el('strong', `hyper-bias is-${bias}`, BIAS_LABELS[bias]));
    if (row.venue?.state === 'matched') {
      const chip = el('span', 'hyper-tape-evidence is-venue', 'Hyperliquid fill');
      chip.title = `Hyperliquid's own fill record for this trade id: ${row.venue.dir}; position before the fill ${row.venue.start_position ?? '—'}`;
      effect.append(chip, el('span', 'hyper-tape-effect-text', row.venue.effect));
    } else if (row.anchor_state === 'anchored' && row.effect) {
      const chip = el('span', 'hyper-tape-evidence is-anchored', 'Source anchor');
      chip.title = 'Position read claimed by Hyperliquidated; not verified here';
      effect.append(chip, el('span', 'hyper-tape-effect-text', row.effect));
    } else if (row.anchor_state === 'inferred' && row.effect) {
      const chip = el('span', 'hyper-tape-evidence is-inferred', 'Source inferred');
      chip.title = 'Running net inferred by Hyperliquidated; not verified here';
      effect.append(chip, el('span', 'hyper-tape-effect-text', row.effect));
    } else if (row.venue?.state === 'not_found') {
      const chip = el('span', 'hyper-tape-evidence is-pending', 'Not found at Hyperliquid');
      chip.title = 'Hyperliquid did not return this trade id for the wallet after three lookups; it keeps only a wallet\'s 10,000 most recent fills.';
      effect.append(chip);
    } else {
      effect.append(el('span', 'hyper-tape-evidence is-pending', row.venue ? 'Looking up at Hyperliquid' : 'Not yet reported'));
    }
    tr.append(effect);
    return tr;
  }

  const rowSignature = (row, largestShown) => JSON.stringify([
    row.ts_ms, row.ts_future, row.side, row.coin, row.usd, row.px, row.addr, row.label, row.bot,
    row.anchor_state, row.effect, row.venue?.state, row.venue?.effect, Math.round(1000 * row.usd / Math.max(largestShown, 1)), tapeClock(row.ts_ms),
  ]);

  // Keeps each unchanged row's DOM node (keyed by trade id) and only creates, replaces, moves or removes what changed.
  function syncRows(target, filtered, largestShown) {
    if (target.querySelector('.hyper-tape-empty')) target.replaceChildren();
    let cursor = target.firstElementChild;
    const keep = new Set();
    for (const row of filtered) {
      keep.add(row.tid);
      const signature = rowSignature(row, largestShown);
      let entry = rowNodes.get(row.tid);
      if (!entry || entry.signature !== signature || !entry.node.isConnected) {
        const node = buildRow(row, largestShown);
        if (entry?.node.isConnected) {
          if (cursor === entry.node) cursor = node;
          entry.node.replaceWith(node);
        }
        entry = { node, signature };
        rowNodes.set(row.tid, entry);
      }
      if (cursor === entry.node) cursor = cursor.nextElementSibling;
      else target.insertBefore(entry.node, cursor);
    }
    while (cursor) {
      const next = cursor.nextElementSibling;
      cursor.remove();
      cursor = next;
    }
    for (const tid of [...rowNodes.keys()]) if (!keep.has(tid)) rowNodes.delete(tid);
  }

  const tapeSignature = data => JSON.stringify([data.state, data.error, data.more, data.max_rows, data.min_usd, data.lookback_ms,
    data.skipped_gap_ms, data.restarted_at_ms,
    (data.rows || []).map(row => `${row.tid}:${row.anchor_state}:${row.effect || ''}`).join('|')]);

  function renderTape(data) {
    if (!data) return;
    renderedSignature = tapeSignature(data);
    renderRadar(data);
    const liveSignature = [...activeCoins(data)].sort().join('|');
    if (forecastData && liveSignature !== forecastLiveSignature) {
      renderForecast(forecastData, data);
      forecastLiveSignature = liveSignature;
    }
    const minInput = $('hyper-tape-min');
    if (Number.isFinite(data.min_usd)) {
      // The source query already excludes smaller fills, so those filter choices could never match.
      for (const option of minInput.options) option.disabled = Number(option.value) < data.min_usd;
    }
    const min = Number(minInput.value);
    const search = $('hyper-tape-search').value.trim().toLowerCase();
    const showBots = $('hyper-tape-bots').checked;
    const matching = (data.rows || []).filter(row => row.usd >= min && (showBots || !row.bot) && (tapeSide === 'all' || row.side === tapeSide)
      && (!search || row.coin.toLowerCase().includes(search) || row.addr.includes(search) || row.label?.toLowerCase().includes(search)));
    document.querySelectorAll('[data-tape-side]').forEach(button => button.setAttribute('aria-pressed', String(button.dataset.tapeSide === tapeSide)));
    $('hyper-tape-clear').disabled = !search && !showBots && tapeSide === 'all' && minInput.selectedIndex === 0;
    const filtered = matching.slice(0, 100);
    const largestShown = Math.max(1, ...filtered.map(row => row.usd));
    renderFlow(matching, data);
    setText($('hyper-tape-zone'), `Time (${zoneLabel()})`);
    const target = $('hyper-tape-rows');
    if (!filtered.length) {
      const tr = el('tr');
      const floor = Number.isFinite(data.min_usd) ? money(data.min_usd) : 'the minimum-size';
      const td = el('td', 'hyper-tape-empty', data.error && !data.rows?.length
        ? 'The source tape is unavailable. Retrying automatically.'
        : data.rows?.length ? 'No retained fills match these filters. Clear filters or choose another coin.'
          : `No ${floor}+ fills in the ${lookbackLabel(data.lookback_ms)} query window. The source may be delayed.`);
      td.colSpan = 7;
      tr.append(td);
      target.replaceChildren(tr);
      rowNodes.clear();
    } else syncRows(target, filtered, largestShown);
    displayedTape = data;
    const retained = data.rows || [];
    setText($('hyper-tape-count'), `${filtered.length} shown · ${matching.length} matching · ${retained.length} retained`);
    updateTapeStatus();
  }

  function updateTapeStatus() {
    if (!tapeData) return;
    const state = $('hyper-tape-state');
    const hasRows = (tapeData.rows || []).length > 0;
    const label = !following ? 'Ⅱ PAUSED · display frozen'
      : tapeData.state === 'unavailable' ? '○ SOURCE UNAVAILABLE'
        : tapeData.error ? '◐ SOURCE ERROR · SHOWING LAST FILLS'
          : tapeData.state === 'catching_up' ? '◐ CATCHING UP'
            : tapeData.state === 'stale' ? '◐ NOT RECENTLY REFRESHED'
              : tapeData.state === 'quiet' ? '● SOURCE OK · NO NEW FILLS'
                : tapeData.state === 'empty' ? '○ NO RECENT FILLS OBSERVED'
                  : tapeData.state === 'loading' ? 'Connecting to fills…' : '● FOLLOWING SOURCE';
    setText(state, label);
    const className = `is-${following ? tapeData.state : 'paused'}`;
    if (state.className !== className) state.className = className;
    if (state.title !== (tapeData.error || '')) state.title = tapeData.error || '';
    setText($('hyper-tape-age'), tapeAge(tapeData.latest_fill_ms));
    const rows = tapeData.rows || [];
    const unreported = rows.filter(row => row.anchor_state === 'anchoring').length;
    const venueCount = state => rows.filter(row => row.venue?.state === state).length;
    const venueNotFound = venueCount('not_found'), venueLine = `${venueCount('matched')}/${rows.length} retained fills matched to Hyperliquid's fill record · ${venueCount('pending')} looking up${venueNotFound ? ` · ${venueNotFound} not found` : ''}${tapeData.venue?.error ? ` · lookups delayed: ${tapeData.venue.error}` : ''}`;
    const restart = tapeData.restart_reason === 'stale_cursor' && Number.isFinite(tapeData.skipped_gap_ms)
      ? ` · tape restarted ${time(tapeData.restarted_at_ms)}; ${gapLabel(tapeData.skipped_gap_ms)} of fills were not collected`
      : tapeData.restart_reason === 'cursor_backwards'
        ? ` · tape restarted ${time(tapeData.restarted_at_ms)} after the source cursor moved backwards` : '';
    setText($('hyper-tape-context'), hasRows
      ? `${tapeData.venue ? venueLine : `${unreported}/${rows.length} retained fills have no position effect reported yet; their bias stays Unclear`}${restart}` : `Position bias —${restart}`);
  }

  async function loadTape() {
    if (tapeBusy) return;
    tapeBusy = true;
    try {
      tapeData = await getJson('/api/hyperliquid/tape');
      if (following || !displayedTape) {
        if (tapeSignature(tapeData) !== renderedSignature || !displayedTape) renderTape(tapeData);
        else { displayedTape = tapeData; updateTapeStatus(); }
      } else updateTapeStatus();
    } catch (error) {
      const rows = tapeData?.rows || [];
      // Rows already on screen stay; the state says the bridge is unreachable rather than pretending they are current.
      tapeData = { ...(tapeData || { rows: [] }), state: rows.length ? 'stale' : 'unavailable', error: `local bridge: ${error.message}` };
      if (!displayedTape) renderTape(tapeData);
      else updateTapeStatus();
    } finally { tapeBusy = false; }
  }

  let forecastBusy = false;
  async function loadForecast() {
    if (forecastBusy) return;
    forecastBusy = true;
    try {
      forecastData = await getJson('/api/hyperliquid/forecast');
    } catch (error) {
      const previous = forecastData;
      const maxAge = Number.isFinite(previous?.max_age_ms) ? previous.max_age_ms : 36 * 3_600_000;
      forecastData = previous?.retrieved_at_ms && Date.now() - previous.retrieved_at_ms <= maxAge
        ? { ...previous, state: 'stale', error: error.message }
        : { ...(previous || {}), state: 'unavailable', bullish: [], bearish: [], error: error.message };
    } finally {
      forecastBusy = false;
    }
    renderForecast(forecastData);
    forecastLiveSignature = [...activeCoins(displayedTape || tapeData)].sort().join('|');
    renderRadar(displayedTape || tapeData);
  }

  function renderEvents(lane) {
    lastEventsLane = lane;
    const target = $('hyper-events');
    const query = $('hyper-events-search').value.trim().toLowerCase();
    const kind = $('hyper-events-kind').value;
    const sort = $('hyper-events-sort').value;
    const key = JSON.stringify([lane || null, query, kind, sort]);
    if (key === lastEventsKey) return;
    lastEventsKey = key;
    const sourceRows = lane?.rows || [];
    const rows = sourceRows.filter(row => (kind === 'all' || row.event === kind)
      && (!query || [row.coin, row.addr, row.label, row.event, row.side].some(value => String(value || '').toLowerCase().includes(query))));
    rows.sort((a, b) => sort === 'largest'
      ? Math.abs(b.delta_usd || 0) - Math.abs(a.delta_usd || 0) || (b.ts_ms || 0) - (a.ts_ms || 0)
      : (b.ts_ms || 0) - (a.ts_ms || 0) || Math.abs(b.delta_usd || 0) - Math.abs(a.delta_usd || 0));
    setText($('hyper-events-count'), `${rows.length} / ${sourceRows.length} moves`);
    if (!rows.length) {
      emptyTable(target, !sourceRows.length
        ? lane?.state === 'unavailable' ? 'Large book changes are unavailable from the source right now.'
          : 'No tracked book moves crossed the source thresholds in this view.'
        : 'No moves match these filters. Try another coin or move type.', 7);
      return;
    }
    const fragment = document.createDocumentFragment();
    const largestShown = Math.max(1, ...rows.map(row => Math.abs(row.delta_usd || 0)));
    for (const row of rows) {
      const tr = el('tr', 'hyper-data-row');
      const coin = el('td', 'hyper-data-coin');
      coin.dataset.label = 'Coin / move';
      coin.append(el('strong', '', row.coin || 'Unknown coin'), el('span', 'hyper-event-kind', eventName(row)));
      tr.append(coin);
      const change = el('td', 'hyper-data-change', moveSize(row));
      change.dataset.label = 'Change';
      const magnitude = el('span', 'hyper-data-bar');
      magnitude.style.width = `${100 * Math.abs(row.delta_usd || 0) / largestShown}%`;
      magnitude.title = 'Bar length relative to the largest move shown';
      change.append(magnitude);
      tr.append(change);
      const position = el('td', 'hyper-data-position');
      position.dataset.label = 'Position';
      position.append(el('span', `hyper-position-pill is-${row.side === 'long' || row.side === 'short' ? row.side : 'unknown'}`, row.side || '—'));
      tr.append(position);
      const wallet = shortWallet(row.addr);
      const walletCell = el('td', 'hyper-data-wallet', row.label && row.label !== wallet ? `${row.label} · ${wallet}` : wallet);
      walletCell.dataset.label = 'Tracked wallet';
      walletCell.title = row.addr || '';
      tr.append(walletCell);
      const read = el('td', 'hyper-data-read', time(row.ts_ms));
      read.dataset.label = 'Later read';
      if (row.wallet_stale) read.append(el('span', 'hyper-stale-flag', 'STALE'));
      tr.append(read);
      const gap = el('td', 'hyper-data-gap', Number.isFinite(row.read_gap_s) ? `${Math.round(row.read_gap_s / 60)} min` : '—');
      gap.dataset.label = 'Read gap';
      tr.append(gap);
      const action = el('td', 'hyper-data-action');
      action.dataset.label = 'Investigate';
      if (row.coin) {
        const inspect = el('button', 'hyper-event-inspect', 'Current tape ↗');
        inspect.type = 'button';
        inspect.dataset.coin = row.coin;
        inspect.title = 'Search the retained tape for this coin; no matching fill is guaranteed';
        inspect.setAttribute('aria-label', `Check current ${row.coin} tape`);
        action.append(inspect);
      }
      tr.append(action);
      fragment.append(tr);
    }
    target.replaceChildren(fragment);
  }

  function renderBooks(lane) {
    lastBooksLane = lane;
    const target = $('hyper-books');
    const query = $('hyper-books-search').value.trim().toLowerCase();
    const sort = $('hyper-books-sort').value;
    const key = JSON.stringify([lane || null, query, sort]);
    if (key === lastBooksKey) return;
    lastBooksKey = key;
    const sourceRows = lane?.rows || [];
    const rows = sourceRows.filter(row => !query || [row.label, row.addr, row.biggest?.coin].some(value => String(value || '').toLowerCase().includes(query)));
    rows.sort((a, b) => sort === 'net' ? Math.abs(b.net_usd || 0) - Math.abs(a.net_usd || 0)
      : sort === 'recent' ? (b.read_ms || 0) - (a.read_ms || 0)
        : (b.gross_usd || 0) - (a.gross_usd || 0));
    setText($('hyper-books-count'), `${rows.length} / ${sourceRows.length} books`);
    if (!rows.length) {
      emptyTable(target, !sourceRows.length
        ? lane?.state === 'unavailable' ? 'Tracked open books are unavailable from the source right now.'
          : 'No tracked open books met the source size threshold.'
        : 'No tracked books match this search.', 6);
      return;
    }
    const fragment = document.createDocumentFragment();
    for (const row of rows) {
      const tr = el('tr', 'hyper-data-row');
      const identity = el('td', 'hyper-data-wallet');
      identity.dataset.label = 'Tracked wallet';
      const wallet = shortWallet(row.addr);
      identity.append(el('strong', '', row.label || wallet));
      if (row.label && row.label !== wallet) identity.append(el('small', '', wallet));
      identity.title = row.addr || '';
      tr.append(identity);
      const grossCell = el('td', 'hyper-data-change', money(row.gross_usd));
      grossCell.dataset.label = 'Gross';
      tr.append(grossCell);
      const split = el('td', 'hyper-data-split');
      split.dataset.label = 'Long / short split';
      if (Number.isFinite(row.long_usd) && Number.isFinite(row.short_usd)) {
        const gross = Math.max(0, row.long_usd) + Math.max(0, row.short_usd);
        const longShare = gross > 0 ? Math.max(0, Math.min(100, 100 * row.long_usd / gross)) : 50;
        const bar = el('div', 'hyper-book-bar');
        bar.setAttribute('role', 'img');
        bar.setAttribute('aria-label', `${money(row.long_usd)} long, ${money(row.short_usd)} short`);
        const long = el('span', 'hyper-book-long');
        long.style.width = `${longShare}%`;
        const short = el('span', 'hyper-book-short');
        short.style.width = `${100 - longShare}%`;
        bar.append(long, short);
        split.append(bar);
      }
      split.append(el('span', 'hyper-book-split', `${money(row.long_usd)} long / ${money(row.short_usd)} short`));
      tr.append(split);
      const net = el('td', `hyper-data-net ${row.net_usd < 0 ? 'is-short' : 'is-long'}`, signedMoney(row.net_usd));
      net.dataset.label = 'Net';
      tr.append(net);
      const largest = el('td', 'hyper-data-largest', row.biggest?.coin
        ? `${row.biggest.coin} ${row.biggest.side || ''} · ${money(row.biggest.usd)}` : '—');
      largest.dataset.label = 'Largest position';
      tr.append(largest);
      const read = el('td', 'hyper-data-read', time(row.read_ms));
      read.dataset.label = 'Last read';
      if (row.stale) read.append(el('span', 'hyper-stale-flag', 'STALE'));
      tr.append(read);
      fragment.append(tr);
    }
    target.replaceChildren(fragment);
  }

  let busy = false;
  async function load() {
    if (busy) return;
    busy = true;
    $('hyper-refresh').disabled = true;
    // The loading label only appears before the first successful read; later refreshes keep the last state visible.
    if (!booksLoaded) setText($('hyper-state'), 'Reading tracked books…');
    try {
      const data = await getJson('/api/hyperliquid/overview');
      renderEvents(data.events);
      renderBooks(data.books);
      booksLoaded = true;
      const states = [data.events?.state, data.books?.state];
      setText($('hyper-state'), states.every(state => state === 'current') ? '● SOURCE AVAILABLE'
        : states.every(state => state === 'unavailable') ? '○ SOURCE UNAVAILABLE' : '◐ PARTIAL / STALE SOURCE');
      setText($('hyper-read'), Number.isFinite(data.fetched_at_ms)
        ? `Last good source read ${time(data.fetched_at_ms)} · cached up to 20s` : 'No usable source read yet');
    } catch {
      if (booksLoaded) {
        setText($('hyper-state'), '◐ LOCAL BRIDGE UNREACHABLE · SHOWING LAST READ');
        setText($('hyper-read'), 'Could not reach the local data bridge; rows below are from the last successful read');
      } else {
        setText($('hyper-state'), '○ SOURCE UNAVAILABLE');
        setText($('hyper-read'), 'Could not reach the local data bridge');
        emptyTable($('hyper-events'), 'Could not load large book changes. Try again shortly.', 7);
        emptyTable($('hyper-books'), 'Could not load tracked open books. Try again shortly.', 6);
        setText($('hyper-events-count'), '0 / 0 moves');
        setText($('hyper-books-count'), '0 / 0 books');
        lastEventsKey = null;
        lastBooksKey = null;
      }
    } finally {
      busy = false;
      $('hyper-refresh').disabled = false;
    }
  }
  $('hyper-refresh').addEventListener('click', load);
  for (const id of ['hyper-radar-list', 'hyper-radar-overlaps', 'hyper-forecast-bullish', 'hyper-forecast-bearish']) {
    $(id).addEventListener('click', event => {
      const coin = event.target.closest('button[data-coin]')?.dataset.coin;
      if (coin) selectCoin(coin);
    });
  }
  $('hyper-brief-action').addEventListener('click', event => {
    if (event.currentTarget.dataset.coin) selectCoin(event.currentTarget.dataset.coin);
  });
  $('hyper-events').addEventListener('click', event => {
    const coin = event.target.closest('button[data-coin]')?.dataset.coin;
    if (coin) selectCoin(coin);
  });
  for (const id of ['hyper-events-search', 'hyper-events-kind', 'hyper-events-sort']) {
    $(id).addEventListener(id === 'hyper-events-search' ? 'input' : 'change', () => renderEvents(lastEventsLane));
  }
  for (const id of ['hyper-books-search', 'hyper-books-sort']) {
    $(id).addEventListener(id === 'hyper-books-search' ? 'input' : 'change', () => renderBooks(lastBooksLane));
  }
  document.querySelectorAll('[data-tape-side]').forEach(button => button.addEventListener('click', () => {
    tapeSide = button.dataset.tapeSide;
    renderTape(displayedTape || tapeData);
  }));
  document.querySelectorAll('[data-chart-mode]').forEach(button => button.addEventListener('click', () => {
    chartMode = button.dataset.chartMode;
    renderTape(displayedTape || tapeData);
  }));
  $('hyper-tape-clear').addEventListener('click', () => {
    $('hyper-tape-search').value = '';
    $('hyper-tape-bots').checked = false;
    tapeSide = 'all';
    const firstAvailable = [...$('hyper-tape-min').options].find(option => !option.disabled);
    if (firstAvailable) $('hyper-tape-min').value = firstAvailable.value;
    renderTape(displayedTape || tapeData);
  });
  for (const id of ['hyper-tape-min', 'hyper-tape-search', 'hyper-tape-bots']) {
    $(id).addEventListener(id === 'hyper-tape-search' ? 'input' : 'change', () => renderTape(displayedTape || tapeData));
  }
  $('hyper-tape-follow').addEventListener('click', () => {
    following = !following;
    $('hyper-tape-follow').setAttribute('aria-pressed', String(following));
    $('hyper-tape-follow').textContent = following ? '● Following' : 'Ⅱ Paused';
    if (following) renderTape(tapeData);
    else updateTapeStatus();
  });
  document.addEventListener('visibilitychange', () => { if (!document.hidden) { load(); loadTape(); loadForecast(); } });
  setInterval(() => { if (!document.hidden) load(); }, 30_000);
  setInterval(() => { if (!document.hidden) loadTape(); }, 5_000);
  setInterval(() => { if (!document.hidden) updateTapeStatus(); }, 1_000);
  setInterval(() => { if (!document.hidden) loadForecast(); }, 10 * 60_000);
  loadTape();
  loadForecast();
  load();
})();
