// `dev.autoqa`: reports of tools, kept here and sent only where the person says.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdirSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab } from "./chat-bench.mjs";

const report = {
  calls: [["report_issue", { tool: "grep", issue: "it found nothing that was there" }]],
};

test("report_issue is offered only with dev.autoqa, and grievances lists, cleans and sends", async (t) => {
  const got = [];
  const server = createServer(async (req, res) => {
    got.push({
      auth: req.headers.authorization,
      body: JSON.parse((await req.setEncoding("utf8").toArray()).join("")),
    });
    res.end("{}");
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server.close());
  const l = await lab(t, [{ say: "ok" }, report, { say: "ok" }]);
  const offered = (k) => l.asked[k].body.tools.some((x) => x.function.name === "report_issue");
  await l.pipe("go\n");
  assert.ok(!offered(0));
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  const set = (dev) =>
    writeFileSync(join(l.env.AGENT_CONFIG, "config.json"), JSON.stringify({ dev }));
  set({ autoqa: true });
  await l.pipe("go\n");
  assert.ok(offered(1));
  const agent = async (...words) => {
    const child = spawn(BIN, ["grievances", ...words], { env: l.env, cwd: l.src });
    const out = child.stdout.setEncoding("utf8").toArray();
    const [code] = await once(child, "close");
    return { code, out: (await out).join("") };
  };
  assert.equal(JSON.parse((await agent("-j")).out)[0].tool, "grep");
  assert.match((await agent("list", "--tool", "other")).out, /no reports/);
  assert.notEqual((await agent("push")).code, 0);
  set({
    autoqa: true,
    autoqaPush: { endpoint: `http://127.0.0.1:${server.address().port}/g`, token: "k".repeat(12) },
  });
  assert.match((await agent("push")).out, /1 sent/);
  assert.equal(got[0].auth, `Bearer ${"k".repeat(12)}`);
  assert.equal(got[0].body.grievances[0].tool, "grep");
  assert.match((await agent()).out, /no reports/);
  assert.notEqual((await agent("clean")).code, 0);
});
