// The live server against a local fake chain (no network):
//  - an upstream WebSocket that goes silent without closing is replaced;
//  - one reorged block announced by hundreds of removed:true logs costs one rollback.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import { startFakeChain, blockHash } from "./fake-chain.mjs";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const dir = mkdtempSync(join(tmpdir(), "upstream-resilience-"));
const fake = await startFakeChain({ head: 5_000 });
const port = 20_000 + Math.floor(Math.random() * 20_000);
const base = `http://127.0.0.1:${port}`;
const child = spawn(process.execPath, ["server.mjs"], {
  cwd: root,
  env: { ...process.env, PORT: String(port), HOST: "127.0.0.1", RPC_HTTP_URL: fake.url, RPC_WS_URL: fake.wsUrl, CAPTURE_DB_PATH: "",
    ISSUER_REGISTRY_PATH: "", OFFICIAL_STOCK_CACHE_PATH: "", OFFICIAL_STOCK_SEED_PATH: "", STATE_PATH: join(dir, "state.json"), PARTICIPANTS_PATH: join(dir, "p.sqlite"),
    PLATFORM_SESSION_SECRET: "z".repeat(64), ORACLE_ENABLED: "0", UPSTREAM_SILENCE_MS: "5000", API_CACHE_MS: "0", HEAD_TRACKER: "0", DEMO_MODE: "0" },
  stdio: ["ignore", "pipe", "pipe"],
});
let output = "";
child.stdout.on("data", (c) => { output += c; });
child.stderr.on("data", (c) => { output += c; });
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const status = async () => (await fetch(`${base}/api/status`)).json();
async function until(check, label, ms = 20_000) {
  const started = Date.now();
  while (Date.now() - started < ms) { if (await check()) return; await sleep(100); }
  throw new Error(`timed out: ${label}\n${output.slice(-2000)}`);
}

try {
  await until(async () => { try { return (await fetch(`${base}/api/status`)).ok; } catch { return false; } }, "server start");
  await until(() => fake.subscribed("logs") && fake.subscribed("newHeads"), "upstream subscriptions");
  assert.equal(fake.chain.connections, 1);

  // 1. Heads flow, then a reorged block announces itself with 300 removed copies of its logs.
  for (let n = 5_001; n <= 5_010; n++) fake.pushHead(n);
  const removed = (i) => ({ address: "0x" + "11".repeat(20), topics: ["0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef"], data: "0x",
    blockNumber: "0x138a", blockHash: blockHash(0xdead), transactionHash: blockHash(i + 1), logIndex: `0x${i.toString(16)}`, removed: true });
  for (let i = 0; i < 300; i++) fake.pushLog(removed(i));
  await until(async () => (await status()).sampling?.removed_logs_coalesced === 299, "removed logs coalesced");
  const sampled = (await status()).sampling;
  assert.equal(sampled.removed_logs_coalesced, 299, "299 of 300 removal notices for one block hash cost no rollback");

  // 2. The provider stops sending anything but keeps the socket open.
  const before = fake.chain.connections;
  await until(() => fake.chain.connections > before, "watchdog reconnect after upstream silence", 20_000);
  await until(async () => (await status()).sampling?.upstream_silences >= 1, "silence counted in status");
  await until(() => fake.subscribed("newHeads"), "resubscribed after reconnect");
  assert.equal(child.exitCode, null, "the server stayed up");
  console.log("upstream-resilience: silent upstream replaced by the watchdog; a removed-log storm for one block coalesces to one rollback");
} finally {
  child.kill("SIGTERM");
  await fake.close();
}
