#!/usr/bin/env node

import { spawn } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";

const root = resolve(import.meta.dirname, "..");
const codex =
  process.env.CODEX_DESKTOP_BINARY ??
  "/Applications/ChatGPT.app/Contents/Resources/codex";
const stateDir = mkdtempSync(join(tmpdir(), "hsm-codex-mcp-injection-"));
const child = spawn(
  codex,
  ["app-server", "--stdio", "-c", `sqlite_home=${JSON.stringify(stateDir)}`],
  { cwd: "/", stdio: ["pipe", "pipe", "pipe"] },
);

let nextId = 1;
const pending = new Map();
const stderr = [];

function request(method, params) {
  const id = nextId++;
  child.stdin.write(`${JSON.stringify({ id, method, params })}\n`);
  return new Promise((resolveRequest, rejectRequest) => {
    const timer = setTimeout(() => {
      pending.delete(id);
      rejectRequest(new Error(`timed out waiting for ${method}`));
    }, 30_000);
    pending.set(id, {
      resolve(value) {
        clearTimeout(timer);
        resolveRequest(value);
      },
      reject(error) {
        clearTimeout(timer);
        rejectRequest(error);
      },
    });
  });
}

createInterface({ input: child.stdout }).on("line", (line) => {
  let message;
  try {
    message = JSON.parse(line);
  } catch {
    return;
  }
  if (message.id === undefined || !pending.has(message.id)) return;
  const waiter = pending.get(message.id);
  pending.delete(message.id);
  if (message.error) waiter.reject(new Error(JSON.stringify(message.error)));
  else waiter.resolve(message.result);
});

createInterface({ input: child.stderr }).on("line", (line) => {
  stderr.push(line);
  if (stderr.length > 20) stderr.shift();
});

child.once("exit", (code, signal) => {
  const detail = stderr.length ? `: ${stderr.join(" | ")}` : "";
  const error = new Error(
    `Codex app-server exited before verification (code=${code}, signal=${signal})${detail}`,
  );
  for (const waiter of pending.values()) waiter.reject(error);
  pending.clear();
});

try {
  await request("initialize", {
    clientInfo: { name: "hsm-company-os-injection-verifier", version: "1" },
    capabilities: { experimentalApi: true },
  });
  const started = await request("thread/start", { cwd: root, ephemeral: true });
  const threadId = started.thread.id;
  const status = await request("mcpServerStatus/list", {
    threadId,
    detail: "toolsAndAuthOnly",
  });
  const companyOs = status.data.find((server) => server.name === "company-os");
  if (!companyOs) throw new Error("company-os is absent from the thread MCP registry");

  const callableTools = Object.keys(companyOs.tools ?? {})
    .filter((name) => name.startsWith("company_os_"))
    .sort();
  const requiredTools = ["company_os_health", "company_os_delegate_subagent"];
  const missingTools = requiredTools.filter((name) => !callableTools.includes(name));
  if (missingTools.length > 0) {
    throw new Error(
      `required callable Company OS tools are absent: ${missingTools.join(", ")}`,
    );
  }

  const call = await request("mcpServer/tool/call", {
    threadId,
    server: "company-os",
    tool: "company_os_health",
    arguments: {},
  });
  const text = call.content?.find((item) => item.type === "text")?.text;
  if (!text) throw new Error("company_os_health returned no text result");
  const health = JSON.parse(text);
  if (health.error) {
    throw new Error(`company_os_health failed: ${health.error}: ${health.message ?? ""}`);
  }

  console.log(
    JSON.stringify(
      {
        schema: "hsm.codex_company_os_injection.v1",
        codex_binary: codex,
        callable_company_os_tool_count: callableTools.length,
        delegate_subagent_exposed: callableTools.includes("company_os_delegate_subagent"),
        required_tools: requiredTools,
        service: health.service,
        postgres_ok: health.postgres_ok,
        worker_supervision: health.worker_supervision,
      },
      null,
      2,
    ),
  );
} finally {
  child.stdin.end();
  child.kill("SIGTERM");
  rmSync(stateDir, { recursive: true, force: true });
}
