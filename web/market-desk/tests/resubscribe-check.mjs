// Opt-in network check: the provider refuses the log subscription once; the
// indexer must keep the tape moving by sampling the head, then win the
// subscription back. Reproduces the 2026-09-05 incident where a refusal froze
// the tape for two hours with no error counted.
//   npm run smoke:resubscribe
import { spawn } from "node:child_process";

const RELAY_PORT = 8199, PORT = 8126, BASE = `http://127.0.0.1:${PORT}`;
const assert = (c, m) => { if (!c) throw new Error(m); };
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const status = async () => (await fetch(`${BASE}/api/status`)).json();

const relay = spawn("node", ["tests/ws-relay.mjs"], { env: { ...process.env, RELAY_PORT: String(RELAY_PORT), RELAY_REFUSE_LOGS: "1" }, stdio: ["ignore", "pipe", "pipe"] });
await sleep(700);
const server = spawn("node", ["server.mjs"], { env: { ...process.env, PORT: String(PORT), RPC_WS_URL: `ws://127.0.0.1:${RELAY_PORT}`, LOG_RESUBSCRIBE_MS: "4000", CAPTURE_DB_PATH: "", ORACLE_ENABLED: "0" }, stdio: ["ignore", "pipe", "pipe"] });
let log = ""; server.stdout.on("data", (c) => { log += c; }); server.stderr.on("data", (c) => { log += c; });
try {
  for (let i = 0; i < 60; i += 1) { try { if ((await fetch(BASE)).ok) break; } catch {} await sleep(500); }
  let sawSampler = false, samplerProgress = false, resubscribed = false, first = null;
  const started = Date.now();
  while (Date.now() - started < 90_000) {
    const s = await status();
    const q = s.sampling;
    if (q.ingest === "http-sampler") {
      sawSampler = true;
      if (first === null) first = q.blocks_indexed;
      else if (q.blocks_indexed > first) samplerProgress = true;
    }
    if (q.ingest === "log-subscription" && q.log_resubscribe_attempts >= 1) { resubscribed = true; break; }
    await sleep(1500);
  }
  assert(sawSampler, `indexer never fell back to the sampler after the refusal; log:\n${log.slice(-800)}`);
  assert(samplerProgress, `sampler did not index any head block while the subscription was refused; log:\n${log.slice(-800)}`);
  assert(resubscribed, `log subscription was not won back within 90s; log:\n${log.slice(-800)}`);
  const s = await status();
  console.log(`resubscribe-check: refusal -> sampler kept indexing (${s.sampling.blocks_indexed} blocks) -> resubscribed after ${s.sampling.log_resubscribe_attempts} attempt(s); ingest=${s.sampling.ingest} passed`);
} finally {
  server.kill("SIGTERM"); relay.kill("SIGTERM");
}
