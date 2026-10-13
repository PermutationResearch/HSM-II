// Rebuilds a capture database's fill projection with the current decoder.
//
//   node reprice-cli.mjs [--db runtime/capture.sqlite] [--dry-run] [--force]
//
// --dry-run replays and reports without writing; --force rebuilds even when
// the database already carries the current decoder version. Safe to run beside
// a live server: each batch of blocks is one SQLite transaction and the raw
// events are never touched. The live server keeps its in-memory tape until it
// restarts, when it performs this same rebuild itself if the version moved.
import { repriceCapture } from "./reprice.mjs";

const args = process.argv.slice(2);
const flag = (name) => args.includes(name);
const option = (name) => { const index = args.indexOf(name); return index === -1 ? null : args[index + 1] ?? null; };

// The server module is imported for its ingest functions only: no RPC
// session, no capture writer of its own, no listener.
process.env.RPC_DISABLED = "1";
process.env.RPC_WS_URL = "";
process.env.CAPTURE_DB_PATH = "";
const server = await import("./server.mjs");
const { CaptureStore } = await import("./capture-store.mjs");

const path = option("--db") || new URL("./runtime/capture.sqlite", import.meta.url).pathname;
const store = new CaptureStore({ path, chainId: server.EXPECTED_CHAIN_ID });
try {
  const started = performance.now();
  const result = await repriceCapture({
    store,
    decoderVersion: server.DECODER_VERSION,
    tradesFromLogs: server.tradesFromLogs,
    rememberMetadata: server.rememberMetadata,
    tokenMetadata: server.tokenMetadata,
    priceBook: server.priceBook,
    swapTopics: server.SWAP_TOPICS,
    force: flag("--force"),
    dryRun: flag("--dry-run"),
    log: (line) => process.stderr.write(`${line}\n`),
  });
  console.log(JSON.stringify({ db: path, seconds: +((performance.now() - started) / 1000).toFixed(2), ...result }, null, 2));
} finally {
  store.close();
}
process.exit(0);
