#!/usr/bin/env node
// Repeatable top-k evidence check for the Company OS research packet.
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { performance } from 'node:perf_hooks';

const args = process.argv.slice(2);
const option = (name, fallback) => {
  const index = args.indexOf(name);
  if (index === -1) return fallback;
  if (!args[index + 1]) throw new Error(`${name} needs a value`);
  return args[index + 1];
};
const root = resolve(option('--root', '.'));
const packPath = resolve(option('--pack', 'docs/company-os/examples/agent-research-eval.v1.json'));
const backend = option('--backend', 'rg');
const limit = Number(option('--limit', '6'));
const judgeBin = option('--judge-bin', null);
const judgeMode = option('--judge-mode', 'rerank');
const cacheDir = option('--cache-dir', null);
if (!['auto', 'rg', 'zg'].includes(backend)) throw new Error('backend must be auto, rg, or zg');
if (!['rerank', 'research'].includes(judgeMode)) throw new Error('judge-mode must be rerank or research');
if (judgeMode === 'research' && !judgeBin) throw new Error('judge-mode research requires --judge-bin');
if (!Number.isInteger(limit) || limit < 1 || limit > 20) throw new Error('limit must be 1..20');
const pack = JSON.parse(readFileSync(packPath, 'utf8'));
if (pack.schema !== 'hsm.agent_research_eval.v1' || !Array.isArray(pack.cases)
  || !pack.cases.length || !Number.isFinite(pack.min_recall_at_k)) {
  throw new Error('invalid research evaluation pack');
}
const cli = resolve(import.meta.dirname, 'agent-research.mjs');
const cases = pack.cases.map((entry) => {
  if (typeof entry.question !== 'string' || !Array.isArray(entry.expected_paths)
    || !entry.expected_paths.length) throw new Error('invalid research evaluation case');
  const started = performance.now();
  const output = execFileSync(process.execPath,
    [cli, entry.question, '--root', root, '--backend', backend, '--limit', String(limit),
      ...(judgeBin ? ['--judge-bin', resolve(judgeBin)] : []),
      ...(judgeBin ? ['--judge-mode', judgeMode] : []),
      ...(cacheDir ? ['--cache-dir', resolve(cacheDir)] : [])],
    { encoding: 'utf8', timeout: 180_000, maxBuffer: 4 * 1024 * 1024 });
  const latencyMs = Math.round(performance.now() - started);
  const packet = JSON.parse(output);
  if (packet.schema !== 'hsm.agent_research.v2' || !Array.isArray(packet.results)) {
    throw new Error('research CLI returned an invalid packet');
  }
  const expected = new Set(entry.expected_paths);
  const rank = packet.results.findIndex((result) => expected.has(result.path)) + 1;
  return { question: entry.question, expected_paths: entry.expected_paths, rank: rank || null,
    hit: rank > 0, latency_ms: latencyMs, packet_bytes: Buffer.byteLength(output),
    backend: packet.backend, previewed_files: packet.discovery?.previewed_files ?? null };
});
const latencies = cases.map((entry) => entry.latency_ms).sort((a, b) => a - b);
const percentile = (value) => latencies[Math.ceil(value * latencies.length) - 1];
const recall = cases.filter((entry) => entry.hit).length / cases.length;
const report = { schema: 'hsm.agent_research_eval_result.v1', backend, limit,
  judge: judgeBin ? `external_${judgeMode}` : 'lexical',
  ...(judgeBin ? { judge_id: process.env.AGENT_RESEARCH_JUDGE_ID ?? null } : {}),
  recall_at_k: recall, min_recall_at_k: pack.min_recall_at_k,
  retrieval_gate_passed: recall >= pack.min_recall_at_k,
  latency_ms: { p50: percentile(0.5), p95: percentile(0.95) }, cases };
process.stdout.write(`${JSON.stringify(report, null, 2)}\n`);
if (args.includes('--gate') && !report.retrieval_gate_passed) process.exitCode = 1;
