#!/usr/bin/env node
// Run from web/company-console with its existing register-tsconfig-paths loader.
// This measures the actual exported parser and an awaitable fixture writer, not a release gate.
import { readFile, statfs } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import { arch, cpus, platform, release } from 'node:os';
import { fileURLToPath } from 'node:url';
import { setTimeout as delay } from 'node:timers/promises';

import { persistEvidenceArtifact } from './runner.mjs';

const root = new URL('../../', import.meta.url);
const minimumFreeBytes = 64 * 1024 ** 2;
const fixtures = Object.freeze([
  { name: 'small', events: 128, pieceChars: 64, writerDelayMs: 0 },
  { name: 'large', events: 4096, pieceChars: 64, writerDelayMs: 0 },
  { name: 'slow_writer', events: 256, pieceChars: 64, writerDelayMs: 1 },
]);
const sourceFiles = [
  'scripts/execution-contracts/streaming-baseline.mjs',
  'web/company-console/scripts/register-tsconfig-paths.mjs',
  'web/company-console/app/lib/agent-chat-stream-llm.ts',
  'web/company-console/app/lib/agent-chat-provider.mjs',
  'web/company-console/app/lib/runtime-value-predicates.mjs',
  'web/company-console/app/lib/agent-chat-stream-limits.ts',
  'web/company-console/app/lib/agent-chat-server.ts',
  'web/company-console/package.json',
];
const sha256 = value => createHash('sha256').update(value).digest('hex');
const pieceAt = (index, chars) => `${index.toString(16).padStart(4, '0')}:${'x'.repeat(chars - 5)}`;
const backend = { provider: 'sglang', baseUrl: 'http://fixture.invalid/v1', model: 'fixture-model', apiKey: 'synthetic-only' };

async function hashes() {
  return Object.fromEntries(await Promise.all(sourceFiles.map(async path => [path, sha256(await readFile(new URL(path, root)))])));
}

async function requireReserve() {
  const disk = await statfs(fileURLToPath(root));
  const freeBytes = Number(disk.bavail) * Number(disk.bsize);
  if (freeBytes < minimumFreeBytes) throw new Error('64 MiB disk reserve unavailable; measurement not started');
  return freeBytes;
}

async function measure(streamAgentChat, fixture) {
  let produced = 0, delivered = 0, wireBytes = 0, outputBytes = 0, writes = 0;
  let maxBacklog = 0, firstDeltaMs = null, sourceClosed = false, sourceCancelled = false;
  let sequenceCorrect = true, shapeCorrect = true;
  let peakRss = 0, peakHeap = 0, samples = 0;
  const beforeMemory = process.memoryUsage();
  const sample = () => {
    const memory = process.memoryUsage();
    samples += 1;
    peakRss = Math.max(peakRss, memory.rss);
    peakHeap = Math.max(peakHeap, memory.heapUsed);
    maxBacklog = Math.max(maxBacklog, produced - delivered);
  };
  const expectedHash = createHash('sha256');
  for (let i = 0; i < fixture.events; i++) expectedHash.update(pieceAt(i, fixture.pieceChars));
  const expectedSha256 = expectedHash.digest('hex');
  const stream = new ReadableStream({
    pull(controller) {
      if (produced === fixture.events) { sourceClosed = true; controller.close(); return; }
      const text = pieceAt(produced, fixture.pieceChars);
      const chunk = new TextEncoder().encode(`data: ${JSON.stringify({ choices: [{ delta: { content: text } }] })}\n\n`);
      wireBytes += chunk.byteLength;
      if (wireBytes > 512 * 1024) { controller.error(new Error('fixture wire budget exceeded')); return; }
      produced += 1;
      controller.enqueue(chunk);
      sample();
    },
    cancel() { sourceCancelled = true; },
  }, { highWaterMark: 1 });
  let fetchCalls = 0;
  globalThis.fetch = async (url, init) => {
    if (String(url) !== 'http://fixture.invalid/v1/chat/completions' || init?.method !== 'POST' || fetchCalls++) {
      throw new Error('unexpected fixture fetch; real network prohibited');
    }
    return new Response(stream, { status: 200, headers: { 'content-type': 'text/event-stream' } });
  };
  const started = performance.now();
  sample();
  let full;
  try {
    full = await streamAgentChat({ backend, messages: [{ role: 'user', content: 'synthetic measurement' }],
      maxTokens: fixture.events * 32, temperature: 0,
      write: async event => {
        writes += 1;
        firstDeltaMs ??= performance.now() - started;
        shapeCorrect &&= event.type === 'stream_event' && event.event === 'text_delta';
        sequenceCorrect &&= event.text === pieceAt(delivered, fixture.pieceChars);
        sample();
        if (fixture.writerDelayMs) await delay(fixture.writerDelayMs);
        outputBytes += Buffer.byteLength(event.text ?? '');
        delivered += 1;
        sample();
      },
    });
    const elapsedMs = performance.now() - started;
    sample();
    return { ...fixture, elapsedMs, firstDeltaMs, fetchCalls, producedEvents: produced, deliveredEvents: delivered,
      wireBytes, outputBytes, maxProducedMinusDelivered: maxBacklog,
      correctness: { sequence: sequenceCorrect, eventShape: shapeCorrect, eventCount: writes === fixture.events,
        fullText: sha256(full) === expectedSha256, sourceCompleted: sourceClosed || sourceCancelled,
        readerReleased: !stream.locked },
      outputSha256: sha256(full), expectedSha256,
      memory: { samples, before: { rss: beforeMemory.rss, heapUsed: beforeMemory.heapUsed },
        sampledPeak: { rss: peakRss, heapUsed: peakHeap } } };
  } finally {
    // Production owns the reader. On an unlocked unfinished source, finish the
    // fixture explicitly. A retained production reader lock is reported, not hidden.
    if (!stream.locked && !sourceClosed && !sourceCancelled) await stream.cancel();
    globalThis.fetch = async () => { throw new Error('fetch outside active fixture prohibited'); };
  }
}

