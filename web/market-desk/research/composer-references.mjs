// Selected composer objects are context, never authorization to execute their actions.
import { isDeepStrictEqual } from 'node:util';
import { validateArguments } from '../../research/core/mcp-rpc.mjs';
import { SHAPE_BUDGET, shapeForModel } from '../../research/core/output-shape.mjs';
import { composerVisual } from './composer-visual.mjs';

const STORED_TOOL = 'composer_reference';
const object = value => value !== null && typeof value === 'object' && !Array.isArray(value);
const clip = (value, length = 240) => typeof value === 'string' ? value.slice(0, length) : value;
const scalar = value => value === null || ['string', 'number', 'boolean'].includes(typeof value);
const canonicalRef = item => ({ kind: item.kind, id: item.id });
const sameRef = (left, right) => left?.kind === right?.kind && left?.id === right?.id;
// A read-only label is not enough to run a tool from a preview. research-mcp's markReads labels
// every manifest tool a read, including watch_feed, whose action=start opens a live websocket.
// A tool that requires an `action` does several things by argument, so it is never a preview
// read: the same rule instant-lookup applies to the launcher.
const takesAction = tool => (tool?.inputSchema?.required ?? []).includes('action');

/** Validate the existing tool-schema subset recursively, including nested object fields. */
export function validateComposerArguments(schema = {}, args = {}) {
  function check(rule, value, path) {
    if (rule.anyOf && !rule.anyOf.some(branch => !check(branch, value, path))) return `${path} must match an allowed shape`;
    if (rule.oneOf && rule.oneOf.filter(branch => !check(branch, value, path)).length !== 1) return `${path} must match exactly one allowed shape`;
    for (const branch of rule.allOf || []) { const error = check(branch, value, path); if (error) return error; }
    if (rule.enum && !rule.enum.some(choice => isDeepStrictEqual(choice, value))) return `${path} must be one of the allowed values`;
    if (Array.isArray(rule.type)) {
      if (!rule.type.some(type => !check({ ...rule, type, enum: undefined, anyOf: undefined, oneOf: undefined, allOf: undefined }, value, path))) return `${path} has an invalid type`;
      return null;
    }
    if (rule.type === 'null') return value === null ? null : `${path} must be null`;
    if (rule.type === 'object' || rule.properties) {
      if (!object(value)) return `${path} must be an object`;
      const flat = validateArguments({ ...rule, required: [] }, value);
      if (flat) return `${path}: ${flat}`;
      for (const [name, child] of Object.entries(value)) {
        const property = rule.properties?.[name];
        const nested = property || (object(rule.additionalProperties) ? rule.additionalProperties : null);
        if (nested) { const error = check(nested, child, `${path}.${name}`); if (error) return error; }
      }
      return null;
    }
    if (rule.type === 'array') {
      const flat = validateArguments({ properties: { value: rule } }, { value });
      if (flat) return `${path}: ${flat}`;
      for (const [index, child] of value.entries()) { const error = check(rule.items || {}, child, `${path}[${index}]`); if (error) return error; }
      return null;
    }
    const flat = validateArguments({ properties: { value: rule } }, { value });
    if (flat) return `${path}: ${flat}`;
    if (typeof value === 'string' && rule.minLength !== undefined && value.length < rule.minLength) return `${path} is too short`;
    if (typeof value === 'number' && rule.exclusiveMinimum !== undefined && value <= rule.exclusiveMinimum) return `${path} must exceed ${rule.exclusiveMinimum}`;
    if (typeof value === 'number' && rule.exclusiveMaximum !== undefined && value >= rule.exclusiveMaximum) return `${path} must be below ${rule.exclusiveMaximum}`;
    return null;
  }
  if (!object(args)) return 'arguments must be an object';
  return check({ type: 'object', ...schema }, args, 'arguments');
}

