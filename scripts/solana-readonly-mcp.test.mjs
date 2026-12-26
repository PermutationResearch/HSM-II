import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { fileURLToPath } from "node:url";
import test from "node:test";

const serverPath = fileURLToPath(new URL("./solana-readonly-mcp.mjs", import.meta.url));
const fixturePath = fileURLToPath(new URL("./fixtures/solana-rpc-mock.mjs", import.meta.url));
const address = "9WzDXwBbmkg8ZTbNMqUxvQRAyrZzDsGYdLVL9zYtAWWM";
const signature = "5".repeat(88);

test("MCP exposes only public Solana reads with bounded evidence", { timeout: 5000 }, async () => {
  const child = spawn(process.execPath, ["--import", fixturePath, serverPath], {
    stdio: ["pipe", "pipe", "pipe"],
  });
  let trace = "";
  child.stderr.setEncoding("utf8").on("data", (chunk) => (trace += chunk));
  const pending = new Map();
  child.on("exit", (code) => {
    for (const waiter of pending.values()) waiter.reject(new Error(`MCP server exited ${code}`));
    pending.clear();
  });
  let buffer = "";
  child.stdout.on("data", (chunk) => {
    buffer += chunk.toString();
    while (buffer.includes("\n")) {
      const index = buffer.indexOf("\n");
      const line = buffer.slice(0, index);
      buffer = buffer.slice(index + 1);
      const message = JSON.parse(line);
      pending.get(message.id)?.resolve(message);
      pending.delete(message.id);
    }
  });
  let id = 0;
  const send = (method, params = {}) =>
    new Promise((resolve, reject) => {
      const next = ++id;
      pending.set(next, { resolve, reject });
      child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", id: next, method, params })}\n`);
    });
  try {
    const init = await send("initialize", { protocolVersion: "2025-06-18" });
    assert.equal(init.result.serverInfo.name, "company-os-solana-readonly");
    const listed = await send("tools/list");
    assert.deepEqual(
      listed.result.tools.map((tool) => tool.name),
      ["solana_wallet_balances", "solana_recent_signatures", "solana_transaction"],
    );
    const balance = await send("tools/call", {
      name: "solana_wallet_balances",
      arguments: { address },
    });
    const snapshot = JSON.parse(balance.result.content[0].text);
    assert.equal(snapshot.sol.amount, "2.000000001");
    assert.equal(snapshot.tokens[0].amount, "1.5");
    const history = await send("tools/call", {
      name: "solana_recent_signatures",
      arguments: { address, limit: 1 },
    });
    assert.equal(JSON.parse(history.result.content[0].text).signatures[0].signature, signature);
    const tx = await send("tools/call", {
      name: "solana_transaction",
      arguments: { signature },
    });
    assert.equal(JSON.parse(tx.result.content[0].text).solBalanceChanges[0].lamports, -5000);
    const invalid = await send("tools/call", {
      name: "solana_wallet_balances",
      arguments: { address: "invalid" },
    });
    assert.equal(invalid.result.isError, true);
    // RPC traces and responses use independent pipes. Drain both before
    // counting calls, including the reads for both token programs.
    const closed = once(child, "close");
    child.stdin.end();
    assert.deepEqual(await closed, [0, null]);
    const calls = Array.from(trace.matchAll(/^rpc:(.+)$/gm), (match) => match[1]);
    assert.deepEqual(
      calls.sort(),
      [
        "getBalance",
        "getSignaturesForAddress",
        "getTokenAccountsByOwner",
        "getTokenAccountsByOwner",
        "getTransaction",
      ],
      "invalid input must not reach RPC",
    );
  } finally {
    if (child.exitCode === null) child.kill();
  }
});
