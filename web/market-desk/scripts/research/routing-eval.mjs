#!/usr/bin/env node
// Routing eval runner (2026-11-08): the research desk's tools as the workspace serves them, a real model, and
// research/routing-eval.mjs scoring group and tool selection. Writes a report to <home>/evals/.
//   node scripts/research/routing-eval.mjs <codex|codex2|claude|anthropic|openai|ollama> [--limit N] [--only id,id] [--repeat N]
//   node scripts/research/routing-eval.mjs <provider> --hosted <merged|starter> [--repeat N]
//   node scripts/research/routing-eval.mjs --compare a.json[,a2.json…] b.json[,b2.json…]
// --hosted (build plan S4, 2026-11-26) routes the cases the hosted Research MCP can answer as a customer's assistant
// sees the service: its instructions and tool list, no desk loop (routing-eval.mjs routeAsClient). merged is the list
// the service serves (hosted-surface.mjs); starter is the list it served before: the starter set with load_tools and
// call_tool, refreshed after each load as Claude Code does. Both arms run the same cases, so --compare can set them side
// by side; the arm is named in the report, not its envelope.
// Each report names the code it measured (learning/code-version.mjs), its envelope (models and efforts the provider
// reported, CLI version, concurrency, case-set and critic hashes) and the provider-reported tokens per case. Rows whose
// route failed are void, not misses (learning/eval-report.mjs); repeats report their range and the cases that flipped.
// --compare merges each arm's files and refuses arms whose envelopes differ; the verdict needs 3 runs per arm.
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { execFileSync } from 'node:child_process';
import { ROUTING_CASES, casesWithin, runClientRoutingEval, runRoutingEval, scoreRouting } from '../../../research/eval/routing-eval.mjs';
import { answeredScore, caseSetSha256, compareArms, summarizeRuns } from '../../../research/learning/eval-report.mjs';

