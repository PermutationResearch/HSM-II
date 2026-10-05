import assert from "node:assert/strict";
import { PassThrough } from "node:stream";
import test from "node:test";

import { CompanyOsMcpClient } from "./client.js";
import { runTerminalChat } from "./terminal-chat.js";

test("terminal chat sends each turn to the host and reuses its ledger thread", async () => {
  const requests: Array<{ url: string; body: Record<string, unknown> }> = [];
  const fetchImpl: typeof fetch = async (input, init) => {
    requests.push({ url: input.toString(), body: JSON.parse(String(init?.body)) as Record<string, unknown> });
    const turn = requests.length;
    return Response.json({
      thread_id: turn === 1 ? "host-thread-1" : "host-thread-1",
      reply: `host reply ${turn}`,
    });
  };
  const client = new CompanyOsMcpClient({
    apiBase: "https://company.example/api/cli-proxy",
    bearerToken: "test-token",
    principalToken: "test-token",
    principalCompanyId: "company-1",
    defaultCompanyId: "company-1",
    actor: "terminal-operator",
    fetchImpl,
  });
  const input = new PassThrough();
  const output = new PassThrough();
  let rendered = "";
  output.setEncoding("utf8");
  output.on("data", (chunk: string) => { rendered += chunk; });

  const run = runTerminalChat(client, "company-1", { input, output });
  input.end("first prompt\nsecond prompt\n/exit\n");
  assert.equal(await run, 0);

  assert.equal(requests.length, 2);
  assert.ok(requests.every(({ url }) => url === "https://company.example/api/cli-proxy/api/company/companies/company-1/agent-chat"));
  assert.deepEqual(requests.map(({ body }) => body.message), ["first prompt", "second prompt"]);
  assert.equal(requests[0]?.body.thread_id, undefined);
  assert.equal(requests[1]?.body.thread_id, "host-thread-1");
  assert.match(rendered, /host reply 1/);
  assert.match(rendered, /host reply 2/);
  assert.match(rendered, /thread host-thread-1/);
});

test("terminal chat exits unsuccessfully when a host turn is refused", async () => {
  const client = new CompanyOsMcpClient({
    apiBase: "http://127.0.0.1:3847",
    fetchImpl: async () => Response.json({ error: "invalid principal" }, { status: 401 }),
  });
  const input = new PassThrough();
  const output = new PassThrough();
  let rendered = "";
  output.on("data", (chunk: Buffer) => { rendered += chunk.toString(); });
  const run = runTerminalChat(client, "company-1", { input, output });
  input.end("hello\n/exit\n");
  assert.equal(await run, 1);
  assert.match(rendered, /signed-in owner or admin on an approved device/);
});
