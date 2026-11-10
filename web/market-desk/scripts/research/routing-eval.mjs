#!/usr/bin/env node
// Routing eval runner (2026-11-08): the research desk's tools as the workspace serves them, a real model, and
// research/routing-eval.mjs scoring group and tool selection. Writes a report to <home>/evals/.
//   node scripts/research/routing-eval.mjs <codex|codex2|claude|anthropic|openai|ollama> [--limit N] [--only id,id] [--repeat N]
// Each report names the code it measured (learning/code-version.mjs) and the provider-reported tokens per case.
import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { ROUTING_CASES, runRoutingEval } from '../../../research/eval/routing-eval.mjs';

const provider = process.argv[2] || 'codex', limit = Number(process.argv[process.argv.indexOf('--limit') + 1]) || ROUTING_CASES.length;
const repeat = Math.max(1, Number(process.argv[process.argv.indexOf('--repeat') + 1]) || 1);
const only = process.argv.includes('--only') ? new Set(process.argv[process.argv.indexOf('--only') + 1].split(',')) : null;
const { researchTools } = await import('../../research-mcp.mjs').catch(() => ({ researchTools: null }));
const { createDeskExtensions } = await import('../../../research/core/desk-extensions.mjs'), { createResearchCards } = await import('../../../research/core/research-cards.mjs');
const { mkdtempSync, rmSync } = await import('node:fs'), { tmpdir } = await import('node:os');
const { createFlowScreener } = await import('../../research/flow-screener.mjs'), { createPinechartFlow } = await import('../../research/pinechart-flow.mjs'), { createBinance } = await import('../../../research/sources/binance/binance.mjs');
const scratch = mkdtempSync(join(tmpdir(), 'routing-eval-')), flowBinance = createBinance(), flow = createFlowScreener({ home: scratch, flow: createPinechartFlow({ project: process.env.PINECHART_RESEARCH_PROJECT || join(process.env.HOME, 'pinechart'), binance: flowBinance }), binance: flowBinance });
const host = researchTools ? researchTools({}, {}, { flowTools: flow.tools }) : [];
const desk = createDeskExtensions({ home: scratch, hostTools: () => host, extensions: flow.deskExtensions() }), cards = createResearchCards({ home: scratch, runTool: async () => ({}) });
const { createVenueCompare } = await import('../../../research/core/venue-compare.mjs'), venueCompare = createVenueCompare({ home: scratch });
const { createLearning } = await import('../../../research/learning/index.mjs'), learning = createLearning({ home: scratch, tools: () => [], research: desk.research, reputation: desk.reputation, jobs: desk.jobs });
const tools = [...host, venueCompare.tool({ threadId: 'routing-eval', question: '', signal: new AbortController().signal }), ...desk.tools(), ...cards.tools({}), ...learning.tools()];
const { codexStreamingModelCall, claudeStreamingModelCall } = await import('../../../research/core/streaming-models.mjs'), { createProviders } = await import('../../../research/core/providers.mjs'), { researchHome } = await import('../../../research/core/research-home.mjs');
const calls = { codex: codexStreamingModelCall, codex2: (i, o) => codexStreamingModelCall(i, { ...o, codexHome: process.env.RESEARCH_CODEX_HOME_2 || join(researchHome(), 'codex-home-2') }), claude: claudeStreamingModelCall, ...createProviders().calls };
const cases = ROUTING_CASES.filter(k => !only || only.has(k.id)).slice(0, limit);
try {
  const { codeVersion } = await import('../../../research/learning/code-version.mjs'), code = codeVersion(), runs = [];
  for (let run = 1; run <= repeat; run++) {
  if (repeat > 1) console.log(`\nrun ${run} of ${repeat}`);
  const report = await runRoutingEval({ cases, tools, modelCall: calls[provider], onCase: (k, r) => console.log(`${(k.tools.includes(r.tool) ? 'ok  ' : 'MISS')} ${k.id.padEnd(16)} → ${r.tool ?? '(no tool)'}${r.error ? ` (${r.error.slice(0, 80)})` : ''}`) });
  runs.push(report);
  console.log(`group accuracy ${report.group_accuracy} · tool accuracy ${report.tool_accuracy} over ${report.cases} cases · input tokens ${report.tokens.input ?? 'n/a'} (cached ${report.tokens.cached ?? 'n/a'}, written ${report.tokens.cache_write ?? 'n/a'}) · ${report.tokens.input_per_correct_tool ?? 'n/a'} per correct`);
  }
  const report = runs.at(-1), spread = k => { const v = runs.map(r => r[k]).filter(Number.isFinite); return v.length ? { values: v, min: Math.min(...v), max: Math.max(...v) } : null; };
  const dir = join(researchHome(), 'evals');
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  const file = join(dir, `routing-${provider}-${new Date().toISOString().replace(/[:.]/g, '-')}.json`);
  writeFileSync(file, JSON.stringify({ provider, at: new Date().toISOString(), code, repeat, summary: { tool_accuracy: spread('tool_accuracy'), group_accuracy: spread('group_accuracy'), input_tokens: { values: runs.map(r => r.tokens.input) }, input_per_correct_tool: { values: runs.map(r => r.tokens.input_per_correct_tool) } }, ...report, runs: repeat > 1 ? runs : undefined }, null, 1), { mode: 0o600 });
  console.log(`\ngroup accuracy ${report.group_accuracy} · tool accuracy ${report.tool_accuracy} over ${report.cases} cases`);
  for (const p of report.confusion_pairs) console.log(`  ${p.count}× ${p.pair}  (${p.cases.join(', ')})`);
  console.log(`report: ${file}`);
} finally { desk.close(); cards.close(); rmSync(scratch, { recursive: true, force: true }); }