function missingFields(schema = {}, args = {}, path = '') {
  const missing = (schema.required || []).filter(name => args[name] === undefined).map(name => `${path}${name}`);
  for (const [name, value] of Object.entries(args)) {
    const rule = schema.properties?.[name];
    if (rule && object(value)) missing.push(...missingFields(rule, value, `${path}${name}.`));
    if (rule?.type === 'array' && Array.isArray(value)) value.forEach((child, index) => {
      if (object(child)) missing.push(...missingFields(rule.items || {}, child, `${path}${name}[${index}].`));
    });
  }
  return missing;
}

function snapshot(record) {
  const shaped = shapeForModel(record.payload, { tool: record.tool, evidenceId: record.id });
  if (JSON.stringify(shaped).length <= SHAPE_BUDGET) return shaped;
  const keys = Object.keys(object(record.payload) ? record.payload : {});
  return { evidence_id: record.id, tool: record.tool, fields: keys.slice(0, 24),
    coverage: { fields: keys.length, shown: Math.min(keys.length, 24), excluded: Math.max(0, keys.length - 24) },
    retrieval: 'Use zoom_evidence with this evidence_id before using facts from this result.' };
}

function sourceText(source) {
  if (Array.isArray(source)) return source.map(item => item.label || item.id).filter(Boolean).join(', ');
  return typeof source === 'string' ? source : source?.label || source?.id || null;
}

