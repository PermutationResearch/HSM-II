import { createYahooChart } from '../../research/sources/yahoo-chart/yahoo-chart.mjs';
import { score } from '../../research/core/launcher.mjs';

const INSTRUMENT = /^(?:[A-Za-z0-9_]+:)?[A-Za-z0-9^][A-Za-z0-9.=^_-]{0,31}$/;
export function instrumentReference(id) {
  if (typeof id !== 'string' || !INSTRUMENT.test(id)) throw Error('Choose a valid instrument identifier');
  id = id.includes(':') ? id : id.toUpperCase();
  return { item: { kind: 'instrument', id, label: id, description: 'Exact instrument identifier; source availability is checked when read.',
    reference: { kind: 'instrument', id }, read_only: true }, action: null };
}

export function createComposerDiscovery({ catalog, tools, evidenceStore, searchCompanies = createYahooChart().search,
  resources = () => [], now = () => Date.now() }) {
  const cache = new Map();
  function keep(payload, args) {
    const id = evidenceStore.put({ tool: 'composer_market', args, payload });
    if (!id) return null;
    return { kind: 'market', id, label: payload.title, description: [payload.venue, payload.outcome, payload.ticker || payload.token_id].filter(Boolean).join(' · '),
      source: [{ id: payload.venue, label: payload.venue }], reference: { kind: 'evidence', id }, read_only: true };
  }
  async function live(scope, query) {
    const key = `${scope}:${query.toLowerCase()}`, saved = cache.get(key);
    if (saved && now() - saved.at < 60_000) return saved.reply;
    const pending = (async () => {
      if (scope === 'company') {
        const result = await searchCompanies({ query, limit: 10 });
        return { results: result.instruments.map(instrument => ({ kind: 'instrument', id: instrument.symbol, label: instrument.name,
          description: [instrument.symbol, instrument.exchange, instrument.instrument_type].filter(Boolean).join(' · '),
          source: [{ id: 'yahoo-chart', label: result.source }], reference: { kind: 'instrument', id: instrument.symbol }, read_only: true })), total: result.instruments.length };
      }
      const name = scope === 'polymarket' ? 'search_polymarket' : 'search_kalshi';
      const tool = tools().find(tool => tool.name === name && tool.annotations?.readOnlyHint === true);
      if (!tool) throw Error(`${scope} search is unavailable`);
      const args = { query, limit: 3 }, payload = await tool.handler(args);
      const origin = evidenceStore.put({ tool: name, args, payload });
      if (!origin) throw Error('Search evidence could not be retained');
      const rows = [];
      for (const event of payload.events || []) for (const market of event.markets || []) {
        if (scope === 'polymarket') for (const outcome of market.outcomes || []) {
          if (!outcome.token_id) continue;
          rows.push({ venue: scope, title: market.question || event.title, event: event.title, outcome: outcome.label,
            token_id: String(outcome.token_id), price: outcome.price ?? null, price_unit: 'USD per outcome share', rules: market.resolution_rules || null });
        } else if (market.ticker) rows.push({ venue: scope, title: market.title || event.title, event: event.title,
          ticker: market.ticker, price: market.midpoint ?? market.last_price ?? null, price_unit: 'USD per $1 contract', rules: market.rules || null });
      }
      return { results: rows.slice(0, 20).map(row => keep({ kind: 'market_reference', ...row,
        source: payload.source || scope, observed_at: payload.observed_at, origin_evidence_id: origin }, { venue: scope, token_id: row.token_id, ticker: row.ticker })).filter(Boolean), total: rows.length };
    })();
    cache.set(key, { at: now(), reply: pending });
    try { return await pending; } catch (error) { cache.delete(key); throw error; }
  }
  async function search(rawQuery, { threadId } = {}) {
    const text = String(rawQuery || '').trim().slice(0, 120), prefix = /^(company|companies|ticker|polymarket|kalshi|saved|sources?)\s*:\s*(.*)$/i.exec(text);
    const scope = prefix ? prefix[1].toLowerCase().replace(/^(companies|ticker)$/, 'company').replace(/^sources$/, 'source') : 'local';
    const query = prefix ? prefix[2].trim() : text;
    const local = await catalog.search(query, { limit: 30 });
    let results = local.results;
    if (scope === 'saved') results = results.filter(item => !['tool', 'source', 'playbook', 'command'].includes(item.kind));
    if (scope === 'source') results = (catalog.catalog?.().items || results).filter(item => item.kind === 'source' && (!query || score(query, item.label, item.id, ...(item.aliases || [])) > 0));
    const matches = resources(threadId).filter(item => !query || `${item.title} ${item.id} ${item.detail}`.toLowerCase().includes(query.toLowerCase()));
    results = [...matches.map(item => ({ kind: item.type, id: item.id, label: item.title, description: item.detail,
      reference: { kind: item.type, id: item.id }, read_only: true })), ...results];
    let total = (['source', 'saved'].includes(scope) ? results.length : local.total + matches.length), partial = [];
    const remote = ['company', 'polymarket', 'kalshi'].includes(scope) ? scope : scope === 'local' && query.length >= 2 && results.length === 0 ? 'company' : null;
    if (remote && query.length >= 2) {
      try { const found = await live(remote, query); results = [...found.results, ...results]; total += found.total; }
      catch (error) { partial.push({ source: remote, reason: String(error.message).slice(0, 160) }); }
    }
    if (/^\$[A-Za-z0-9^][A-Za-z0-9.=_^-]{0,31}$/.test(query) || /^[A-Z][A-Z0-9.=_^-]{1,14}$/.test(query)) {
      const reference = instrumentReference(query.replace(/^\$/, '')).item;
      if (!results.some(item => item.kind === 'instrument' && item.id === reference.id)) { results.push(reference); total++; }
    }
    const unique = [...new Map(results.map(item => [`${item.kind}:${item.id}`, item])).values()];
    return { query: text, results: unique.slice(0, 30), total, has_more: total > 30, partial, coverage: local.coverage,
      help: 'Search names or saved objects. Use company:, polymarket:, kalshi:, saved: or source: to choose a directory.' };
  }
  async function resolve(reference, threadId) {
    if (reference.kind === 'instrument') return instrumentReference(reference.id);
    if (['document', 'context-file'].includes(reference.kind)) {
      const row = resources(threadId).find(item => item.type === reference.kind && item.id === reference.id);
      if (!row) throw Error('This reference is not in the current conversation');
      return { item: { kind: row.type, id: row.id, label: row.title, description: row.detail,
        reference: { kind: row.type, id: row.id }, read_only: true }, action: { resource: row.id } };
    }
    return catalog.resolve(reference);
  }
  return { search, resolve };
}
