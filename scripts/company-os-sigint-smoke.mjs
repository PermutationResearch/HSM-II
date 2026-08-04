#!/usr/bin/env node

import { spawn } from "node:child_process";
import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const binary = path.resolve(root, process.env.HSM_CONSOLE_BIN || "target/debug/hsm_console");

function delay(milliseconds) {
  return new Promise((resolve) => setTimeout(resolve, milliseconds));
}

async function unusedPort() {
  const server = net.createServer();
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  const port = server.address().port;
  await new Promise((resolve) => server.close(resolve));
  return port;
}

async function waitUntilReady(port, child) {
  const deadline = Date.now() + 20_000;
  while (Date.now() < deadline) {
    if (child.exitCode !== null) throw new Error(`hsm_console exited before readiness: ${child.exitCode}`);
    try {
      const response = await fetch(`http://127.0.0.1:${port}/api/health`);
      if (response.ok) return;
    } catch {
      // Startup is still in progress.
    }
    await delay(100);
  }
  throw new Error("hsm_console did not become ready within 20 seconds");
}

if (!fs.existsSync(binary)) {
  throw new Error(`missing ${binary}; build hsm_console or set HSM_CONSOLE_BIN`);
}

const port = await unusedPort();
let logs = "";
const child = spawn(binary, ["--host", "127.0.0.1", "--port", String(port)], {
  cwd: root,
  env: {
    ...process.env,
    HSM_COMPANY_OS_IGNORE_ENV_FILES: "1",
    HSM_COMPANY_OS_ALLOW_DEGRADED: "1",
    RUST_LOG: "info",
  },
  stdio: ["ignore", "pipe", "pipe"],
});
child.stdout.on("data", (chunk) => { logs += chunk; });
child.stderr.on("data", (chunk) => { logs += chunk; });

let socket;
try {
  await waitUntilReady(port, child);
  socket = net.createConnection({ host: "127.0.0.1", port });
  await new Promise((resolve, reject) => {
    socket.once("connect", resolve);
    socket.once("error", reject);
  });
  socket.write(
    "POST /api/console/anti-sycophancy HTTP/1.1\r\n"
      + `Host: 127.0.0.1:${port}\r\n`
      + "Content-Type: application/json\r\n"
      + "Content-Length: 100000\r\n"
      + "Connection: keep-alive\r\n\r\n"
      + '{"proposition":"request intentionally held open mid-stream',
  );
  await delay(100);
  const signalAt = Date.now();
  child.kill("SIGINT");
  const exit = await Promise.race([
    new Promise((resolve) => child.once("exit", (code, signal) => resolve({ code, signal }))),
    delay(5_000).then(() => ({ timeout: true })),
  ]);
  if (exit.timeout) throw new Error("hsm_console did not exit within the five-second SIGINT bound");
  const elapsedMs = Date.now() - signalAt;
  if (exit.code !== 0) throw new Error(`hsm_console SIGINT exit was code=${exit.code} signal=${exit.signal}`);
  if (!logs.includes("Company OS SIGINT received")) {
    throw new Error("hsm_console did not log the constitutional SIGINT cancellation boundary");
  }
  process.stdout.write(`${JSON.stringify({
    schema: "company-os.sigint-smoke.v1",
    passed: true,
    active_request: "held_open_mid_stream",
    exit_code: exit.code,
    elapsed_ms: elapsedMs,
  }, null, 2)}\n`);
} finally {
  socket?.destroy();
  if (child.exitCode === null) child.kill("SIGKILL");
}