if (process.argv[2] === '--compare') {
  const arm = list => {
    const reports = list.split(',').map(f => JSON.parse(readFileSync(f, 'utf8')));
    const envelopes = new Set(reports.map(r => JSON.stringify(r.envelope ?? null)));
    if (envelopes.size > 1) throw new Error(`files in one arm have different envelopes: ${list}`);
    const runs = reports.flatMap(r => r.runs ?? [r]);
    return { envelope: reports[0].envelope ?? null, code: reports[0].code ?? null, repeats: summarizeRuns(runs) };
  };
  const a = arm(process.argv[3]), b = arm(process.argv[4]);
  if (!a.envelope || !b.envelope) { console.log('not comparable: a report has no envelope (written before 2026-11-10); rerun both arms'); process.exit(2); }
  console.log(JSON.stringify(compareArms(a, b), null, 1));
  process.exit(0);
}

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
const { createLearning } = await import('../../../research/learning/index.mjs'), learning = createLearning({ home: scratch, tools: () => [], research: desk.research, reputation: desk.reputation, jobs: desk.jobs, operatorTools: true /* the golden suite routes to improve_policy: score the owner desk's full list */ });
// The presentation tools the workspace server adds after researchTools (2026-11-12: without them a PDF case could not score).
const { createHtmlRenderTool } = await import('../../../research/core/html-render.mjs'), { createVisualTool } = await import('../../../research/core/json-runtime/visual-catalog.mjs'), { createWatchTool } = await import('../../../research/core/json-runtime/watch-report.mjs'), { createPdfReportTool } = await import('../../../research/core/pdf-report.mjs');
// The workspace's own analysis tools (2026-11-12): factor breakdown, fundamentals and V-Lab volatility (schema only; no V-Lab calls in the eval).
const { createFactorBreakdown } = await import('../../research/factor-breakdown.mjs'), { createFundamentals } = await import('../../research/fundamentals.mjs'), { createVolatility } = await import('../../research/vlab.mjs'), { createCapabilities } = await import('../../research/capabilities.mjs');
const {createFundingComparison}=await import('../../research/funding-comparison.mjs');
const present = [createFundingComparison({evidence:{get:()=>{throw Error('Routing eval does not read evidence')}}}), createHtmlRenderTool(), createVisualTool(), createWatchTool(), createPdfReportTool(), createFactorBreakdown(), createFundamentals(), createVolatility({ mcp: { call: async () => { throw new Error('V-Lab is not called in the routing eval'); }, version: () => null }, evidence: { get: () => { throw new Error('none'); }, put: () => null }, home: scratch }).tool, createCapabilities()];
const tools = [...host, ...present, venueCompare.tool({ threadId: 'routing-eval', question: '', signal: new AbortController().signal }), ...desk.tools(), ...cards.tools({}), ...learning.tools()];
const { codexStreamingModelCall, claudeStreamingModelCall } = await import('../../../research/models/streaming-models.mjs'), { createProviders } = await import('../../../research/models/providers.mjs'), { researchHome } = await import('../../../research/core/research-home.mjs');
const calls = { codex: codexStreamingModelCall, codex2: (i, o) => codexStreamingModelCall(i, { ...o, codexHome: process.env.RESEARCH_CODEX_HOME_2 || join(researchHome(), 'codex-home-2') }), claude: claudeStreamingModelCall, ...createProviders().calls };
const hosted = process.argv.includes('--hosted') ? process.argv[process.argv.indexOf('--hosted') + 1] : null;
if (hosted && !['merged', 'starter'].includes(hosted)) throw new Error('--hosted takes merged or starter');
const hostedArm = hosted ? await (async () => {
  const { createResearchJobs } = await import('../../research-jobs.mjs'), { createSourceClients } = await import('../../research-mcp.mjs');
  const { HOSTED_INSTRUCTIONS, offeredTools } = await import('../../research/hosted-mcp-server.mjs'), { hostedSourceIds } = await import('../../research/hosted-catalog.mjs');
  const { LEFT_OUT, hostedSurface, resolveSurfaceCall } = await import('../../research/hosted-surface.mjs'), { createStarterSession } = await import('../../research/mcp-starter.mjs');
  const { offered } = offeredTools(researchTools(createResearchJobs({ dbPath: join(scratch, 'hosted-research.sqlite') }), {}, createSourceClients()), hostedSourceIds());
  const reachable = new Set(offered.map(t => t.name).filter(name => !Object.hasOwn(LEFT_OUT, name))), merged = hostedSurface(offered), info = { serverInfo: { name: 'research', version: '1' } };
  const starter = () => {
    const session = createStarterSession(offered), ask = async message => (await session.handle({ jsonrpc: '2.0', id: 1, ...message }, info))[0]?.result;
    return { instructions: session.instructions, tools: async () => (await ask({ method: 'tools/list' })).tools, meta: new Set(['load_tools']), answer: async (name, args) => (await ask({ method: 'tools/call', params: { name, arguments: args } }))?.structuredContent ?? null, resolve: (name, args) => (name === 'call_tool' ? args?.name ?? null : name) };
  };
  return { reachable, serverFor: hosted === 'merged' ? () => ({ instructions: HOSTED_INSTRUCTIONS, tools: async () => merged, meta: new Set(), answer: async () => null, resolve: resolveSurfaceCall }) : starter };
})() : null;
const selected = ROUTING_CASES.filter(k => !only || only.has(k.id)).slice(0, limit), cases = hostedArm ? casesWithin(selected, hostedArm.reachable) : selected;
const evaluate = hostedArm ? options => runClientRoutingEval({ ...options, serverFor: hostedArm.serverFor }) : options => runRoutingEval({ ...options, tools });
// The envelope: what the provider says it ran (model and effort per call), not what was asked for.
const models = new Set(), efforts = new Set(), CONCURRENCY = 2;
const modelCall = (input, options = {}) => { efforts.add(options.effort ?? 'default'); return calls[provider](input, { ...options, onUsage: u => { if (u?.model) models.add(u.model); options.onUsage?.(u); } }); };
const binary = { codex: process.env.RESEARCH_CODEX_BIN || 'codex', codex2: process.env.RESEARCH_CODEX_BIN || 'codex', claude: process.env.RESEARCH_CLAUDE_BIN || 'claude' }[provider];
const cliVersion = (() => { try { return binary ? execFileSync(binary, ['--version'], { timeout: 10_000, encoding: 'utf8' }).trim() : null; } catch { return null; } })();
try {
  const { codeVersion } = await import('../../../research/learning/code-version.mjs'), { criticFingerprint } = await import('../../../research/learning/critic.mjs'), code = codeVersion(), runs = [];
  for (let run = 1; run <= repeat; run++) {
  if (repeat > 1) console.log(`\nrun ${run} of ${repeat}`);
  const started = Date.now();
  const report = await evaluate({ cases, modelCall, concurrency: CONCURRENCY, onCase: (k, r) => { const row = scoreRouting([k], [r]).rows[0]; console.log(`${r.error ? 'VOID' : row.tool_ok ? 'ok  ' : 'MISS'} ${k.id.padEnd(16)} → ${r.tool ?? '(no tool)'}${row.forbidden_called.length ? ` (forbidden: ${row.forbidden_called.join(', ')})` : ''}${r.error ? ` (${r.error.slice(0, 80)})` : ''}`); } });
  report.wall_ms = Date.now() - started;
  runs.push(report);
  const scored = answeredScore(report);
  console.log(`group accuracy ${scored.group_accuracy} · tool accuracy ${scored.tool_accuracy} over ${scored.routed} routed cases (${scored.void} void) · input tokens ${report.tokens.input ?? 'n/a'} (cached ${report.tokens.cached ?? 'n/a'}, written ${report.tokens.cache_write ?? 'n/a'}) · ${scored.input_per_correct_tool ?? 'n/a'} per correct · ${Math.round(report.wall_ms / 1000)} s`);
  }
  const report = runs.at(-1), repeats = summarizeRuns(runs);
  const envelope = { provider, models: [...models].sort(), efforts: [...efforts].sort(), cli_version: cliVersion, concurrency: CONCURRENCY, case_set_sha256: caseSetSha256(cases), cases: cases.length, critic_sha256: criticFingerprint().sha256 };
  const dir = join(researchHome(), 'evals');
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  const file = join(dir, `routing-${hosted ? `hosted-${hosted}-` : ''}${provider}-${new Date().toISOString().replace(/[:.]/g, '-')}.json`);
  writeFileSync(file, JSON.stringify({ provider, ...(hosted ? { surface: `hosted-${hosted}` } : {}), at: new Date().toISOString(), code, envelope, repeat, repeats, answered: answeredScore(report), ...report, runs: repeat > 1 ? runs : undefined }, null, 1), { mode: 0o600 });
  const scored = answeredScore(report);
  console.log(`\ngroup accuracy ${scored.group_accuracy} · tool accuracy ${scored.tool_accuracy} over ${scored.routed} routed cases (${scored.void} void)`);
  if (repeat > 1) console.log(`range over ${repeat} runs: tool accuracy ${repeats.tool_accuracy.min}–${repeats.tool_accuracy.max} · flipped: ${repeats.flipped.map(f => `${f.id} ${f.passed}/${f.of}`).join(', ') || 'none'}`);
  for (const p of report.confusion_pairs) console.log(`  ${p.count}× ${p.pair}  (${p.cases.join(', ')})`);
  console.log(`report: ${file}`);
} finally { desk.close(); cards.close(); rmSync(scratch, { recursive: true, force: true }); }

