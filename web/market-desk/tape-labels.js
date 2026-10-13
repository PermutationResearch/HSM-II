(() => {
  const known = /^(not a real (?:buy|sell)(?: \([a-z]+\))?|sold a free bag(?: \([a-z]+\))?|potential honeypot|few sellers|pool \d+[smhd] old|pile-in \d+|pool drained|parked liquidity|untradeable|no market|spam)$/;
  const warning = /^(not a real |sold a free bag|potential honeypot|few sellers|pool drained|parked liquidity|untradeable|no market|spam$)/;
  const diagnostics = {
    UNPRICED: 'USD price unavailable; the dash does not mean a zero-dollar trade.',
    'UNKNOWN TOKEN': 'Token metadata is unresolved; the contract address remains its identity.',
    NATIVE: 'Settlement involved native currency, wrapped or reconstructed from the swap delta.',
    NETTED: 'Several swaps shared a settlement transfer; the displayed leg may precede hook fees.',
    'DUPE SYMBOL': 'Several contracts declare this ticker; compare the contract addresses.',
    'EST. PRICE': 'USD value is an estimate rather than a directly readable cash leg.',
  };
  const flagsFor = (fill) => (Array.isArray(fill.flags) ? fill.flags : []).filter((flag) => typeof flag === 'string' && known.test(flag)
    && (fill.origin !== 'live-rpc' || fill.label_evidence?.[flag]?.verified === true));
  const short = (flag) => {
    const notTrade = flag.match(/^not a real (?:buy|sell) \((\w+)\)$/);
    if (notTrade) return `✕${({ transferred: 'xfer', airdropped: 'airdrop', spoofed: 'spoof', planted: 'plant', gifted: 'gift' })[notTrade[1]] || notTrade[1]}`;
    if (flag.startsWith('sold a free bag')) return 'free bag';
    if (/^pool .+ old$/.test(flag)) return flag.slice(0, -4);
    return ({ 'potential honeypot': 'honeypot?', 'pool drained': 'drained', 'parked liquidity': 'parked liq', 'no market': 'no mkt', untradeable: 'no sell' })[flag] || flag;
  };
  const explanation = (flag, fill) => {
    const evidence = fill.label_evidence?.[flag]?.note;
    if (typeof evidence === 'string' && evidence) return `${flag}: ${evidence}`;
    const unpaid = flag.match(/^not a real buy \((\w+)\)$/)?.[1];
    const unpaidNotes = {
      airdropped: 'the source reports distribution to many tracked wallets without payment by those recipients. Receiving tokens is not a purchase.',
      planted: 'the source identifies another payer sending a purchase into this wallet. Relay can deliver to a recipient different from the payer; an on-chain receipt alone does not show that the trader placed the order.',
      gifted: 'the source reports that someone else funded these tokens for the wallet; the named trader did not pay for the purchase.',
      transferred: 'the source reports tokens received without payment; this is a transfer, not a purchase.',
      spoofed: 'the source reports an unpaid token using another token’s ticker. The contract address, not its name, identifies the asset.',
    };
    if (unpaidNotes[unpaid]) return `${flag}: ${unpaidNotes[unpaid]}`;
    if (flag.startsWith('not a real sell')) return `${flag}: the source reports tokens leaving without sale proceeds; this is a transfer, not a sale.`;
    if (flag.startsWith('not a real')) return `${flag}: the source classifies this as an unpaid transfer or another payer's purchase, not the named trader's own order.`;
    if (flag.startsWith('sold a free bag')) return `${flag}: sale proceeds are reported, but the source has no purchase cost for this received inventory.`;
    if (flag === 'potential honeypot' || flag === 'few sellers') return `${flag}: the source reports many buyers and few sellers. This alone does not establish whether selling is restricted.`;
    if (flag.startsWith('pool ') && flag.endsWith(' old')) return `${flag}: age reported for the pool; a young pool may have limited liquidity history.`;
    const pileIn = flag.match(/^pile-in (\d+)$/)?.[1];
    if (pileIn) return `${flag}: the source observed ${pileIn} tracked wallets receiving this token within ten minutes of its appearance. This is not evidence of ${pileIn} independent purchases. A sender can use Relay to deliver tokens into other wallets; rhtrenches says it checks Relay for who paid and updates planted/gifted classifications as results arrive. Those payer checks are supplied by rhtrenches, not performed by our local feed.`;
    return `${flag}: ${({ 'pool drained': 'the source reports depleted liquidity', 'parked liquidity': 'the source reports large liquidity with little trading in a young pool', untradeable: 'the source reports no usable selling market', 'no market': 'the source has no indexed market for this token', spam: 'the source detected promotional or claim-link naming' })[flag] || flag}.`;
  };
  const details = (fill) => {
    const notes = [];
    if (fill.origin === 'rhtrenches-public') notes.push('Source: rhtrenches.com public tracked-trader feed. Labels are supplied by that service, not independently verified here.');
    else if (fill.origin !== 'live-rpc') notes.push('Captured snapshot labels; not a current market assessment.');
    if (fill.origin === 'live-rpc' && fill.pool_verified !== true) notes.push('Pool authentication is not established. This provisional event is excluded from confirmed wallet accounting.');
    if (fill.usd == null) notes.push(diagnostics.UNPRICED);
    if (fill.symbol_resolved === false) notes.push(diagnostics['UNKNOWN TOKEN']);
    for (const flag of fill.flags || []) if (diagnostics[flag]) notes.push(diagnostics[flag]);
    if (fill.priced && !['cash_leg', 'anchor'].includes(fill.priced)) notes.push(`USD valuation source: ${fill.priced}; the value is estimated.`);
    if (fill.origin === 'live-rpc') notes.push(`Actor attribution: ${fill.wallet_source || 'unknown'}. Confirmation: ${fill.canonicality || 'unconfirmed'}.`);
    for (const flag of flagsFor(fill)) notes.push(explanation(flag, fill));
    if (fill.token) notes.push(`Contract: ${fill.token}`);
    return [...new Set(notes)].join('\n');
  };
  const makeButton = (className, text, note, label) => {
    const button = document.createElement('button');
    button.type = 'button'; button.className = className; button.textContent = text;
    button.dataset.tapeDetails = note;
    button.setAttribute('aria-label', label); button.setAttribute('aria-describedby', 'tape-details');
    return button;
  };
  const appendTags = (target, fill) => {
    const flags = flagsFor(fill);
    const notReal = flags.some((flag) => flag.startsWith('not a real'));
    const sourceClaim = fill.origin !== 'live-rpc';
    if (fill.new_position && !notReal && (sourceClaim || fill.position_history_complete === true && fill.wallet_settlement_verified === true)) {
      const first = document.createElement('span'); first.className = 'first-buy'; first.textContent = ' FIRST BUY';
      first.title = sourceClaim ? 'First buy according to the source history.' : 'First buy in the authenticated complete position history.'; target.append(first);
    }
    if (fill.is_stock && (sourceClaim || fill.stock_verified === true)) {
      const stock = document.createElement('span'); stock.className = 'stock'; stock.textContent = ' STOCK';
      stock.title = sourceClaim ? 'Stock classification supplied by the source.' : 'Authenticated equity-token identity.'; target.append(stock);
    }
    if (flags.length) target.append(makeButton(`flag tape-tags${flags.some((flag) => ['potential honeypot', 'pool drained', 'parked liquidity'].includes(flag)) ? ' risk-tag' : ''}`,
      flags.slice(0, 2).map(short).join(' '), details(fill), `Labels for ${fill.symbol || fill.token}`));
    else target.append(makeButton('tape-info', 'ⓘ', details(fill), `Trade details for ${fill.symbol || fill.token}`));
  };
  const tokenRisk = /^(potential honeypot|few sellers|pool drained|parked liquidity|untradeable|no market|pile-in \d+)$/;
  const tokenSignals = (fills) => {
    const labels = new Map();
    for (const fill of fills || []) for (const flag of flagsFor(fill)) {
      if (tokenRisk.test(flag) && !labels.has(flag)) labels.set(flag, fill);
    }
    if (!labels.size) return null;
    const priority = new Map([
      ['pool drained', 0], ['parked liquidity', 1], ['potential honeypot', 2], ['few sellers', 3],
      ['untradeable', 4], ['no market', 5],
    ]);
    const flags = [...labels.keys()].sort((left, right) => (priority.get(left) ?? 6) - (priority.get(right) ?? 6) || left.localeCompare(right));
    const risk = flags.some((flag) => ['potential honeypot', 'pool drained', 'parked liquidity'].includes(flag));
    const note = [
      fills.some(fill => fill.source)
        ? 'Token-level market assessments supplied by rhtrenches.com. These assessments are not independently verified here.'
        : 'Token-level signals from rows in the active tape source. They are not an independent local market assessment.',
      ...flags.map((flag) => {
        const row = labels.get(flag);
        const provenance = row.source ? ` Source: ${row.source}; fetched ${Number.isFinite(row.fetched_at) ? new Date(row.fetched_at * 1000).toISOString() : 'at an unknown time'}.${row.signal_stale ? ' Stale assessment; current market state is unknown.' : ''}` : '';
        return explanation(flag, row) + provenance;
      }),
    ].join('\n');
    return makeButton(`flag token-signals${risk ? ' risk-tag' : ''}`, flags.slice(0, 2).map(short).join(' ') + (flags.some(flag => labels.get(flag).signal_stale) ? ' · stale' : ''), note,
      `Token signals: ${flags.join(', ')}`);
  };
  const copyContract = (token) => {
    const button = document.createElement('button');
    button.type = 'button'; button.className = 'contract-copy';
    button.textContent = `${String(token).slice(0, 10)}…${String(token).slice(-4)}`;
    button.title = 'Copy contract address'; button.setAttribute('aria-label', `Copy contract address ${token}`);
    button.addEventListener('click', async () => {
      try { await navigator.clipboard.writeText(token); button.textContent = 'copied'; }
      catch { button.textContent = 'copy unavailable'; }
    });
    return button;
  };
  const tip = document.createElement('div');
  tip.id = 'tape-details'; tip.className = 'tape-details'; tip.role = 'tooltip'; tip.hidden = true;
  document.body.append(tip);
  const show = (target) => { tip.textContent = target.dataset.tapeDetails; tip.hidden = false; };
  const hide = () => { tip.hidden = true; };
  for (const eventName of ['mouseover', 'focusin']) document.addEventListener(eventName, (event) => {
    const target = event.target.closest?.('[data-tape-details]'); if (target) show(target);
  });
  for (const eventName of ['mouseout', 'focusout']) document.addEventListener(eventName, (event) => { if (event.target.closest?.('[data-tape-details]')) hide(); });
  document.addEventListener('click', (event) => { const target = event.target.closest?.('[data-tape-details]'); if (target) show(target); else hide(); });
  document.addEventListener('keydown', (event) => { if (event.key === 'Escape') hide(); });
  window.tapePresentation = { appendTags, tokenSignals, copyContract,
    isNotReal: (fill) => flagsFor(fill).some((flag) => flag.startsWith('not a real ')),
    hasWarning: (fill) => flagsFor(fill).some((flag) => warning.test(flag)),
  };
})();
