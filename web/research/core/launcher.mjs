// Launcher search (2026-11-08): one search over what the desk can do and what it holds (tools by name and purpose,
// playbooks, saved cards and dashboards, stored series, watches, ideas, hypotheses and pins), for the ⌘K launcher in
// the chat and for the model. Each hit says what selecting it does.
const words = text => String(text ?? '').toLowerCase().split(/[^a-z0-9]+/).filter(Boolean);

export function score(query, ...fields) {
  const q = words(query);
  if (!q.length) return 0;
  const hay = fields.map(f => words(f)), all = hay.flat();
  let s = 0;
  for (const w of q) {
    if (hay[0]?.some(t => t === w)) s += 5; else if (hay[0]?.some(t => t.startsWith(w))) s += 3;
    else if (all.some(t => t === w)) s += 2; else if (all.some(t => t.startsWith(w))) s += 1; else return 0;
  }
  return s;
}

export function createLauncher({ tools, collections = () => [] }) {
  function search({ query = '', limit = 12 } = {}) {
    const items = [
      ...tools().map(t => ({ type: 'tool', id: t.name, title: t.name.replace(/_/g, ' '), detail: String(t.description || '').split(/(?<=\.)\s/)[0].slice(0, 160), action: { ask: `Use ${t.name}: ` } })),
      ...collections(),
    ];
    const hits = items.map(i => ({ ...i, score: score(query, i.title, i.detail, i.id, i.type) })).filter(i => i.score > 0).sort((a, b) => b.score - a.score || (a.type === 'tool') - (b.type === 'tool') || a.title.localeCompare(b.title));
    return { kind: 'launcher', query, results: hits.slice(0, Math.min(Math.max(limit, 1), 40)).map(({ score: _s, ...i }) => i), total: hits.length };
  }
  const toolDefs = () => [{ name: 'launcher_search', description: 'Search what the desk can do and holds: tools, playbooks, cards and dashboards, stored series, watches, ideas, hypotheses and pins, by words.', inputSchema: { type: 'object', properties: { query: { type: 'string', maxLength: 80 }, limit: { type: 'integer', minimum: 1, maximum: 40 } }, required: ['query'], additionalProperties: false }, handler: search }];
  return { search, tools: toolDefs };
}
