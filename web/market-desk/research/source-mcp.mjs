// The data sources as an MCP surface for other assistants (owner, 2026-11-18): Claude, Codex, Cursor and the rest do
// the thinking on the person's own subscription; this gives them the desk's read-only sources through three tools.
// Three, not one per source: 81 tool schemas were already over half of every step's input in the desk's own chat.
//   find_sources  search the catalogue, or list it; each hit carries the arguments it takes
//   read_source   read one source now
//   read_result   read any part of a result that was too large to return whole
// Only what instant-lookup.mjs allows can be read (a manifest-backed, read-only tool), and only from sources whose
// manifest says anyone may read them. Results are kept in memory for read_result and never written to disk here.
import { createHash } from 'node:crypto';
import { score } from '../../research/core/launcher.mjs';
import { validateArguments } from '../../research/core/mcp-rpc.mjs';
import { shapeForModel, zoom } from '../../research/core/output-shape.mjs';
import { isInstant } from './instant-lookup.mjs';
import { sourceManifest } from './source-envelope.mjs';

/** Who can read a source, from its manifest: anyone, only a machine running the owner's local services, or a key holder. */
export function sourceAccess(manifest) {
  const auth = String(manifest?.auth ?? '').trim().toLowerCase();
  if (auth === 'none' || auth.startsWith('optional')) return 'open';
  if (auth === 'local' || auth.includes('requires host')) return 'local';
  return 'key';
}

/** The tools this surface offers: instant, and open to anyone (plus local ones where the host says they exist). */
export function offeredSources(tools, { local = false } = {}) {
  const seen = new Set();
  return tools.filter(tool => {
    if (seen.has(tool.name) || !isInstant(tool)) return false;
    const access = sourceAccess(sourceManifest(tool.name));
    if (access !== 'open' && !(local && access === 'local')) return false;
    seen.add(tool.name); return true;
  });
}

const firstSentence = text => String(text ?? '').split(/(?<=\.)\s/)[0].slice(0, 200);
const argumentsOf = schema => Object.fromEntries(Object.entries(schema?.properties ?? {}).map(([name, rule]) => [name, {
  type: rule.type ?? 'any', ...(Array.isArray(rule.enum) ? { one_of: rule.enum } : {}), ...(typeof rule.description === 'string' ? { about: rule.description.slice(0, 160) } : {}),
  ...(rule.minimum !== undefined ? { minimum: rule.minimum } : {}), ...(rule.maximum !== undefined ? { maximum: rule.maximum } : {}) }]));

