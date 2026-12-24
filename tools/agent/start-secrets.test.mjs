// A saved secret reaches the model only as a placeholder.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync, statSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab } from "./chat-bench.mjs";

const VALUE = 'pw "quoted" ' + "k".repeat(12);

test("agent secrets keeps a value that only the tools get", async (t) => {
  const l = await lab(t, [
    { calls: [["bash", { command: "printf %s '$$db$$' > got; cat got" }]] },
    { say: "done" },
  ]);
  const secrets = (input, ...words) =>
    spawnSync(BIN, ["secrets", ...words], { env: l.env, input, encoding: "utf8" });
  assert.equal(secrets(`${VALUE}\n`, "add", "db", "--stdin").status, 0);
  assert.notEqual(secrets("short\n", "add", "tiny", "--stdin").status, 0);
  assert.equal(secrets("", "list").stdout, "db\n");
  assert.equal(statSync(join(l.env.AGENT_CONFIG, "secrets.json")).mode & 0o777, 0o600);

  const r = await l.pipe(`use @s:db, or ${VALUE}\n`);
  assert.equal(l.asked.length, 2, r.out + r.err);
  assert.equal(readFileSync(join(l.src, "got"), "utf8"), VALUE);
  const sent = JSON.stringify(l.asked.map((x) => x.body));
  assert.ok(!sent.includes("k".repeat(12)), sent);
  const said = l.asked[0].body.messages.at(-1).content;
  assert.ok(said.includes("use $$db$$, or $$db$$"), said);
  assert.ok(l.asked[1].body.messages.at(-1).content.includes("$$db$$"));

  assert.equal(secrets("", "rename", "db", "main").status, 0);
  assert.equal(secrets("", "list").stdout, "main\n");
  assert.equal(secrets("", "delete", "main").status, 0);
  assert.equal(secrets("", "list").stdout, "");
  assert.notEqual(secrets("", "rm", "main").status, 0);
});
