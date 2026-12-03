// Shared entity matching and playbook command data for the isolated Token Input composer.
(function (scope) {
  'use strict';

  const ASSETS = [
    ['BTC', 'Bitcoin'], ['ETH', 'Ethereum'], ['SOL', 'Solana'], ['HYPE', 'Hyperliquid token'],
    ['AAPL', 'Apple'], ['NVDA', 'NVIDIA'], ['MSFT', 'Microsoft'], ['TSLA', 'Tesla'],
    ['AMZN', 'Amazon'], ['GOOGL', 'Alphabet'], ['META', 'Meta Platforms'],
    ['SPOT', 'Spotify'], ['NFLX', 'Netflix'],
  ];
  const SOURCES = ['Polymarket', 'Kalshi', 'Hyperliquid', 'Backpack', 'Binance', 'Yahoo Finance', 'Pinechart', 'THELMA'];
  const TOPICS = ['pricing', 'guidance', 'earnings', 'funding', 'liquidity', 'volatility', 'open interest', 'margins', 'margin', 'revenue', 'outlook', 'capex', 'subscribers', 'churn', 'EBITDA', 'EPS'];
  const escapePattern = text => text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const starterEntries = [
    ...ASSETS.flatMap(([id, name]) => [
      { id, label: id, kind: 'asset', pattern: new RegExp(`\\$?${id}`, 'gu') },
      { id, label: name, kind: 'asset', pattern: new RegExp(escapePattern(name), 'giu') },
    ]),
    ...SOURCES.map(name => ({ id: name.toLowerCase().replaceAll(' ', '_'), label: name, kind: 'source', pattern: new RegExp(escapePattern(name), 'giu') })),
    ...TOPICS.map(name => ({ id: name, label: name, kind: 'topic', pattern: new RegExp(escapePattern(name), 'giu') })),
  ];
  let entries = starterEntries;
  function configureCatalog(catalog) {
    const sources = (catalog.items || []).filter(item => item.kind === 'source');
    const dynamic = sources.flatMap(item => [item.label, item.id.replaceAll('-', ' '), ...(item.aliases || [])]
      .filter(alias => typeof alias === 'string' && alias.length >= 3 && !alias.includes('.') && !alias.includes('/'))
      .map(alias => ({ id: item.id, label: item.label, kind: 'source', reference: item.reference,
        item, pattern: new RegExp(escapePattern(alias), 'giu') })));
    // Starter company spellings provide branding; registered sources replace source aliases as available.
    entries = [...dynamic, ...starterEntries.filter(entry => entry.kind !== 'source' || !dynamic.some(candidate => candidate.pattern.test(entry.label)))];
  }
  const word = char => /[\p{L}\p{N}_$]/u.test(char || '');

  function tokenize(text, dismissed = []) {
    const matches = [];
    for (const entry of entries) {
      entry.pattern.lastIndex = 0;
      for (const match of text.matchAll(entry.pattern)) {
        const start = match.index, end = start + match[0].length;
        if (word(text[start - 1]) || word(text[end])) continue;
        if (dismissed.some(item => item.start === start && item.end === end && item.text === match[0])) continue;
        matches.push({ id: entry.id, kind: entry.kind, label: entry.label, text: match[0], start, end,
          ...(entry.reference ? { reference: entry.reference, item: entry.item } : {}) });
      }
    }
    // A cashtag is an explicit instrument request, so it is not limited to the branding examples.
    for (const match of text.matchAll(/\$((?:[A-Za-z0-9_]+:)?[A-Za-z0-9^][A-Za-z0-9.=^_-]{0,31})/g)) {
      const id = match[1].includes(':') ? match[1] : match[1].toUpperCase(), start = match.index, end = start + match[0].length;
      if (word(text[start - 1]) || word(text[end])) continue;
      if (dismissed.some(item => item.start === start && item.end === end && item.text === match[0])) continue;
      matches.push({ id, kind: 'asset', label: id, text: match[0], start, end, reference: { kind: 'instrument', id } });
    }
    matches.sort((a, b) => a.start - b.start || b.end - a.end);
    const tokens = [];
    for (const match of matches) if (!tokens.length || match.start >= tokens.at(-1).end) tokens.push(match);
    return tokens;
  }

  function commandsFrom(playbooks, items = []) {
    const commands = [], seen = new Set();
    for (const book of playbooks) {
      commands.push({ id: book.id, title: book.title, detail: book.description.split('Use when')[0].trim(), text: `Use the ${book.title} playbook: ` });
      for (const command of book.commands || []) {
        const id = command.name.replace(/[^a-z0-9]+/gi, '-').replace(/^-|-$/g, '').toLowerCase();
        if (!id || seen.has(id)) continue;
        seen.add(id);
        commands.push({ id, title: command.name, detail: command.description, text: `${command.name} ` });
      }
    }
    for (const item of items.filter(item => item.kind === 'tool' || item.kind === 'source')) {
      commands.push({ id: item.kind === 'tool' ? item.id : `source-${item.id}`, title: item.label, detail: item.description,
        text: item.kind === 'tool' ? `Use ${item.id}` : item.label, reference: item.reference, item });
    }
    return commands;
  }

  scope.researchTokenComposer = { tokenize, commandsFrom, configureCatalog, assets: ASSETS };
})(globalThis);