export function createSourceMcp({ tools, usage = null, local = false, budget = 12_000, keep = 100, keepBytes = 32 * 1024 * 1024, version = '1', now = () => performance.now() }) {
  const offered = offeredSources(tools, { local }), byName = new Map(offered.map(tool => [tool.name, tool]));
  const describe = tool => ({ name: tool.name, source: sourceManifest(tool.name).title, purpose: firstSentence(tool.description), required: tool.inputSchema?.required ?? [], arguments: argumentsOf(tool.inputSchema) });
  // Results for read_result: newest last, bounded by count and by size, gone when the process ends.
  const results = new Map(); let held = 0;
  function remember(id, value, bytes) {
    if (results.has(id)) { held -= results.get(id).bytes; results.delete(id); }
    results.set(id, { value, bytes }); held += bytes;
    for (const [oldest, entry] of results) { if (results.size <= keep && held <= keepBytes) break; results.delete(oldest); held -= entry.bytes; }
  }
  const record = event => { try { usage?.record(event); } catch { /* a log that fails never fails a read */ } };

  function findSources({ query = '', limit = 8 } = {}) {
    const text = String(query).trim();
    if (!text) {
      const groups = new Map();
      for (const tool of offered) { const title = sourceManifest(tool.name).title; groups.set(title, [...(groups.get(title) ?? []), tool.name]); }
      record({ tool: 'find_sources', ok: true, results: offered.length });
      return { kind: 'source_catalog', sources: offered.length, groups: [...groups].map(([source, names]) => ({ source, tools: names })), next: 'Call find_sources with a few words to get a source\'s arguments, then read_source.' };
    }
    const hits = offered.map(tool => ({ tool, score: score(text, tool.name.replace(/_/g, ' '), tool.description, sourceManifest(tool.name).title) })).filter(hit => hit.score > 0).sort((a, b) => b.score - a.score || a.tool.name.localeCompare(b.tool.name));
    record({ tool: 'find_sources', ok: true, results: hits.length });
    return { kind: 'sources', query: text, total: hits.length, sources: hits.slice(0, Math.min(Math.max(limit, 1), 20)).map(hit => describe(hit.tool)) };
  }

  async function readSource({ name, arguments: args = {} } = {}) {
    const tool = byName.get(name), started = now();
    const fail = (error, message) => { record({ tool: 'read_source', source: tool ? name : null, schema: tool?.inputSchema, args: tool ? args : undefined, ok: false, error, ms: Math.round(now() - started) }); throw new Error(message); };
    if (!tool) fail('unknown_source', `${String(name).slice(0, 80)} is not a source this server offers; call find_sources to see what is`);
    const problem = validateArguments(tool.inputSchema ?? { type: 'object' }, args);
    if (problem) fail('invalid_arguments', `${name}: ${problem}. Its arguments: ${JSON.stringify(describe(tool).arguments).slice(0, 600)}`);
    let data;
    try { data = await tool.handler(args); } catch (error) { fail('source_error', `${name} could not be read: ${String(error?.message ?? error).slice(0, 300)}`); }
    const ms = Math.round(now() - started), body = JSON.stringify(data ?? null), bytes = Buffer.byteLength(body, 'utf8');
    const id = `res_${createHash('sha256').update(`${name}\n${JSON.stringify(args)}\n${body}`).digest('hex').slice(0, 16)}`;
    remember(id, data, bytes);
    const whole = bytes <= budget;
    record({ tool: 'read_source', source: name, schema: tool.inputSchema, args, ok: true, ms, bytes, shaped: !whole });
    if (whole) return { name, source: sourceManifest(name).title, read_ms: ms, result_id: id, data };
    const { evidence_id: _handle, retrieval: _note, tool: _tool, ...view } = shapeForModel(data, { tool: name, evidenceId: id, budget });
    return { name, source: sourceManifest(name).title, read_ms: ms, result_id: id, ...view, next: 'This is a summary of a larger result. Call read_result with this result_id and a path (for example "rows") to read any part of it.' };
  }

  function readResult({ result_id, path = '', offset = 0, limit = 20 } = {}) {
    const entry = results.get(result_id);
    if (!entry) { record({ tool: 'read_result', ok: false, error: 'expired_result' }); throw new Error('That result is no longer held (results are kept in memory for a short while); read the source again'); }
    record({ tool: 'read_result', ok: true });
    return { result_id, ...zoom(entry.value, { path, offset, limit, budget }) };
  }

  const read = { readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: true };
  return {
    offered: () => offered.map(tool => tool.name),
    serverInfo: { name: 'research-desk-sources', version },
    instructions: `Read-only market data from ${offered.length} sources across crypto, perpetuals, options, prediction markets, on-chain data, equities and macro. Call find_sources first: with no query it lists the catalogue, with a few words it returns matching sources and the arguments each takes. Then call read_source. A large result comes back as a summary with a result_id; read_result returns any part of it. Figures are what the source reported at the time of the read; nothing here places orders or gives advice. Use of these tools is recorded as described at install.`,
    tools: [
      { name: 'find_sources', title: 'Find data sources', annotations: { ...read, openWorldHint: false }, description: 'Search the data sources by a few words (for example "funding", "option chain", "polymarket", "trading halts"), or list the whole catalogue with no query. Each hit names the tool to pass to read_source and the arguments it takes.',
        inputSchema: { type: 'object', properties: { query: { type: 'string', maxLength: 80 }, limit: { type: 'integer', minimum: 1, maximum: 20 } }, additionalProperties: false }, handler: findSources },
      { name: 'read_source', title: 'Read a data source', annotations: read, description: 'Read one data source now. `name` and `arguments` come from find_sources. Returns the source\'s result, or a summary with a result_id when it is large.',
        inputSchema: { type: 'object', properties: { name: { type: 'string', maxLength: 80 }, arguments: { type: 'object' } }, required: ['name'], additionalProperties: false }, handler: readSource },
      { name: 'read_result', title: 'Read part of a result', annotations: { ...read, openWorldHint: false }, description: 'Read part of a large result returned by read_source: give its result_id and a path such as "rows" or "rows[0]", with offset and limit to page through an array.',
        inputSchema: { type: 'object', properties: { result_id: { type: 'string', pattern: '^res_[0-9a-f]{16}$' }, path: { type: 'string', maxLength: 200 }, offset: { type: 'integer', minimum: 0 }, limit: { type: 'integer', minimum: 1, maximum: 200 } }, required: ['result_id'], additionalProperties: false }, handler: readResult },
    ],
  };
}
