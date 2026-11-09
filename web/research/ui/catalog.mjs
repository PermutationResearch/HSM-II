#!/usr/bin/env node
// Renderer catalog (2026-11-08): look a renderer up instead of guessing. For every payload kind the research chat can
// draw it gives a one-line purpose, the payload fields the renderer reads (required and optional), one example payload
// and the --vt-* theme tokens it uses. The data is renderer-catalog.mjs, generated from the renderers by
// web/market-desk/scripts/research/build-renderer-catalog.mjs (never edit it by hand). No dependencies.
//   node web/research/ui/catalog.mjs list [--family card|visual] [--query words] [--json]
//   node web/research/ui/catalog.mjs show <kind> [--json]
// The read-only research tool ui_catalog (createUiCatalogTool) returns the same data.
import { pathToFileURL } from 'node:url';
import { RENDERER_CATALOG } from './renderer-catalog.mjs';

const FAMILIES = ['card', 'visual'];

/** The whole catalog, as a copy callers may change. */
export function loadCatalog() { return structuredClone(RENDERER_CATALOG); }

const words = query => String(query ?? '').toLowerCase().split(/[^a-z0-9_]+/).filter(Boolean);

/** Renderer kinds with their purpose, optionally one family and only those whose kind or purpose holds a query word. */
export function listRenderers({ family, query } = {}) {
  if (family != null && !FAMILIES.includes(family)) throw new Error(`family must be card or visual, not ${family}`);
  const c = loadCatalog(), want = words(query);
  const renderers = c.renderers.filter(r => (!family || r.family === family) && (!want.length || want.some(w => `${r.kind} ${r.purpose}`.toLowerCase().includes(w))));
  return { kind: 'renderer_catalog', schema: c.schema, renderers: renderers.map(({ kind, family: f, purpose }) => ({ kind, family: f, purpose })) };
}

/** Kind names only, by family: the smallest answer, for a first look. */
export function kindNames() {
  const c = loadCatalog();
  return { kind: 'renderer_catalog', schema: c.schema, kinds: Object.fromEntries(FAMILIES.map(f => [f, c.renderers.filter(r => r.family === f).map(r => r.kind)])), token_roles: c.token_roles };
}

/** One renderer's full entry (purpose, fields, tokens, example) under `entry`, never at the top level: the chat draws a
 * result by its top-level kind, which for every catalog answer is renderer_catalog. Throws with the closest kinds for
 * an unknown one. */
export function showRenderer(kind) {
  const c = loadCatalog(), entry = c.renderers.find(r => r.kind === kind);
  if (!entry) {
    const near = c.renderers.map(r => r.kind).filter(k => words(kind).some(w => k.includes(w) || w.includes(k))).slice(0, 8);
    throw new Error(`No renderer for kind ${JSON.stringify(kind)}.${near.length ? ` Close: ${near.join(', ')}.` : ''} List kinds with list (CLI) or ui_catalog without arguments.`);
  }
  return { kind: 'renderer_catalog', schema: c.schema, entry, fields_note: c.fields_note, token_roles: c.token_roles };
}

/** The read-only research tool. Without arguments: kind names by family. With family or query: kinds and purposes.
 * With kind: that renderer's fields, tokens and example. */
export function createUiCatalogTool() {
  return {
    name: 'ui_catalog',
    description: 'Look up how the research chat draws a payload kind before composing a card, visual or dashboard: its purpose, the payload fields it reads (required and optional), one example payload and its --vt-* theme tokens. Without arguments it lists the kinds; pass family or query to see purposes, or kind for one renderer. Returns no market data.',
    inputSchema: {
      type: 'object',
      properties: {
        kind: { type: 'string', maxLength: 60, description: 'One renderer kind, e.g. time_series, data_grid or kalshi' },
        family: { type: 'string', enum: FAMILIES, description: 'card: payloads tools return; visual: visualize_data kinds' },
        query: { type: 'string', maxLength: 120, description: 'Words to match in a kind or its purpose, e.g. funding' },
      },
      required: [], additionalProperties: false,
    },
    annotations: { readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: false },
    handler: ({ kind, family, query } = {}) => kind ? showRenderer(kind) : family || query ? listRenderers({ family, query }) : kindNames(),
  };
}

function printEntry(e) {
  const lines = [`${e.kind} · ${e.family === 'visual' ? `visual, made with ${e.produced_by}` : 'card'} · drawn by ${e.renderer}${e.shares_renderer_with ? ` (also ${e.shares_renderer_with.join(', ')})` : ''}`, e.purpose ?? '(no purpose)', '',
    `Required: ${e.fields.required.join(', ')}`, `Optional: ${e.fields.optional.join(', ') || '—'}`, `Theme tokens: ${e.tokens.join(', ') || '—'}`];
  if (e.fields_note) lines.push(e.fields_note);
  if (e.sources) lines.push('', 'Card sources (create_card source, its tool, and the views it can be drawn as):', ...e.sources.map(s => `  ${s.source.padEnd(22)} ${s.tool.padEnd(30)} ${s.views.join(', ')}`));
  lines.push('', `Example (from ${e.example_from}):`, JSON.stringify(e.example, null, 2));
  return lines.join('\n');
}

export function main(argv, out = console.log, err = console.error) {
  const [command, ...rest] = argv, json = rest.includes('--json'), flag = name => rest.includes(name) ? rest[rest.indexOf(name) + 1] : undefined;
  try {
    if (command === 'list') {
      const result = listRenderers({ family: flag('--family'), query: flag('--query') });
      if (json) out(JSON.stringify(result, null, 2));
      else {
        for (const r of result.renderers) out(`${r.family.padEnd(7)} ${r.kind.padEnd(22)} ${r.purpose ?? ''}`);
        out(`\n${result.renderers.length} renderers. One renderer: node web/research/ui/catalog.mjs show <kind>`);
      }
      return 0;
    }
    if (command === 'show' && rest[0] && !rest[0].startsWith('--')) { const e = showRenderer(rest[0]); out(json ? JSON.stringify(e, null, 2) : printEntry({ ...e.entry, fields_note: e.fields_note })); return 0; }
    err('usage: node web/research/ui/catalog.mjs list [--family card|visual] [--query words] [--json]\n       node web/research/ui/catalog.mjs show <kind> [--json]');
    return 2;
  } catch (e) { err(e.message); return 1; }
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) process.exitCode = main(process.argv.slice(2));