export function createComposerReferences({ catalog, tools = () => [], readOnlyTools = () => [], evidenceStore,
  readStored = async () => null, now = () => Date.now() } = {}) {
  if (typeof catalog?.resolve !== 'function' || !evidenceStore?.get || !evidenceStore?.put) throw Error('A composer catalog and retained evidence store are required');
  const toolList = () => typeof tools === 'function' ? tools() : tools;
  const readNames = () => new Set(typeof readOnlyTools === 'function' ? readOnlyTools() : readOnlyTools);
  const isRead = tool => Boolean(tool) && !takesAction(tool) && (tool.annotations?.readOnlyHint === true || readNames().has(tool.name));

  async function resolve(reference) {
    if (!object(reference) || typeof reference.kind !== 'string' || typeof reference.id !== 'string' || !reference.id) throw Error('Choose a canonical research reference');
    if (reference.kind === 'evidence') {
      const record = evidenceStore.get(reference.id);
      const label = ['title', 'question', 'name', 'symbol'].map(key => record.payload?.[key]).find(value => typeof value === 'string' && value.trim());
      return { item: { kind: 'evidence', id: record.id, label: label?.trim() || `${record.tool} evidence`, description: 'Retained research evidence',
        source: record.tool, reference: { kind: 'evidence', id: record.id } }, action: null, record };
    }
    const resolved = await catalog.resolve({ kind: reference.kind, id: reference.id });
    if (!resolved?.item || !sameRef(resolved.item, reference)) throw Error('Research reference is no longer available');
    return resolved;
  }

  function details(resolved, supplied = {}) {
    const { item, action } = resolved;
    const name = item.kind === 'tool' ? item.id : action?.tool;
    const tool = name ? toolList().find(candidate => candidate.name === name) : null;
    const args = { ...(action?.args || {}), ...supplied };
    if (item.kind !== 'tool' && Object.keys(supplied).length && !isDeepStrictEqual(args, action?.args || {})) throw Error('Saved-reference arguments are fixed by its canonical identity');
    // The existing launcher describes stored series with get_series({series_id}),
    // although its live-read tool takes asset. The host reads that saved ID directly.
    const storedSeries = item.kind === 'series' && action?.tool === 'get_series' && action?.args?.series_id;
    const schema = storedSeries ? { type: 'object', properties: { series_id: { type: 'string', maxLength: 200 } }, required: ['series_id'], additionalProperties: false }
      : tool?.inputSchema || item.schema || { type: 'object', properties: {}, additionalProperties: false };
    const error = validateComposerArguments(schema, args);
    if (error) throw Error(error);
    const missing = missingFields(schema, args);
    const readOnly = isRead(tool);
    return { item, action, tool, args, schema, missing, readOnly };
  }

  function card(resolved, checked) {
    const { item } = resolved, source = sourceText(item.source);
    return { reference: canonicalRef(item), kind: item.kind, title: clip(item.label || item.id, 180),
      description: clip(item.description || '', 600), source, status: 'metadata', read_only: checked.readOnly,
      schema: checked.schema, required_fields: checked.schema.required || [], missing_fields: checked.missing,
      fields: [{ label: 'Type', value: item.kind }, { label: 'Identifier', value: item.id }, ...(source ? [{ label: 'Source', value: source }] : [])],
      observed_at: Math.floor(now() / 1000), missing: [] };
  }

  function attach(card, record, market = null) {
    const fields = object(record.payload) ? Object.entries(record.payload).filter(([, value]) => scalar(value)).slice(0, 16)
      .map(([label, value]) => ({ label, value: clip(value) })) : [];
    const visual = composerVisual(record, market ? { title: card.title, outcome: market.outcome } : {});
    return { ...card, status: 'available', evidence_id: record.id, snapshot: snapshot(record), ...(visual ? { visual } : {}),
      fields: [...card.fields, ...fields], observed_at: Number.isFinite(record.payload?.observed_at) ? record.payload.observed_at : record.created_at ?? card.observed_at };
  }

  function marketHistorySpec(record) {
    const market = record?.payload;
    if (market?.kind !== 'market_reference') return null;
    const polymarket = market.venue === 'polymarket' && typeof market.token_id === 'string' && /^[0-9]{1,78}$/.test(market.token_id);
    const kalshi = market.venue === 'kalshi' && typeof market.ticker === 'string' && /^[A-Z0-9][A-Z0-9._-]{1,79}$/.test(market.ticker);
    if (!polymarket && !kalshi) return null;
    const name = polymarket ? 'get_polymarket_price_history' : 'get_kalshi_history';
    const tool = toolList().find(candidate => candidate.name === name && typeof candidate.handler === 'function');
    if (!tool || (kalshi && !isRead(tool))) return null;
    const args = polymarket ? { token_id: market.token_id, interval: '1w' } : { ticker: market.ticker, interval: '1h', days: 7 };
    if (validateComposerArguments(tool.inputSchema || {}, args)) return null;
    return { tool, args, key: polymarket ? 'token_id' : 'ticker', polymarket };
  }

  function historyMatches(record, spec) {
    return record.tool === spec.tool.name && isDeepStrictEqual(record.args, spec.args) && record.payload?.[spec.key] === spec.args[spec.key];
  }

  async function marketHistory(spec) {
    // Use the exact source reader rather than hoverLine's filtered chart summary,
    // so explicit gaps and the source's full bounded history remain in the receipt.
    const payload = await spec.tool.handler(spec.args);
    if (payload?.error || payload?.[spec.key] !== spec.args[spec.key]) throw Error('History does not match the selected market');
    const id = evidenceStore.put({ tool: spec.tool.name, args: spec.args, payload });
    if (!id) throw Error('Market history could not be retained');
    return evidenceStore.get(id);
  }

  async function preview({ reference, arguments: supplied = {}, evidence_id: evidenceId, execute = false } = {}) {
    const resolved = await resolve(reference), checked = details(resolved, supplied), base = card(resolved, checked);
    if (resolved.record) {
      const spec = marketHistorySpec(resolved.record), record = execute === true ? resolved.record : retainedFor(resolved, checked, evidenceId);
      const attached = attach({ ...base, read_only: true }, record, resolved.record.payload);
      if (!spec) return attached;
      const preview_action = { id: 'market_history', label: 'Load price history', read_only: true };
      if (execute !== true) return { ...attached, preview_action };
      try {
        const history = await marketHistory(spec);
        if (!historyMatches(history, spec)) throw Error('History does not match the selected market');
        const loaded = attach({ ...base, read_only: true }, history, resolved.record.payload);
        return { ...loaded, preview_action, ...(!loaded.visual?.series?.length ? { missing: ['The source returned no drawable history for this exact market.'] } : {}) };
      } catch {
        return { ...attached, status: 'unavailable', preview_action, missing: ['Price history is unavailable for this exact market. No history has been estimated.'] };
      }
    }
    const retained = execute !== true ? retainedFor(resolved, checked, evidenceId) : null;
    if (retained) return attach({ ...base, read_only: checked.readOnly || retained.tool === STORED_TOOL }, retained);
    try {
      // The host callback reads an object directly; it never follows a launcher's mutation action.
      if (resolved.item.kind !== 'tool') {
        const stored = await readStored(resolved);
        if (stored !== null && stored !== undefined) {
          if (stored?.error) throw Error('The stored preview returned an error');
          const id = evidenceStore.put({ tool: STORED_TOOL, args: { reference: canonicalRef(resolved.item) }, payload: stored });
          if (!id) throw Error('The preview could not be retained');
          return attach({ ...base, read_only: true }, evidenceStore.get(id));
        }
      }
      if (!checked.tool) return { ...base, missing: ['This reference has metadata only; no read preview is registered.'] };
      if (!checked.readOnly) return { ...base, missing: ['This action is prepared as a draft and is not executed before sending.'] };
      if (checked.missing.length) return { ...base, missing: [`Provide ${checked.missing.join(', ')} to preview this read.`] };
      if (resolved.item.kind === 'tool' && execute !== true) return { ...base, missing: ['Choose Preview to run this read with the supplied arguments.'] };
      if (checked.tool.name === 'get_series' && checked.args.series_id) return { ...base, missing: ['Stored series require the host stored-series reader.'] };
      const payload = await checked.tool.handler(checked.args);
      if (payload?.error) throw Error('The preview reader returned an error');
      const id = evidenceStore.put({ tool: checked.tool.name, args: checked.args, payload });
      if (!id) throw Error('The preview could not be retained');
      return attach(base, evidenceStore.get(id));
    } catch {
      return { ...base, status: 'unavailable', missing: ['This preview is unavailable; the reference can still be sent as context.'] };
    }
  }

  function retainedFor(resolved, checked, evidenceId) {
    if (resolved.record) {
      if (!evidenceId || evidenceId === resolved.record.id) return resolved.record;
      const history = evidenceStore.get(evidenceId), spec = marketHistorySpec(resolved.record);
      if (!spec || !historyMatches(history, spec)) throw Error('Preview evidence does not match the selected research reference and arguments');
      return history;
    }
    if (!evidenceId) return null;
    const record = evidenceStore.get(evidenceId);
    const stored = record.tool === STORED_TOOL && sameRef(record.args?.reference, resolved.item);
    const read = checked.readOnly && checked.tool && record.tool === checked.tool.name && isDeepStrictEqual(record.args, checked.args);
    if (!stored && !read) throw Error('Preview evidence does not match the selected research reference and arguments');
    return record;
  }

  async function resolveMany(selections = []) {
    if (!Array.isArray(selections) || selections.length > 12) throw Error('Choose at most twelve research references');
    return Promise.all(selections.map(async selection => {
      const reference = selection?.reference || selection;
      const resolved = await resolve(reference), checked = details(resolved, selection?.arguments || {});
      const record = retainedFor(resolved, checked, selection?.evidence_id);
      return { ...canonicalRef(resolved.item), label: clip(resolved.item.label || resolved.item.id, 180),
        ...(resolved.item.source ? { source: resolved.item.source } : {}),
        ...(Object.keys(checked.args).length ? { arguments: checked.args } : {}),
        ...(checked.missing.length ? { missing_fields: checked.missing } : {}),
        ...(record ? { evidence_id: record.id, snapshot: snapshot(record) } : {}) };
    }));
  }
  return { preview, resolveMany };
}
