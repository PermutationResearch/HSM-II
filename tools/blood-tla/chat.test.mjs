// A local model double. Exercise the guarded Blood chat process without a provider.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { once } from "node:events";
import { readFileSync, mkdtempSync, mkdirSync, cpSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

test("Blood chat discovers the pack and runs TLC", { timeout: 30000 }, async (t) => {
  const temp = mkdtempSync(join(tmpdir(), "blood-tla-chat-"));
  t.after(() => rmSync(temp, { recursive: true, force: true }));
  const config = join(temp, "config");
  const project = join(temp, "project");
  mkdirSync(project);
  const from = process.env.TEST_PACK || join(process.env.HOME, ".config/agent/packs/blood-tla");
  cpSync(from, join(config, "packs/blood-tla"), { recursive: true });
  const input = {
    spec: readFileSync(new URL("examples/Claim.tla", import.meta.url), "utf8"),
    config: readFileSync(new URL("examples/Claim.cfg", import.meta.url), "utf8"),
  };
  const seen = [];
  const server = createServer(async (req, res) => {
    if (req.method !== "POST") return res.end(JSON.stringify({ data: [{ id: "m" }] }));
    const b = JSON.parse((await req.setEncoding("utf8").toArray()).join(""));
    seen.push(b);
    const call = {
      id: "check1",
      type: "function",
      function: { name: "tla__check", arguments: JSON.stringify(input) },
    };
    const delta = seen.length === 1 ? { tool_calls: [{ index: 0, ...call }] } : { content: "done" };
    if (!b.stream)
      return res.end(JSON.stringify({ choices: [{ message: { role: "assistant", ...delta } }] }));
    res.writeHead(200, { "content-type": "text/event-stream" });
    for (const d of [delta, {}])
      res.write("data: " + JSON.stringify({ choices: [{ index: 0, delta: d }] }) + "\n\n");
    res.end("data: [DONE]\n\n");
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  const url = "http://127.0.0.1:" + server.address().port + "/v1";
  const proc = spawn(
    "blood-agent",
    ["chat", project, "--engine", "local", "--model", "m", "--url", url],
    {
      cwd: project,
      env: {
        ...process.env,
        AGENT_CONFIG: config,
        AGENT_STATE: join(temp, "state"),
        AGENT_API_KEY: "stub",
      },
      timeout: 20000,
    },
  );
  const done = once(proc, "close");
  let err = "";
  proc.stderr.on("data", (b) => (err += b));
  proc.stdout.resume();
  proc.stdin.end("Check the sample job claim with TLC.\n");
  const [code] = await done;
  assert.equal(code, 0, err.slice(-500));
  const names =
    seen[0]?.tools?.map((t) => t.function?.name).filter((n) => n?.startsWith("tla__")) ?? [];
  assert.deepEqual(names.sort(), [
    "tla__check",
    "tla__explore",
    "tla__parse",
    "tla__replay",
    "tla__smoke",
    "tla__symbols",
  ]);
  assert.ok(JSON.stringify(seen[0].messages).includes("blood-tla"), "Skill not in prompt");
  const result = seen[1]?.messages.find((m) => m.role === "tool");
  assert.match(JSON.stringify(result ?? {}), /8 distinct states found/);
});
