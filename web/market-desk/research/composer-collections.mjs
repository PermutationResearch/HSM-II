// Local saved objects supplement the launcher. Listing/getting never grades, refreshes or schedules them.
const words = name => name.replace(/([a-z])([A-Z])/g, '$1 $2').toLowerCase();
const key = (kind, id) => `${kind}:${id}`;

export function createComposerCollections({ jobs, desk, cards, tools = () => [] }) {
  function snapshot() {
    const items = [], records = new Map(), listings = [];
    function add(kind, rows, listing, cap = null) {
      listings.push({ kind, returned: rows.length, status: cap && rows.length >= cap ? 'possibly_truncated' : 'available', cap });
      for (const row of rows) {
        const id = String(row.id ?? row.series_id ?? row.name ?? '');
        if (!id) continue;
        const title = row.name || row.title || row.question || row.statement || row.label || row.symbol || id;
        items.push({ type: kind, id, title: String(title), detail: [row.product, row.status, row.source, listing].filter(Boolean).join(' · '),
          read_only: true, action: { collection: 'local', kind, id } });
        records.set(key(kind, id), row);
      }
    }
    // Public list/get experiment pairs automatically cover newly added saved experiment families.
    for (const name of Object.keys(jobs).filter(name => /^list\w*Experiments$/.test(name))) {
      const kind = words(name.slice(4, -1)).replaceAll(' ', '-');
      add(kind, jobs[name](), name, 50);
    }
    add('comparison', jobs.listComparisons(), 'Saved research comparisons', 50);
    add('scenario', jobs.listScenarios(), 'Saved scenarios', 30);
    add('research-signal', jobs.list(), 'Saved research signals');
    add('polymarket-watch', jobs.listPolymarketWatches(), 'Saved Polymarket watches', 100);
    const products = tools().find(tool => tool.name === 'get_workspace_signal')?.inputSchema?.properties?.product?.enum || [];
    for (const product of products) add(`rule-${product}`, jobs.listWorkspace(product, { includeRetired: true }), `Saved ${product} rules`);
    add('series', desk.series.status().series.map(row => ({ ...row, id: row.series_id })), 'Stored series');
    add('watch', desk.watches.listWatches().watches, 'Saved watches');
    add('idea', desk.ideas.openIdeas(), 'Saved ideas');
    add('hypothesis', desk.research.list().hypotheses, 'Saved hypotheses');
    add('pin', desk.memory.listPins().pins, 'Pinned evidence');
    const allCards = cards.list({});
    add('card', allCards.cards, 'Saved cards'); add('dashboard', allCards.dashboards, 'Saved dashboards');
    return { items, records, coverage: listings };
  }
  function collections() { const { items, coverage } = snapshot(); return { items, coverage }; }
  async function readStored({ item, action }) {
    const record = snapshot().records.get(key(item.kind, item.id));
    if (!record) return null;
    if (item.kind === 'series') return desk.series.load({ series_id: item.id });
    if (item.kind.endsWith('-experiment')) {
      const getter = `get${item.kind.split('-').map(part => part[0].toUpperCase() + part.slice(1)).join('')}`;
      if (typeof jobs[getter] === 'function') return jobs[getter](item.id);
    }
    if (item.kind === 'comparison') return jobs.getComparison(item.id);
    // A stored spec is context; rendering a card would refresh external sources.
    return { kind: item.kind, ...record, note: 'Saved local record; no fresh source read, grading or mutation was performed.' };
  }
  return { collections, readStored };
}
