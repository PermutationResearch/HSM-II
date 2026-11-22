#!/usr/bin/env node
// Frozen-tool-result replay (2026-11-12). Runs the same question against the same stored payload, with the same model,
// and scores tokens per correct answer including repair calls. Cases live in eval/replay-cases.mjs; product cases
// (eval/product-cases.mjs) stay owner-written. Dry run validates every handle and expected path without a model call.
//   node scripts/research/replay-eval.mjs --dry-run
//   node scripts/research/replay-eval.mjs <claude|codex|codex2|anthropic|openai|ollama> [--only id,id] [--home DIR]
import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { REPLAY_CASES } from '../../../research/eval/replay-cases.mjs';
import { cited, matches } from '../../../research/eval/replay-score.mjs';
import { atPath } from '../../../research/core/output-shape.mjs';
import { DatabaseSync } from 'node:sqlite';
import { researchHome } from '../../../research/core/research-home.mjs';
import { runAgentTurn } from '../../../research/core/local-research-agent.mjs';
import { codeVersion } from '../../../research/learning/code-version.mjs';
import { codexStreamingModelCall, claudeStreamingModelCall } from '../../../research/models/streaming-models.mjs';
import { createProviders } from '../../../research/models/providers.mjs';

const argv = process.argv.slice(2), flag = name => { const i = argv.indexOf(name); return i >= 0 ? argv[i + 1] : undefined; };
const home = flag('--home') || researchHome();
const only = argv.includes('--only') ? new Set(flag('--only').split(',')) : null;
const chosen = REPLAY_CASES.filter(c => !only || only.has(c.id));
const evidenceDb = new DatabaseSync(join(home, 'evidence.sqlite'), { readOnly: true });
const store = {
  get(id) {
    const row = evidenceDb.prepare('SELECT * FROM evidence WHERE id=?').get(id);
    if (!row) throw new Error(`No evidence ${id}`);
    return { id: row.id, tool: row.tool, args: JSON.parse(row.args), payload: JSON.parse(row.body) };
  },
  close: () => evidenceDb.close(),
};

if (argv.includes('--dry-run')) {
  let bad = 0;
  for (const c of chosen) {
    try {
      const payload = store.get(c.evidence_id).payload, found = atPath(payload, c.path);
      const ok = matches(found, c.value);
      if (!ok) bad++;
      console.log(`${ok ? 'ok  ' : 'FAIL'} ${c.id.padEnd(20)} ${c.path} = ${JSON.stringify(found)}`);
    } catch (error) { bad++; console.log(`FAIL ${c.id}: ${error.message}`); }
  }
  console.log(`${chosen.length - bad}/${chosen.length} frozen cases resolve`);
  store.close();
  process.exit(bad ? 1 : 0);
}

const provider = argv[0] && !argv[0].startsWith('--') ? argv[0] : 'claude';
const noRepair = argv.includes('--no-repair');
const calls = { codex: codexStreamingModelCall, codex2: (i, o) => codexStreamingModelCall(i, { ...o, codexHome: process.env.RESEARCH_CODEX_HOME_2 || join(home, 'codex-home-2') }), claude: claudeStreamingModelCall, ...createProviders().calls };
const rows = [];
for (const c of chosen) {
  const payload = store.get(c.evidence_id).payload;
  const tool = { name: c.tool, description: `Frozen result for ${c.id}`, inputSchema: { type: 'object', properties: {}, additionalProperties: true }, handler: () => payload };
  const usage = [];
  const modelCall = (input, options = {}) => calls[provider](input, { ...options, onUsage: u => { usage.push(u); options.onUsage?.(u); } });
  let answer = '', error = null;
  try {
    answer = await runAgentTurn({ toolMap: false, repair: !noRepair, question: c.question, tools: [tool], modelCall, emit: () => {}, evidenceStore: store, threadId: `replay-${c.id}` });
  } catch (e) { error = String(e.message || e).slice(0, 300); }
  const tokens = usage.reduce((sum, u) => sum + (Number.isFinite(u?.input_tokens) ? u.input_tokens : 0) + (Number.isFinite(u?.output_tokens) ? u.output_tokens : 0), 0);
  const correct = !error && cited(answer, c), voided = usage.length === 0;
  rows.push({ id: c.id, product: c.product, panel_id: c.panel_id ?? null, correct, void: voided, tokens, calls: usage.length, error, answer: String(answer).slice(0, 500) });
  console.log(`${correct ? 'ok  ' : 'miss'} ${c.id.padEnd(20)} ${usage.length} calls ${tokens} tok${error ? ` (${error})` : ''}`);
}

const voidRun = rows.length > 0 && rows.every(row => row.void);
const products = {};
for (const row of rows) {
  const p = products[row.product] ??= { cases: 0, correct: 0, tokens: 0, calls: 0, tokens_per_correct: null };
  p.cases++; p.correct += row.correct ? 1 : 0; p.tokens += row.tokens; p.calls += row.calls;
  p.panels = new Set([...(p.panels ?? []), ...(row.panel_id ? [row.panel_id] : [])]);
  p.void = p.cases === (p.void_cases = (p.void_cases ?? 0) + (row.void ? 1 : 0)) ? true : p.void;
  p.scope = 'panel-extraction';
  p.product_outcome = false;
}
for (const p of Object.values(products)) { p.panels = p.panels?.size ?? 0; p.tokens_per_correct = !voidRun && p.correct ? Math.round(p.tokens / p.correct) : null; }
const dir = join(home, 'evals'); mkdirSync(dir, { recursive: true, mode: 0o700 });
const file = join(dir, `replay-${provider}-${new Date().toISOString().replace(/[:.]/g, '-')}.json`);
writeFileSync(file, JSON.stringify({ provider, at: new Date().toISOString(), home, code: codeVersion(), harness: { toolMap: false, repair: !noRepair }, void: voidRun, products, rows }, null, 1), { mode: 0o600 });
console.log(JSON.stringify({ void: voidRun, products }, null, 1));
console.log(`report: ${file}`);
if (voidRun) process.exitCode = 2;
store.close();
