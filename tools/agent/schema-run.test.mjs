// omp's `--output-schema` for a headless chat and a run: the last answer is
// asked for until it fits, and it alone is on standard output.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { test } from "node:test";
import { BIN, lab } from "./chat-bench.mjs";

const SCHEMA = JSON.stringify({ type: "object", properties: { n: { type: "number" } } });

async function agent(l, words) {
  const child = spawn(BIN, words, { cwd: l.src, env: l.env });
  child.stdin.end();
  let out = "";
  let err = "";
  child.stdout.setEncoding("utf8").on("data", (d) => (out += d));
  child.stderr.setEncoding("utf8").on("data", (d) => (err += d));
  const code = await new Promise((done) => child.on("close", done));
  return { code, out, err };
}

const model = (l) => ["--engine", "local", "--model", "m", "--url", l.url];

test("a headless chat writes only an answer that fits, or ends with 4", async (t) => {
  const steps = [{ say: "there are two" }, { say: '{"n":2}' }];
  const l = await lab(t, steps);
  const words = ["chat", "-p", "how many?", ...model(l), "--output-schema", SCHEMA];
  const ok = await agent(l, words);
  assert.equal(ok.code, 0, ok.err);
  assert.equal(ok.out, '{"n":2}\n');
  const told = JSON.stringify(l.asked.map((a) => a.body.messages.at(-1).content));
  assert.match(told, /how many\?[^"]*fits this schema/);
  assert.match(told, /Your answer does not do: the answer is not JSON/);
  const wrong = { say: '{"n":"two"}' };
  const bad = await lab(t, [wrong, wrong, wrong]);
  const no = await agent(bad, [
    "chat",
    "-p",
    "how many?",
    ...model(bad),
    "--output-schema",
    SCHEMA,
  ]);
  assert.equal(no.code, 4, no.err);
  assert.equal(no.out, "");
  assert.match(no.err, /no answer that fits the schema/);
});

test("a run that passes its check ends with an answer that fits", async (t) => {
  const steps = [
    { calls: [["bash", { command: "echo goodbye > greet.txt" }]] },
    { say: "done" },
    { say: '{"n":"one"}' },
    { say: '{"n":1}' },
  ];
  const l = await lab(t, steps);
  const words = ["run", "--dir", l.src, "--check", "grep -q goodbye greet.txt", "Change it"];
  const r = await agent(l, [...words, ...model(l), "--output-schema", SCHEMA]);
  assert.equal(r.code, 0, r.err);
  assert.equal(r.out, '{"n":1}\n');
  // The change is still shown, beside the answer.
  assert.match(r.err, /\+goodbye/);
});
