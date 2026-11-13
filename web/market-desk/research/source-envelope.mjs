// The source-result envelope (2026-11-12): what OpenBB calls a provider contract, applied at the chat boundary. A source
// tool's payload already carries domain fields; this adds the same metadata to every source result — the provider, the
// observation time in ISO form, coverage, unit and errors — without nesting or renaming the payload. Non-source tools
// and results that already have the envelope pass through unchanged.
import { SOURCE_MANIFESTS } from '../../research/sources/index.mjs';

export const RESULT_SCHEMA = 'research-result/v1';
const byTool = new Map(SOURCE_MANIFESTS.flatMap(manifest => manifest.tools.map(tool => [tool.name, manifest])));
// A tool listed under one source can read another venue (the options tools sit under Thalex and read Deribit by
// default): the provider follows the venue the payload names, else the manifest's.
const byId = new Map(SOURCE_MANIFESTS.map(manifest => [manifest.id, manifest]));

export const sourceManifest = tool => byTool.get(tool) ?? null;

export function envelope(tool, payload) {
  const manifest = byTool.get(tool);
  if (!manifest || !payload || typeof payload !== 'object' || Array.isArray(payload) || payload.result_meta) return payload;
  const observed = payload.observed_at;
  return {
    ...payload,
    result_meta: {
      schema: RESULT_SCHEMA,
      provider: (typeof payload.provider === 'string' && payload.provider.startsWith('https://') && payload.provider) || (typeof payload.exchange === 'string' && byId.get(payload.exchange)?.provider) || manifest.provider,
      source: typeof payload.source === 'string' ? payload.source : manifest.title,
      as_of: Number.isFinite(observed) ? new Date(observed * 1000).toISOString() : null,
      coverage: payload.coverage ?? null,
      unit: payload.unit ?? null,
      errors: payload.error ? [String(payload.error).slice(0, 300)] : [],
    },
  };
}

/** Wrap source tools so every result in the chat carries the envelope; other tools keep their identity. */
export function wrapSources(tools) {
  return tools.map(tool => byTool.has(tool.name)
    ? { ...tool, handler: async (args, ctx) => envelope(tool.name, await tool.handler(args, ctx)) }
    : tool);
}
