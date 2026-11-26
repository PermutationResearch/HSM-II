// What a hosted service may offer other people (hosted Research MCP plan M1, 2026-11-24): a tool is offered only when
// every source it reads is one the service serves.
//
// A tool's sources are what the source manifests declare: the tools a source lists, and the tools it feeds. A tool no
// manifest names has no declared source, so it is left out rather than guessed about. So are the owner's own tools
// (hosted-desk.mjs) and every tool not marked read-only: lookups only here; research runs are offered by hosted-runs.mjs.
// A tool that requires an `action` starts, reads and stops things by argument (watch_feed holds a live feed inside its
// source client), so it counts as writing even where the read-only mark says otherwise: every account shares those
// clients (hosted-mcp-server.mjs), and one account could read or stop another's feed.
//
// Served sources (owner, 2026-11-24): every public source. The owner's own sources never are: a hosted service cannot
// reach the owner's machine, and serving the owner's accounts would expose them. RESEARCH_HOSTED_SOURCES narrows the
// list; an owner-only or unknown source there stops the service starting.

import { SOURCE_MANIFESTS } from '../../research/sources/index.mjs';
import { isOwnerTool, OWNER_SOURCES } from './hosted-desk.mjs';
import { takesAction } from './instant-lookup.mjs';

/** Every source but the owner's own. */
export const PUBLIC_SOURCES = Object.freeze(SOURCE_MANIFESTS.map(m => m.id).filter(id => !OWNER_SOURCES.includes(id)));

/** The source ids a hosted service may serve. */
export function hostedSourceIds(env = process.env) {
  const listed = String(env.RESEARCH_HOSTED_SOURCES ?? '').split(',').map(id => id.trim()).filter(Boolean);
  if (!listed.length) return PUBLIC_SOURCES;
  const known = new Set(SOURCE_MANIFESTS.map(m => m.id));
  const unknown = listed.filter(id => !known.has(id)), owner = listed.filter(id => OWNER_SOURCES.includes(id));
  if (unknown.length || owner.length)
    throw new Error(`RESEARCH_HOSTED_SOURCES: ${[unknown.length ? `unknown source ${unknown.join(', ')}` : '', owner.length ? `${owner.join(', ')} read the owner's own machine or accounts` : ''].filter(Boolean).join('; ')}`);
  return Object.freeze([...new Set(listed)]);
}

let declared = null;
/** Tool name → the ids of the sources it reads, from the manifests. */
export function toolSources() {
  if (!declared) {
    declared = new Map();
    const add = (name, id) => { if (!declared.has(name)) declared.set(name, new Set()); declared.get(name).add(id); };
    for (const manifest of SOURCE_MANIFESTS) {
      for (const tool of manifest.tools ?? []) add(typeof tool === 'string' ? tool : tool.name, manifest.id);
      for (const fed of manifest.feeds ?? []) add(fed, manifest.id);
    }
  }
  return declared;
}

/** Why a tool is not offered, or null when it is. */
export function hostedRefusal(tool, sourceIds) {
  if (isOwnerTool(tool?.name)) return 'owner';
  if (tool?.annotations?.readOnlyHint !== true || takesAction(tool)) return 'writes';
  const sources = toolSources().get(tool.name);
  if (!sources) return 'undeclared';
  return [...sources].every(id => sourceIds.includes(id)) ? null : 'unlisted';
}

/** The tools a hosted service offers, and how many were left out for each reason. */
export function hostedTools(tools, sourceIds) {
  const offered = [], left = { owner: 0, writes: 0, undeclared: 0, unlisted: 0 };
  for (const tool of tools) {
    const why = hostedRefusal(tool, sourceIds);
    if (why) left[why] += 1; else offered.push(tool);
  }
  return { offered, left };
}
