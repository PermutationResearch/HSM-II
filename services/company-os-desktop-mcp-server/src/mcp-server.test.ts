import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { createInterface } from "node:readline";
import test from "node:test";

const COMPANY_ID = "00000000-0000-4000-8000-000000000001";
const RUN_ID = "00000000-0000-4000-8000-000000000002";
const ADAPTER_ID = "00000000-0000-4000-8000-000000000003";

test("stdio discovery exposes exactly the isolated observe and computer tools", async () => {
  const child = spawn(process.execPath, [new URL("./mcp-server.js", import.meta.url).pathname], {
    env: {
      ...process.env,
      HSM_COMPANY_DESKTOP_API_BASE: "http://127.0.0.1:3847",
      HSM_COMPANY_API_BEARER_TOKEN: "transport-secret",
      HSM_COMPANY_ID: COMPANY_ID,
      HSM_COMPANY_PRINCIPAL_COMPANY_ID: COMPANY_ID,
      HSM_COMPANY_PRINCIPAL_TOKEN: "principal-secret",
      HSM_COMPANY_DESKTOP_RUN_ID: RUN_ID,
      HSM_COMPANY_DESKTOP_RUN_GRANT: "run-grant",
      HSM_COMPANY_DESKTOP_RUN_GRANT_SIGNATURE: "run-signature",
      HSM_COMPANY_DESKTOP_ADAPTER_ID: ADAPTER_ID,
      HSM_COMPANY_DESKTOP_ADAPTER_GENERATION: "7",
      HSM_COMPANY_DESKTOP_ADAPTER_HEALTHY: "1",
    },
    stdio: ["pipe", "pipe", "pipe"],
  });
  const lines = createInterface({ input: child.stdout });
  try {
    const messages: any[] = [];
    lines.on("line", (line) => messages.push(JSON.parse(line)));
    child.stdin.write(`${JSON.stringify({
      jsonrpc: "2.0",
      id: 1,
      method: "initialize",
      params: {
        protocolVersion: "2024-11-05",
        capabilities: {},
        clientInfo: { name: "surface-test", version: "1.0.0" },
      },
    })}\n`);

    while (!messages.some((message) => message.id === 1)) await once(lines, "line");
    child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized" })}\n`);
    child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", id: 2, method: "tools/list", params: {} })}\n`);
    while (!messages.some((message) => message.id === 2)) await once(lines, "line");

    const listed = messages.find((message) => message.id === 2);
    assert.deepEqual(
      listed.result.tools.map((tool: { name: string }) => tool.name).sort(),
      ["company_os_desktop_computer", "company_os_desktop_observe"],
    );
    assert.equal(listed.result.tools.every((tool: any) => tool.inputSchema.additionalProperties === false), true);
  } finally {
    if (child.exitCode === null) {
      child.kill();
      await once(child, "exit");
    }
    lines.close();
  }
});

test("stdio process fails closed before connecting when adapter health is not configured", async () => {
  const child = spawn(process.execPath, [new URL("./mcp-server.js", import.meta.url).pathname], {
    env: {
      ...process.env,
      HSM_COMPANY_DESKTOP_API_BASE: "http://127.0.0.1:3847",
      HSM_COMPANY_API_BEARER_TOKEN: "transport-secret",
      HSM_COMPANY_ID: COMPANY_ID,
      HSM_COMPANY_PRINCIPAL_COMPANY_ID: COMPANY_ID,
      HSM_COMPANY_PRINCIPAL_TOKEN: "principal-secret",
      HSM_COMPANY_DESKTOP_RUN_ID: RUN_ID,
      HSM_COMPANY_DESKTOP_RUN_GRANT: "run-grant",
      HSM_COMPANY_DESKTOP_RUN_GRANT_SIGNATURE: "run-signature",
      HSM_COMPANY_DESKTOP_ADAPTER_ID: ADAPTER_ID,
      HSM_COMPANY_DESKTOP_ADAPTER_GENERATION: "7",
      HSM_COMPANY_DESKTOP_ADAPTER_HEALTHY: "0",
    },
    stdio: ["ignore", "pipe", "pipe"],
  });
  let stderr = "";
  child.stderr.on("data", (chunk) => { stderr += chunk.toString(); });
  const [code] = await once(child, "exit");
  assert.notEqual(code, 0);
  assert.match(stderr, /HSM_COMPANY_DESKTOP_ADAPTER_HEALTHY/);
});
