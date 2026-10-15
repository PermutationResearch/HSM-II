(() => {
  const WINDOW_SECONDS = 30 * 60;
  const LIMIT = 8;

  const number = (value) => typeof value === 'number' && Number.isFinite(value) ? value : null;
  const actor = (row) => row.wallet || row.handle || row.trader || row.id;
  const descending = (field) => (a, b) => b[field] - a[field] || b.lastTs - a.lastTs || a.symbol.localeCompare(b.symbol);

  function collect(rows, hasWarning) {
    const tokens = new Map();
    for (const row of rows) {
      const token = typeof row.token === 'string' ? row.token.toLowerCase() : null;
      if (!token || !['buy', 'sell'].includes(row.side)) continue;
      const value = number(row.usd);
      let entry = tokens.get(token);
      if (!entry) {
        entry = {
          token,
          symbol: row.symbol || `${token.slice(0, 6)}…${token.slice(-4)}`,
          pairUrl: row.pair_url || null,
          buyUsd: 0,
          sellUsd: 0,
          buyTrades: 0,
          sellTrades: 0,
          buyers: new Set(),
          sellers: new Set(),
          unknownUsd: 0,
          warning: false,
          lastTs: row.ts,
        };
        tokens.set(token, entry);
      }
      entry.symbol = row.symbol || entry.symbol;
      entry.pairUrl ||= row.pair_url || null;
      entry.lastTs = Math.max(entry.lastTs, row.ts);
      entry.warning ||= hasWarning(row);
      entry[`${row.side}Trades`] += 1;
      if (actor(row)) entry[row.side === 'buy' ? 'buyers' : 'sellers'].add(actor(row));
      if (value === null) entry.unknownUsd += 1;
      else entry[row.side === 'buy' ? 'buyUsd' : 'sellUsd'] += Math.max(0, value);
    }
    return [...tokens.values()].map((entry) => ({
      ...entry,
      buyerCount: entry.buyers.size,
      sellerCount: entry.sellers.size,
      netUsd: entry.buyUsd - entry.sellUsd,
      tradeCount: entry.buyTrades + entry.sellTrades,
    }));
  }

  function potential(entries) {
    const candidates = entries.filter((entry) => !entry.warning && entry.buyUsd > 0 && entry.netUsd > 0);
    const maxNet = Math.max(1, ...candidates.map((entry) => entry.netUsd));
    const maxBuyers = Math.max(1, ...candidates.map((entry) => entry.buyerCount));
    const maxBuys = Math.max(1, ...candidates.map((entry) => entry.buyTrades));
    return candidates.map((entry) => {
      const volume = entry.buyUsd + entry.sellUsd;
      const buyPressure = volume > 0 ? entry.buyUsd / volume : 0;
      const netStrength = Math.max(0, entry.netUsd) / maxNet;
      const breadth = Math.log1p(entry.buyerCount) / Math.log1p(maxBuyers);
      const activity = Math.log1p(entry.buyTrades) / Math.log1p(maxBuys);
      return { ...entry, score: Math.round(100 * buyPressure * (0.45 * netStrength + 0.35 * breadth + 0.20 * activity)) };
    }).sort(descending('score')).slice(0, LIMIT);
  }

  function summarize(rows, { now = Math.floor(Date.now() / 1000), clean = false, hasWarning = () => false } = {}) {
    const cutoff = now - WINDOW_SECONDS;
    const recent = (Array.isArray(rows) ? rows : []).filter((row) => number(row?.ts) !== null && row.ts >= cutoff && row.ts <= now);
    const cleanRows = recent.filter((row) => !hasWarning(row));
    const ranked = collect(clean ? cleanRows : recent, hasWarning);
    const all = collect(recent, hasWarning);
    const times = recent.map((row) => row.ts);
    return {
      bought: ranked.filter((entry) => entry.buyUsd > 0).sort(descending('buyUsd')).slice(0, LIMIT),
      sold: ranked.filter((entry) => entry.sellUsd > 0).sort(descending('sellUsd')).slice(0, LIMIT),
      potential: potential(all),
      clean,
      recentCount: recent.length,
      rankedCount: clean ? cleanRows.length : recent.length,
      pricedCount: recent.filter((row) => number(row.usd) !== null).length,
      coveredSeconds: times.length ? Math.min(WINDOW_SECONDS, now - Math.min(...times)) : 0,
      requestedSeconds: WINDOW_SECONDS,
    };
  }

  function memeBoard(rows, tokens, { now = Math.floor(Date.now() / 1000), hasWarning = () => false, tokenFresh = false } = {}) {
    const memeRows = (Array.isArray(rows) ? rows : []).filter((row) => row?.is_stock === 0 || row?.is_stock === false);
    const recent = memeRows.filter((row) => number(row?.ts) !== null && row.ts >= now - WINDOW_SECONDS && row.ts <= now);
    const economic = recent.filter((row) => row.priced !== 'no_cash_leg'
      && ![...(row.flags || []), ...(row.provider_labels || [])].some((flag) => /not a real buy/i.test(flag)));
    const observed = collect(economic, hasWarning);
    const buyTotal = observed.reduce((sum, entry) => sum + entry.buyUsd, 0);
    const sellTotal = observed.reduce((sum, entry) => sum + entry.sellUsd, 0);
    const uniqueBuyers = new Set(economic.filter((row) => row.side === 'buy').map(actor).filter(Boolean)).size;
    const market = tokenFresh ? (Array.isArray(tokens) ? tokens : []).filter((token) => token?.is_stock === 0 || token?.is_stock === false) : [];
    const byToken = new Map(market.map((token) => [String(token.token).toLowerCase(), token]));
    const eligible = observed.filter((entry) => {
      const token = byToken.get(entry.token);
      return !entry.warning && !token?.flags?.length && entry.unknownUsd === 0 && entry.buyerCount >= 2
        && entry.netUsd > 0 && number(token?.liquidity) !== null && token.liquidity >= 50_000;
    });
    const risk = collect(recent, hasWarning).map((entry) => {
      const token = byToken.get(entry.token);
      const flags = [...new Set([
        ...recent.filter((row) => String(row.token).toLowerCase() === entry.token).flatMap((row) => [
          ...(Array.isArray(row.flags) ? row.flags : []), ...(Array.isArray(row.provider_labels) ? row.provider_labels : []),
        ]),
        ...(Array.isArray(token?.flags) ? token.flags : []),
      ])];
      if (number(token?.liquidity) !== null && token.liquidity < 50_000) flags.push('thin pool (<$50k)');
      return { ...entry, reasons: flags };
    }).filter((entry) => entry.reasons.length).sort((a, b) => b.buyUsd + b.sellUsd - a.buyUsd - a.sellUsd).slice(0, LIMIT);
    const winners = market.filter((token) => number(token.change24) !== null && token.change24 > 0
      && number(token.liquidity) !== null && token.liquidity >= 50_000 && !token.flags?.length)
      .sort((a, b) => b.change24 - a.change24).slice(0, LIMIT);
    const eligibleTokens = new Set(eligible.map((entry) => entry.token));
    const observedByToken = new Map(observed.map((entry) => [entry.token, entry]));
    const watchTokens = [
      ...observed.filter((entry) => {
        const quote = byToken.get(entry.token);
        return entry.buyUsd > 0 && entry.netUsd > 0 && !entry.warning && !quote?.flags?.length
          && (number(quote?.liquidity) === null || quote.liquidity >= 50_000);
      })
        .sort((a, b) => Number(eligibleTokens.has(b.token)) - Number(eligibleTokens.has(a.token)) || b.netUsd - a.netUsd)
        .slice(0, 2).map((entry) => entry.token),
      ...winners.slice(0, 3).map((token) => String(token.token).toLowerCase()),
    ];
    const watch = [...new Set(watchTokens)].map((token) => {
      const flow = observedByToken.get(token);
      const quote = byToken.get(token);
      const buyerCount = flow?.buyerCount || 0;
      let status = 'No tracked buy in 30m';
      if (flow?.sellUsd > 0) status = 'Observed sell only';
      if (flow?.buyUsd > 0) status = flow.unknownUsd > 0 ? 'Some trades unpriced'
        : buyerCount < 2 ? 'Only one observed buyer' : 'Flow needs more evidence';
      if (eligibleTokens.has(token)) status = 'Meets flow screen';
      return {
        token, symbol: flow?.symbol || quote?.symbol || `${token.slice(0, 6)}…${token.slice(-4)}`,
        pairUrl: flow?.pairUrl || quote?.pair_url || null,
        buyUsd: flow?.buyUsd || 0, sellUsd: flow?.sellUsd || 0, buyerCount,
        change24: number(quote?.change24), liquidity: number(quote?.liquidity), status,
        screenPass: eligibleTokens.has(token),
      };
    });
    const times = recent.map((row) => row.ts);
    return {
      winners,
      bought: observed.filter((entry) => entry.buyUsd > 0).sort(descending('buyUsd')).slice(0, LIMIT),
      sold: observed.filter((entry) => entry.sellUsd > 0).sort(descending('sellUsd')).slice(0, LIMIT),
      potential: potential(eligible),
      watch,
      risk,
      flow: observed.filter((entry) => entry.buyUsd + entry.sellUsd > 0)
        .sort((a, b) => Math.abs(b.netUsd) - Math.abs(a.netUsd)).slice(0, 12),
      buyTotal,
      sellTotal,
      netTotal: buyTotal - sellTotal,
      uniqueBuyers,
      recentCount: economic.length,
      excludedCount: recent.length - economic.length,
      pricedCount: economic.filter((row) => number(row.usd) !== null).length,
      coveredSeconds: times.length ? Math.min(WINDOW_SECONDS, now - Math.min(...times)) : 0,
      tokenFresh,
    };
  }

  window.pulseDashboard = { summarize, memeBoard, windowSeconds: WINDOW_SECONDS };
})();
