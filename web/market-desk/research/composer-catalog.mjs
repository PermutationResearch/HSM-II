// The composer projects existing registries and the local launcher. It does not
// execute any of the tools it describes, including read-only data-source tools.
import { score } from '../../research/core/launcher.mjs';

// These are the named collection types emitted by desk-extensions' launcher.
// New launcher types are included automatically when they appear in a search.
const COLLECTION_KINDS = ['dashboard', 'card', 'series', 'watch', 'idea', 'hypothesis', 'pin'];
const values = input => typeof input === 'function' ? input() : input || [];
const copy = value => value === undefined ? undefined : JSON.parse(JSON.stringify(value));
const key = item => `${item.kind}\0${item.id}`;
const limitOf = value => Math.min(40, Math.max(1, Number.isFinite(value) ? Math.floor(value) : 12));
const count = entries => ({ count: entries.length, status: 'complete' });
const canonicalKind = kind => ['tool', 'source', 'playbook', 'command'].includes(kind);
const previewDescription = readOnly => readOnly
  ? 'Review the inputs and request this capability in Research.'
  : 'No automatic preview. Research handles this capability after you send it.';

export function createComposerCatalog({ tools = () => [], sources = [], playbooks = () => [], search: launcherSearch, collections } = {}) {
  function base() {
    const toolList = values(tools), sourceList = values(sources), bookList = values(playbooks);
    const entries = new Map(), toolMetadata = new Map();
    const add = (item, action) => { if (!entries.has(key(item))) entries.set(key(item), { item, action }); };
    const sourceFor = name => sourceList.filter(source => [...(source.tools || []).map(tool => typeof tool === 'string' ? tool : tool.name), ...(source.feeds || [])].includes(name))
      .map(source => ({ id: source.id, label: source.title || source.id }));

    for (const tool of toolList) {
      if (typeof tool.name !== 'string' || !tool.name || toolMetadata.has(tool.name)) continue;
      toolMetadata.set(tool.name, tool);
      const readOnly = tool.annotations?.readOnlyHint === true;
      const item = { kind: 'tool', id: tool.name, label: tool.name.replaceAll('_', ' '), description: String(tool.description || ''),
        reference: { kind: 'tool', id: tool.name }, read_only: readOnly, preview_only: !readOnly,
        action_description: previewDescription(readOnly) };
      if (tool.inputSchema !== undefined) item.schema = copy(tool.inputSchema);
      const linked = sourceFor(tool.name);
      if (linked.length) item.source = linked;
      add(item, copy(tool.action || { tool: tool.name }));
    }
    for (const source of sourceList) {
      if (!source.id) continue;
      const id = String(source.id), names = [...(source.tools || []).map(tool => typeof tool === 'string' ? tool : tool.name), ...(source.feeds || [])].filter(Boolean);
      let hostname = '';
      try { hostname = new URL(source.provider).hostname; } catch { /* Some manifests name a provider without a URL. */ }
      const aliases = [...new Set([id, source.title, hostname, id.replaceAll('-', ' ')].filter(Boolean))];
      const groups = [...new Set([...(source.tools || []).flatMap(tool => typeof tool === 'object' && tool.group ? [tool.group] : []),
        ...names.flatMap(name => { const tool = toolMetadata.get(name); return [...(tool?.groups || []), ...(tool?.group ? [tool.group] : [])]; })])];
      add({ kind: 'source', id, label: source.title || id,
        description: [source.description, names.length ? `Used by ${[...new Set(names)].join(', ')}.` : 'Registered Research data source.', source.limits, source.terms].filter(Boolean).join(' '),
        capabilities: [...new Set(names)].map(name => ({ id: name, label: name.replaceAll('_', ' ').replace(/^(get|read) /, '') })),
        source: [{ id, label: source.title || id }], aliases, groups, reference: { kind: 'source', id }, read_only: true, preview_only: false,
        action_description: 'Use this source as context for a Research request.' }, null);
    }
    for (const book of bookList) {
      if (!book.id) continue;
      const id = String(book.id), title = book.title || id;
      const action = { tool: 'load_playbook', args: { id } };
      add({ kind: 'playbook', id, label: title, description: String(book.description || ''), reference: { kind: 'playbook', id },
        read_only: true, preview_only: false, action_description: 'Review this playbook before requesting it in Research.' }, action);
      for (const command of book.commands || []) {
        const name = typeof command === 'string' ? command : command.name;
        if (!name) continue;
        const commandId = `${id}:${name}`;
        add({ kind: 'command', id: commandId, label: `${title}: ${name}`, description: typeof command === 'string' ? '' : String(command.description || ''),
          reference: { kind: 'command', id: commandId }, read_only: true, preview_only: false,
          action_description: 'Review the playbook command before requesting it in Research.' }, action);
      }
    }
    const supplied = values(collections), collectionList = Array.isArray(supplied) ? supplied : supplied.items || [];
    const current = { entries, toolMetadata, collectionCoverage: Array.isArray(supplied) ? null : copy(supplied.coverage) };
    for (const raw of collectionList) {
      const entry = collectionEntry(raw, current, true);
      if (entry) add(entry.item, entry.action);
    }
    return current;
  }

  function coverage(entries, collectionSearch = null, collectionCoverage = null) {
    const all = [...entries.values()].map(entry => entry.item);
    const local = all.filter(item => !canonicalKind(item.kind));
    const listed = collectionSearch?.items || local;
    const counted = Boolean(collectionSearch?.status === 'available' || collections);
    const unavailable = collectionSearch?.status === 'unavailable' && !collections;
    const kinds = [...new Set([...COLLECTION_KINDS, ...listed.map(item => item.kind)])];
    return { tools: count(all.filter(item => item.kind === 'tool')), sources: count(all.filter(item => item.kind === 'source')),
      playbooks: count(all.filter(item => item.kind === 'playbook')), commands: count(all.filter(item => item.kind === 'command')),
      collections: { count: counted ? listed.length : null, total: null, complete: false,
        status: unavailable ? 'unavailable' : counted ? 'partial' : typeof launcherSearch === 'function' ? 'search_only' : 'unavailable',
        scope: collectionSearch ? 'search_candidates' : 'loaded_local_metadata',
        types: kinds.map(kind => ({ kind, count: counted ? listed.filter(item => item.kind === kind).length : null,
          status: unavailable ? 'unavailable' : !counted ? 'not_enumerated' : listed.some(item => item.kind === kind) ? collectionSearch ? 'search_matches' : 'local_items' : collectionSearch ? 'not_returned' : 'not_enumerated', complete: false })),
        ...(collectionCoverage ? { listings: collectionCoverage } : {}) },
      ...(collectionSearch ? { launcher: { status: collectionSearch.status, total: collectionSearch.total,
        returned: collectionSearch.returned, truncated: collectionSearch.total === null ? null : collectionSearch.total > collectionSearch.returned } } : {}) };
  }

  function catalog() {
    const current = base();
    return { items: [...current.entries.values()].map(entry => entry.item), coverage: coverage(current.entries, null, current.collectionCoverage) };
  }

  function collectionEntry(raw, current, supplied = false) {
    if (!raw || typeof raw.type !== 'string' || raw.id === undefined || raw.id === null) return null;
    const kind = raw.type, id = String(raw.id), canonical = current.entries.get(key({ kind, id }));
    if (canonical) return canonical;
    // The launcher cannot introduce a tool/source/playbook absent from the live registry.
    if (canonicalKind(kind)) return null;
    const action = copy(raw.action ?? null);
    const readOnly = supplied && raw.read_only === true || (action?.tool ? current.toolMetadata.get(action.tool)?.annotations?.readOnlyHint === true : Boolean(action?.card_id));
    const item = { kind, id, label: String(raw.title || id), description: String(raw.detail || ''),
      reference: { kind, id }, read_only: readOnly, preview_only: !readOnly, action_description: previewDescription(readOnly) };
    if (supplied && raw.schema !== undefined) item.schema = copy(raw.schema);
    return { item, action };
  }

  async function launcher(query, current) {
    if (typeof launcherSearch !== 'function') return { entries: [], status: 'unavailable', total: null, returned: 0 };
    try {
      const reply = await launcherSearch({ query, limit: 40 });
      const results = Array.isArray(reply?.results) ? reply.results : [];
      return { entries: results.map(raw => collectionEntry(raw, current)).filter(Boolean), status: 'available',
        total: Number.isFinite(reply?.total) ? reply.total : null, returned: results.length };
    } catch { return { entries: [], status: 'unavailable', total: null, returned: 0 }; }
  }

  async function search(query = '', { limit = 12 } = {}) {
    const text = String(query).trim().slice(0, 80), current = base(), local = await launcher(text, current);
    const entries = new Map(current.entries);
    for (const entry of local.entries) if (!entries.has(key(entry.item))) entries.set(key(entry.item), entry);
    const rank = item => text ? score(text, item.label, item.description, item.id, item.kind, ...(item.aliases || []), ...(item.groups || []), ...(item.source || []).map(source => source.label)) : 1;
    const scored = [...entries.values()].map(entry => ({ entry, score: rank(entry.item) }))
      .filter(entry => entry.score > 0).sort((a, b) => b.score - a.score || a.entry.item.label.localeCompare(b.entry.item.label));
    const localItems = [...entries.values()].map(entry => entry.item).filter(item => !canonicalKind(item.kind) && rank(item) > 0);
    return { query: text, results: scored.slice(0, limitOf(limit)).map(result => result.entry.item), total: scored.length,
      coverage: coverage(current.entries, { ...local, items: localItems }, current.collectionCoverage) };
  }

  async function resolve(reference) {
    if (!reference || typeof reference.kind !== 'string' || !['string', 'number'].includes(typeof reference.id)) throw Error('Choose a current Research reference');
    const wanted = { kind: reference.kind, id: String(reference.id) }, current = base();
    let found = current.entries.get(key(wanted));
    if (!found && !canonicalKind(wanted.kind)) {
      const local = await launcher(wanted.id, current);
      found = local.entries.find(entry => key(entry.item) === key(wanted));
    }
    if (!found) throw Error('Research reference is no longer available');
    // Only resolve exposes the original action, to the host preview layer. HTTP
    // catalog/search handlers must return item metadata, never this private result.
    return { item: found.item, action: copy(found.action) };
  }

  return { catalog, search, resolve };
}
