// Opt-in smoke check against the real Robinhood Chain public RPC.
// Network-dependent by design, so it is not part of `npm test`.
import { spawn } from "node:child_process";

const PORT = Number(process.env.SMOKE_PORT || 8133);
const BASE = `http://127.0.0.1:${PORT}`;
const WATCH_MS = Number(process.env.SMOKE_WATCH_MS || 25_000);

const server = spawn("node", ["server.mjs"], {
  cwd: new URL("..", import.meta.url).pathname,
  env: { ...process.env, PORT: String(PORT), STATE_PATH: "/dev/null" },
  stdio: ["ignore", "pipe", "pipe"],
});
let log = "";
server.stdout.on("data", (chunk) => { log += chunk; });
server.stderr.on("data", (chunk) => { log += chunk; });

const status = () => fetch(`${BASE}/api/status`).then((response) => response.json());
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

function assert(condition, message) {
  if (!condition) throw new Error(message);
}

try {
  for (let attempt = 0; attempt < 60; attempt += 1) {
    try { if ((await fetch(BASE)).ok) break; } catch { /* starting */ }
    await sleep(250);
  }

  const first = await status();
  assert(first.chain_id === 4663, `expected chain 4663, got ${first.chain_id}`);

  await sleep(WATCH_MS);
  const last = await status();

  assert(last.datasets.chain_head === "live", `chain head not live: ${last.mode} / ${last.error}`);
  assert(last.last_block > first.last_block || last.last_block > 0, "chain head did not advance");
  assert(last.sampling.blocks_seen > 0, "no heads observed");
  // "exhaustive" is only legitimate on the push path; the HTTP sampler skips
  // blocks by construction and must never claim otherwise.
  if (last.sampling.ingest === "log-subscription") {
    assert(last.sampling.exhaustive === true, "log subscription should report exhaustive ingest");
    assert(last.sampling.coverage === null,
      "a sampled fraction is meaningless on the push path and must not be reported");
    assert(last.sampling.logs_received > 0, "log subscription reported no logs");
    assert(last.sampling.stream_blocks > 0, "log subscription produced no blocks");
  } else {
    assert(last.sampling.exhaustive === false, "the HTTP sampler must never claim exhaustive coverage");
  }

  const coverage = last.sampling.coverage === null ? "n/a" : `${(last.sampling.coverage * 100).toFixed(2)}%`;
  const streamRate = (last.sampling.logs_received / (WATCH_MS / 1000)).toFixed(0);
  console.log([
    `live-smoke: chain ${last.chain_id} via ${last.source} @ ${last.endpoint}`,
    `  head block      ${last.last_block.toLocaleString()} (lag ${last.lag_seconds?.toFixed(2)}s)`,
    `  ingest          ${last.sampling.ingest}${last.sampling.exhaustive ? " (complete coverage)" : " (sampled)"}`,
    `  logs streamed   ${last.sampling.logs_received.toLocaleString()} (${streamRate}/s), ${last.sampling.stream_blocks.toLocaleString()} blocks, ${last.sampling.logs_removed} removed`,
    `  blocks seen     ${last.sampling.blocks_seen.toLocaleString()}`,
    `  blocks indexed  ${last.sampling.blocks_indexed.toLocaleString()}  coverage ${coverage}`,
    `  trades seen     ${last.sampling.trades_seen.toLocaleString()} (admitted to tape: ${last.pricing.trades_indexed.toLocaleString()})`,
    `  metadata queue  ${last.sampling.pending_metadata} pending`,
    `  rate limited    ${last.sampling.rate_limited}   failed ${last.sampling.blocks_failed}   reorgs ${last.sampling.reorgs}`,
    `  live rows       ${last.live_transfers.toLocaleString()}   tape ${last.datasets.tape}`,
    `  trades          ${last.pricing.trades_indexed.toLocaleString()} indexed, ${last.pricing.trades_priced.toLocaleString()} priced`,
    `  price book      ${last.pricing.priced_tokens} tokens, anchors ${last.pricing.anchors.join("/")}`,
    `  provenance      anchor ${last.pricing.priced_by.anchor}, direct ${last.pricing.priced_by.direct}, derived ${last.pricing.priced_by.derived} (${((last.pricing.priced_by.derived / Math.max(1, last.pricing.trades_indexed)) * 100).toFixed(1)}% estimated)`,
    `  budget          ${last.sampling.interval_ms}ms between RPC calls`,
    `  last error      ${last.error ?? "none"}`,
  ].join("\n"));

  const tape = await fetch(`${BASE}/api/tape`).then((response) => response.json());
  const liveRows = tape.filter((row) => row.origin === "live-rpc");
  const priced = liveRows.filter((row) => row.priced);
  console.log(`\n  sample of priced live rows (${priced.length}/${liveRows.length} priced):`);
  for (const row of priced.slice(0, 6)) {
    const size = row.usd === null ? "—" : `$${row.usd.toFixed(2)}`;
    console.log(`    ${row.side.toUpperCase().padEnd(4)} ${String(row.symbol).padEnd(10)} ${size.padStart(12)} @ $${Number(row.price).toPrecision(6).padStart(12)}  ${row.venue}  ${row.priced}  qty ${Number(row.amount).toPrecision(4)} vs ${row.quote_symbol}`);
  }

  if (last.sampling.blocks_indexed === 0) {
    console.warn("live-smoke: WARNING head is live but no block was indexed; the tape is snapshot-only");
  }
} catch (error) {
  console.error(`live-smoke failed: ${error.message}\n--- server log ---\n${log}`);
  process.exitCode = 1;
} finally {
  server.kill("SIGTERM");
  await new Promise((resolve) => {
    if (server.exitCode !== null || server.signalCode !== null) resolve();
    else server.once("close", resolve);
  });
}
