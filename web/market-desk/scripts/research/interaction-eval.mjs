#!/usr/bin/env node
// Interaction eval runner (2026-11-11): the static card versus a card that answers a follow-up locally, over 20 cases,
// with the same model and the same payload. The model is real; the tools are stub payloads, so this measures turns and
// provider-reported tokens per correct answer, not a connector.
//   node scripts/research/interaction-eval.mjs <codex|codex2|claude|anthropic|openai|ollama> [--limit N] [--only id,id]
//   node scripts/research/interaction-eval.mjs --dry-run
import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { INTERACTION_CASES, runInteractionEval } from '../../../research/eval/interaction-eval.mjs';
import { researchHome } from '../../../research/core/research-home.mjs';
import { codexStreamingModelCall, claudeStreamingModelCall } from '../../../research/models/streaming-models.mjs';
import { createProviders } from '../../../research/models/providers.mjs';

const at = (value, path) => String(path).split('.').filter(Boolean).reduce((here, key) => here == null ? undefined : here[/^\d+$/.test(key) ? Number(key) : key], value);
const only = process.argv.includes('--only') ? new Set(process.argv[process.argv.indexOf('--only') + 1].split(',')) : null;

if (process.argv.includes('--dry-run')) {
  let bad = 0;
  for (const k of INTERACTION_CASES.filter(k => !only || only.has(k.id))) {
    const found = at(k.payload, k.path), ok = found === k.value;
    if (!ok) bad++;
    console.log(`${ok ? 'ok  ' : 'FAIL'} ${k.id.padEnd(18)} ${k.path} = ${JSON.stringify(found)}${ok ? '' : ` (expected ${JSON.stringify(k.value)})`}`);
  }
  console.log(`${INTERACTION_CASES.length - bad}/${INTERACTION_CASES.length} cases name a value the payload holds`);
  process.exit(bad ? 1 : 0);
}

const provider = process.argv[2] || 'codex', limit = Number(process.argv[process.argv.indexOf('--limit') + 1]) || INTERACTION_CASES.length;
const calls = { codex: codexStreamingModelCall, codex2: (i, o) => codexStreamingModelCall(i, { ...o, codexHome: process.env.RESEARCH_CODEX_HOME_2 || join(researchHome(), 'codex-home-2') }), claude: claudeStreamingModelCall, ...createProviders().calls };
const models = new Set();
const modelCall = (input, options = {}) => calls[provider](input, { ...options, onUsage: u => { if (u?.model) models.add(u.model); options.onUsage?.(u); } });

const report = await runInteractionEval({
  cases: INTERACTION_CASES, modelCall, limit, only,
  onCase: (k, r) => r.error ? console.log(`VOID ${k.id.padEnd(18)} ${r.error.slice(0, 100)}`) : console.log(`${r.static.correct ? 'ok  ' : 'miss'} ${k.id.padEnd(18)} static ${r.static.calls} calls ${r.static.tokens} tok · interactive ${r.interactive.calls} calls ${r.interactive.tokens} tok · saved ${r.static.tokens - r.interactive.tokens}`),
});

const outIndex = process.argv.indexOf('--out');
const dir = outIndex > 0 ? process.argv[outIndex + 1] : join(researchHome(), 'evals');
mkdirSync(dir, { recursive: true, mode: 0o700 });
const file = join(dir, `interaction-${provider}-${new Date().toISOString().replace(/[:.]/g, '-')}.json`);
writeFileSync(file, JSON.stringify({ provider, at: new Date().toISOString(), models: [...models].sort(), ...report }, null, 1), { mode: 0o600 });

console.log(`\nstatic: ${report.static.correct}/${report.cases} correct · ${report.static.calls} calls · ${report.static.tokens} tokens · ${report.static.tokens_per_correct ?? 'n/a'} per correct`);
console.log(`interactive: ${report.interactive.correct}/${report.cases} correct · ${report.interactive.calls} calls · ${report.interactive.tokens} tokens · ${report.interactive.tokens_per_correct ?? 'n/a'} per correct`);
console.log(`${report.void ? `${report.void} void (provider error, not a miss); ` : ''}report: ${file}`);
