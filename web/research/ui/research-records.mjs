// Shared, DOM-free retained-result presentation for the composer and sent answers.
const object = value => value !== null && typeof value === 'object' && !Array.isArray(value);
const scalar = value => value === null || ['string', 'number', 'boolean'].includes(typeof value);
const label = value => String(value).replace(/\[\d+\]/g, '').replaceAll('[]', '').split(/[._/]/).filter(Boolean)
  .map(word => word.replace(/([a-z])([A-Z])/g, '$1 $2')).join(' ').replace(/^\w/, first => first.toUpperCase());
const type = (value, key = '') => {
  const leaf = key.split('.').at(-1);
  if (/^(at|time|timestamp|date|.*_at|start_time|end_time|entry_time|exit_time|signal_time)$/.test(leaf)) {
    if (typeof value === 'number' && value >= 100000000 && value < 100000000000) return 'timestamp';
    if (typeof value === 'string' && /^\d{4}-\d{2}-\d{2}(?:T|$)/.test(value) && Number.isFinite(Date.parse(value))) return 'date';
  }
  return value === null ? 'null' : typeof value;
};
const ownTitle = value => object(value) ? [value.title, value.question, value.name, value.symbol, value.label].find(item => typeof item === 'string' && item) : null;
const safeUrl = value => typeof value === 'string' && /^(https?:\/\/|\/(?!\/))/.test(value) ? value : undefined;
const internal = key => /^(kind|schema|evidence_id|origin_evidence_id|source_content_sha256|model_context_truncated|retrieval|full_size|tool)$/.test(key);
const rank = key => /(^|\.)(name|title|question|symbol|asset|label|status|state)$/.test(key) ? 0
  : /(^|\.)(id|.*_id|address|tx|hash|.*_hash)$/.test(key) ? 3 : internal(key.split('.').at(-1)) ? 4 : 1;
