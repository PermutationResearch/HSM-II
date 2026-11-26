// Instant lookups (2026-11-18): a person runs one read of a data source straight from the launcher, with no model call.
// Measured that day on 424 finished turns: 139 (32.8%) used exactly one data tool and took 33 s at the median, with 3
// model calls and about 89,400 input tokens, while the read itself took 0.49 s.
//
// Only a tool that a source manifest backs and that declares itself read-only can run this way; a tool that starts,
// saves or changes something still goes through a turn and its gates. Arguments are checked against the tool's own
// schema, and the result is kept as evidence under the same handle a turn would give it, so a later question can read
// it back with zoom_evidence.
import { validateArguments } from '../../research/core/mcp-rpc.mjs';
import { sourceManifest } from './source-envelope.mjs';

const FIELD_KINDS = { string: 'text', integer: 'number', number: 'number', boolean: 'flag' };
const MAX_OPTIONAL_FIELDS = 4;

// The read-only mark alone is not enough: the host marks every tool a source manifest labels as a read
// (research-mcp.mjs markReads), including watch_feed, whose own definition says it is not one. A tool that requires
// an `action` does several things by argument (start, read, stop), so it is never a lookup (hosted-catalog.mjs applies
// the same rule).
export const takesAction = tool => (tool.inputSchema?.required ?? []).includes('action');

/** Whether a person may run this tool directly: a read-only read of a declared data source. */
export const isInstant = tool => !!tool && tool.annotations?.readOnlyHint === true && !!sourceManifest(tool.name) && !takesAction(tool);

/**
 * What the launcher's form shows for a tool: every required argument, then the first few optional ones. Null when the
 * tool cannot run directly, or when a required argument is not a plain text, number, choice or yes/no value.
 */
export function instantForm(tool) {
  if (!isInstant(tool)) return null;
  const schema = tool.inputSchema ?? {}, required = new Set(schema.required ?? []), fields = [];
  for (const [name, rule] of Object.entries(schema.properties ?? {})) {
    const kind = rule.type === 'string' && Array.isArray(rule.enum) ? 'choice' : FIELD_KINDS[rule.type];
    if (!kind) { if (required.has(name)) return null; continue; }
    fields.push({ name, kind, required: required.has(name), ...(kind === 'choice' ? { options: rule.enum } : {}), ...(typeof rule.description === 'string' ? { hint: rule.description.slice(0, 140) } : {}) });
  }
  const optional = fields.filter(f => !f.required).slice(0, MAX_OPTIONAL_FIELDS);
  return { source: sourceManifest(tool.name).title, fields: [...fields.filter(f => f.required), ...optional] };
}

/**
 * Adds `run` (the form) to each launcher hit a person can run directly, and lists those first: Enter takes the first
 * hit, and on 2026-11-18 "funding" put a playbook and four of its commands above the source it reads. Order within
 * each group is the search's own. `limit` trims the list after the reorder, so a runnable hit is not cut off.
 */
export function withInstantRuns(search, tools, limit = search.results.length) {
  const byName = new Map(tools.map(tool => [tool.name, tool]));
  const hits = search.results.map(hit => { const form = hit.type === 'tool' ? instantForm(byName.get(hit.id)) : null; return form ? { ...hit, run: form } : hit; });
  return { ...search, results: [...hits.filter(hit => hit.run), ...hits.filter(hit => !hit.run)].slice(0, limit) };
}

/** The title of the source a direct read comes from, for the line under its card. */
export const sourceTitle = name => sourceManifest(name)?.title ?? null;

/**
 * Runs one direct read. Throws with a message a person can act on when the tool cannot run this way or its arguments
 * do not fit. `evidence` is the desk's evidence store; a result it cannot keep is still returned, without a handle.
 */
export async function runInstant({ tools, name, args = {}, evidence = null, threadId = null, now = () => performance.now() }) {
  const tool = tools.find(t => t.name === name);
  if (!isInstant(tool)) throw new Error(`${String(name).slice(0, 80)} cannot run without a question: it is not a read-only data source`);
  const problem = validateArguments(tool.inputSchema ?? { type: 'object' }, args);
  if (problem) throw new Error(`${name}: ${problem}`);
  const started = now(), data = await tool.handler(args), ms = Math.round(now() - started);
  let evidence_id = null;
  try { evidence_id = evidence?.put({ tool: name, args, payload: data, threadId }) ?? null; } catch { /* shown, not kept */ }
  return { name, args, data, evidence_id, ms };
}