async function main() {
  const args = process.argv.slice(2);
  if (args.length && (args.length !== 2 || args[0] !== '--phase' || !['before', 'after'].includes(args[1]))) {
    throw new Error('Usage: streaming-baseline.mjs [--phase before|after]');
  }
  const freeBytes = await requireReserve();
  const sourcesBefore = await hashes();
  const originalFetch = globalThis.fetch;
  const host = { platform: platform(), release: release(), arch: arch(), cpuModel: cpus()[0]?.model, cpuCount: cpus().length,
    node: process.version, executable: process.execPath };
  const report = { schema: 'hsm.streaming_baseline.v1', evidenceKind: 'synthetic_provider_actual_console_parser',
    releaseAuthority: false, phase: args[1] ?? 'baseline', startedAt: new Date().toISOString(),
    host, hostSha256: sha256(JSON.stringify(host)), fixtureSha256: sha256(JSON.stringify(fixtures)),
    resources: { freeBytes, minimumFreeBytes }, sourcesBefore, cases: [],
    limitations: [
      'One fixed-order sample per fixture; cold/JIT/load effects prevent performance improvement claims.',
      'Sampled memory includes Node, imports, instrumentation and fixture work; not continuous peak or leak proof.',
      'Synthetic pull-based fetch with highWaterMark 1; backlog excludes real socket, provider and UI queues.',
      'Selected source snapshots only, not complete dependency/build provenance or a filesystem freeze.',
      'Not Rust EventSink, terminal durability, full streaming qualification, rollout or release authority.',
    ] };
  try {
    globalThis.fetch = async () => { throw new Error('real network prohibited during import'); };
    const { streamAgentChat } = await import(new URL('web/company-console/app/lib/agent-chat-stream-llm.ts', root));
    for (const fixture of fixtures) {
      await requireReserve();
      globalThis.gc?.();
      const baseline = process.memoryUsage();
      const result = await measure(streamAgentChat, fixture);
      globalThis.gc?.();
      const retained = process.memoryUsage();
      result.memory.postGc = typeof globalThis.gc === 'function'
        ? { rssDelta: retained.rss - baseline.rss, heapUsedDelta: retained.heapUsed - baseline.heapUsed }
        : { unavailable: 'Run Node with --expose-gc for post-GC deltas' };
      report.cases.push(result);
    }
  } finally { globalThis.fetch = originalFetch; }
  report.sourcesAfter = await hashes();
  report.sourceCoherent = JSON.stringify(sourcesBefore) === JSON.stringify(report.sourcesAfter);
  report.observedContractsPass = report.sourceCoherent && report.cases.every(row => Object.values(row.correctness).every(Boolean));
  report.finishedAt = new Date().toISOString();
  const evidenceDirectory = fileURLToPath(new URL('../../docs/company-os/evidence/execution-contracts/', import.meta.url));
  const artifact = await persistEvidenceArtifact(report, evidenceDirectory);
  console.error(`streaming-baseline evidence: ${artifact.path} sha256=${artifact.sha256}`);
  console.log(JSON.stringify(report, null, 2));
  process.exitCode = report.observedContractsPass ? 0 : 1;
}

await main();