function decoded(input, key) {
  if (typeof input !== 'string' || !/^(spec|request|result|payload|config|definition|selection|arguments)$/.test(key) || !/^[\[{]/.test(input.trim())) return input;
  try { const result = JSON.parse(input); return object(result) || Array.isArray(result) ? result : input; } catch { return input; }
}

/** Finite table/record/document projections; no JSON-stringified fallback cells. */
export function projectRecords(payload, { title = 'Research result', maxTables = 16, maxRows = 100, maxColumns = 18,
  maxFields = 30, maxDepth = 8, maxChars = 800 } = {}) {
  const groups = new Map(), fields = [], limited = [], root = object(payload) ? payload : null;
  let fieldCount = 0, clippedChars = 0, internalFields = 0;
  function value(input) {
    if (typeof input !== 'string' || input.length <= maxChars) return input;
    clippedChars += input.length - maxChars;
    return `${input.slice(0, maxChars)}…`;
  }
  function flatten(input, prefix = '', depth = 0, output = {}) {
    input = decoded(input, prefix.split('.').at(-1));
    if (scalar(input)) { output[prefix || 'value'] = value(input); return output; }
    if (Array.isArray(input)) {
      if (input.every(scalar)) input.forEach((cell, index) => { output[prefix ? `${prefix}.${index}` : String(index)] = value(cell); });
      return output;
    }
    if (!object(input) || depth >= maxDepth) return output;
    for (const [key, child] of Object.entries(input)) if (!Array.isArray(child)) flatten(child, prefix ? `${prefix}.${key}` : key, depth + 1, output);
    return output;
  }
  function visit(input, path = '', depth = 0, inArray = false, context = null) {
    input = decoded(input, path.split('.').at(-1));
    if (depth > maxDepth) { limited.push(path); return; }
    if (scalar(input)) {
      if (!inArray) {
        const key = path.split('.').at(-1);
        if (internal(key) || ['source', 'observed_at', 'text', 'body', 'excerpt'].includes(path)) { internalFields++; return; }
        fieldCount++;
        fields.push({ id: path || 'value', label: label(path || 'value'), value: value(input), type: type(input, path) });
      }
      return;
    }
    if (Array.isArray(input)) {
      const pattern = path.replace(/\[\d+\]/g, '[]') || '$';
      let group = groups.get(pattern);
      if (!group) {
        group = { id: pattern, title: label(pattern === '$' ? 'Records' : pattern), path: pattern, rows: [], keys: new Map(), total_rows: 0 };
        groups.set(pattern, group);
      }
      group.total_rows += input.length;
      input.forEach((row, index) => {
        const flat = flatten(row);
        if (context) flat._context = context;
        for (const [key, cell] of Object.entries(flat)) if (!group.keys.has(key)) group.keys.set(key, type(cell, key));
        if (group.rows.length < maxRows) group.rows.push({ ...flat, _path: `${path}[${index}]` });
        if (object(row) || (Array.isArray(row) && !row.every(scalar))) visit(row, `${path}[${index}]`, depth + 1, true, ownTitle(row) || context);
      });
      return;
    }
    if (!object(input)) return;
    for (const [key, child] of Object.entries(input)) visit(child, path ? `${path}.${key}` : key, depth + 1, inArray, ownTitle(input) || context);
  }
  visit(payload);
  const allTables = [...groups.values()];
  const primary = table => /^(\$|rows|history|records|events|reports|trades|data)$/.test(table.path.split('.').at(-1));
  const datasets = allTables.filter(table => !/^(flags|notes|warnings|assumptions|tags|aliases|capabilities)$/.test(table.path.split('.').at(-1)));
  const emptyRecords = allTables.some(primary) && datasets.every(table => table.total_rows === 0);
  const tables = allTables.slice(0, maxTables).map(group => {
    const keys = [...group.keys.keys()].sort((a, b) => rank(a) - rank(b)).slice(0, maxColumns);
    if (!keys.length && group.rows.length) keys.push('_path');
    return { id: group.id, title: group.title, path: group.path,
      columns: keys.map(key => ({ key, label: key === '_context' ? 'Context' : key === '_path' ? 'Record path' : /^\d+$/.test(key) ? `Column ${Number(key) + 1}` : label(key), type: group.keys.get(key) || 'string' })),
      rows: group.rows.map(row => Object.fromEntries(keys.map(key => [key, row[key] ?? null]))),
      coverage: { total_rows: group.total_rows, shown_rows: group.rows.length, omitted_rows: Math.max(0, group.total_rows - group.rows.length),
        total_columns: group.keys.size, shown_columns: keys.length, omitted_columns: Math.max(0, group.keys.size - keys.length) } };
  });
  let document;
  if (root) {
    const sections = (Array.isArray(root.sections) ? root.sections : []).filter(section => object(section) && typeof (section.text ?? section.body) === 'string')
      .slice(0, 8).map((section, index) => ({ title: section.title || section.heading || `Section ${index + 1}`, text: String(section.text ?? section.body).slice(0, 1200) }));
    const body = [root.text, root.excerpt, root.body].find(item => typeof item === 'string' && item);
    if (body || sections.length || /document|pdf|image/i.test(String(root.kind || ''))) document = {
      title: ownTitle(root) || title, ...(body ? { excerpt: body.slice(0, 1200) } : {}), ...(sections.length ? { sections } : {}),
      ...(Number.isInteger(root.page_count) ? { page_count: root.page_count } : {}),
      ...(safeUrl(root.url || root.download_url) ? { url: safeUrl(root.url || root.download_url) } : {}),
      coverage: { total_chars: (body?.length || 0) + (Array.isArray(root.sections) ? root.sections.reduce((sum, section) => sum + (typeof (section?.text ?? section?.body) === 'string' ? String(section.text ?? section.body).length : 0), 0) : 0),
        shown_chars: (body ? Math.min(1200, body.length) : 0) + sections.reduce((sum, section) => sum + section.text.length, 0),
        total_sections: Array.isArray(root.sections) ? root.sections.length : 0, shown_sections: sections.length },
    };
  }
  const state = root && [root.status, root.state].find(item => typeof item === 'string');
  const status = root?.error ? { label: 'Result unavailable', state: 'error', detail: typeof root.error === 'string' ? root.error.slice(0, maxChars) : 'The retained result reports an error.' }
    : state ? { label: label(state), state, ...(typeof root.message === 'string' ? { detail: root.message.slice(0, maxChars) } : {}) } : undefined;
  const shownFields = fields.sort((a, b) => rank(a.id) - rank(b.id)).slice(0, maxFields);
  const mode = tables.some(table => table.coverage.total_rows) ? 'table' : shownFields.length || document || status ? 'record' : 'empty';
  return { kind: 'records', title: ownTitle(root) || title, fields: shownFields, tables, ...(document ? { document } : {}), ...(status ? { status } : {}),
    coverage: { mode, empty_records: emptyRecords, datasets_found: groups.size, datasets_shown: tables.length, datasets_omitted: Math.max(0, groups.size - tables.length),
      omitted_dataset_paths: allTables.slice(maxTables).map(table => table.path), fields_found: fieldCount, fields_shown: shownFields.length,
      fields_omitted: Math.max(0, fieldCount - shownFields.length), internal_fields_omitted: internalFields,
      depth_limited: limited.length > 0, depth_limited_paths: limited.slice(0, 24), clipped_chars: clippedChars } };
}
