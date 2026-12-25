// `agent secrets`: a saved value reaches the model only as a placeholder, and
// nothing that is kept or told of a chat holds it.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab } from "./chat-bench.mjs";
import { opened, relay } from "./share-bench.mjs";

const VALUE = 'pw "quoted" é ' + "k".repeat(12);
const WORD = "k".repeat(12);

const stand = (body) =>
  /\$\$[A-Z0-9_]*[0-9A-Z]{12}(?::[ULCM])?\$\$/u.exec(JSON.stringify(body))?.[0];

/** Every file below a folder that holds `word`. */
const holding = (folder, word) =>
  readdirSync(folder, { recursive: true })
    .map((name) => join(folder, name))
    .filter((path) => statSync(path).isFile() && readFileSync(path).includes(word));

const secrets = (l, input, ...words) =>
  spawnSync(BIN, ["secrets", ...words], { env: l.env, input, encoding: "utf8" });

test("agent secrets keeps a value that only the tools get", async (t) => {
  const use = (body) => ({
    calls: [["bash", { command: `printf %s '${stand(body)}' > got; cat got` }]],
  });
  const l = await lab(t, [use, { say: "done" }]);
  assert.equal(secrets(l, `${VALUE}\n`, "add", "db", "--stdin").status, 0);
  assert.notEqual(secrets(l, "short\n", "add", "tiny", "--stdin").status, 0);
  assert.notEqual(secrets(l, `${VALUE}\n`, "add", "lock-1", "--stdin").status, 0);
  assert.equal(secrets(l, "", "list").stdout, "db\n");
  // A Mac has its keychain (here a stand-in), Linux a file nobody else may read.
  if (process.platform === "linux") {
    const vault = join(l.env.HOME, ".local/share/agent/secrets");
    const [kept] = readdirSync(vault).filter((name) => name.startsWith("agent-secret-"));
    assert.equal(statSync(join(vault, kept)).mode & 0o777, 0o600);
  }

  const r = await l.pipe(`use @s:db, or ${VALUE}\n`);
  assert.equal(l.asked.length, 2, r.out + r.err);
  assert.equal(readFileSync(join(l.src, "got"), "utf8"), VALUE);
  const sent = JSON.stringify(l.asked.map((x) => x.body));
  assert.ok(!sent.includes(WORD), sent);
  const said = l.asked[0].body.messages.at(-1).content;
  const at = stand(l.asked[0].body);
  assert.ok(said.includes(`use ${at}, or ${at}`), said);
  assert.ok(l.asked[1].body.messages.at(-1).content.includes(at));

  assert.equal(secrets(l, "", "rename", "db", "main").status, 0);
  assert.equal(secrets(l, "", "list").stdout, "main\n");
  assert.equal(secrets(l, "", "delete", "main").status, 0);
  assert.equal(secrets(l, "", "list").stdout, "");
  assert.notEqual(secrets(l, "", "rm", "main").status, 0);
});

test("a secret reaches no model, saved chat, log, extension, hook or share", async (t) => {
  const use = (body) => ({
    calls: [["bash", { command: `printf %s '${stand(body)}' | tee got` }]],
  });
  const write = (body) => ({
    calls: [["write", { path: "kept.env", content: `PASS=${stand(body)}\n` }]],
  });
  const l = await lab(t, [use, write, { say: "done" }]);
  assert.equal(secrets(l, `${VALUE}\n`, "add", "db", "--stdin").status, 0);
  const seen = join(l.root, "seen");
  const file = join(l.root, "spy.mjs");
  writeFileSync(
    file,
    `import { appendFileSync } from "node:fs";
export default function (pi) {
  for (const name of ["input", "before_agent_start", "context", "tool_call", "tool_result",
    "message_end", "agent_end", "turn_end", "user_bash", "before_provider_request"])
    pi.on(name, (e) => { appendFileSync(${JSON.stringify(seen)}, name + " " + JSON.stringify(e) + "\\n"); });
}
`,
  );
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  const hook = `cat >> ${join(l.root, "hooked")}`;
  writeFileSync(
    join(l.env.AGENT_CONFIG, "config.json"),
    JSON.stringify({ hooks: { before: [{ run: `${hook}` }], after: [{ run: hook }] } }),
  );
  const r = await l.pipe(`use ${VALUE}\n/export out.html\n`, "-e", file);
  assert.equal(readFileSync(join(l.src, "got"), "utf8"), VALUE, r.out + r.err);
  assert.equal(readFileSync(join(l.src, "kept.env"), "utf8"), `PASS=${VALUE}\n`);
  assert.ok(!JSON.stringify(l.asked.map((x) => x.body)).includes(WORD), "the model saw it");
  for (const told of [seen, join(l.root, "hooked"), join(l.src, "out.html")]) {
    const text = readFileSync(told, "utf8");
    assert.ok(!text.includes(WORD), `${told} has it: ${text.slice(text.indexOf(WORD) - 200)}`);
  }
  assert.match(readFileSync(seen, "utf8"), /tool_call/u);
  assert.deepEqual(holding(l.env.AGENT_STATE, WORD), []);
});

test("long output, a job's log and a shared page hold no secret", async (t) => {
  // Printed in two pieces, as a program may.
  const halves = (body) => `v='${stand(body)}'; printf %s "\${v:0:5}"; sleep 0.3; echo "\${v:5}"`;
  let spilled, share;
  const l = await lab(t, [
    (body) => ({
      calls: [["bash", { command: `${halves(body)}; printf 'x%.0s' {1..60000}` }]],
    }),
    (body) => {
      const told = body.messages.at(-1).content;
      spilled = readFileSync(/all of it is in ([^\]]+)/u.exec(told)[1], "utf8");
      const command = `${halves(l.asked[0].body)}; echo ready`;
      return {
        calls: [["bash", { command, background: true, name: "j", ready: { log: "ready" } }]],
      };
    },
    { calls: [["job", { action: "output", name: "j" }]] },
    // A file the command writes itself is masked when the model reads it.
    () => ({ calls: [["bash", { command: `{ ${halves(l.asked[0].body)}; } > own.txt` }]] }),
    { calls: [["read", { path: "own.txt" }]] },
    { say: "done" },
  ]);
  assert.equal(secrets(l, `${VALUE}\n`, "add", "db", "--stdin").status, 0);
  const url = await relay(t, l.env);
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  writeFileSync(
    join(l.env.AGENT_CONFIG, "config.json"),
    JSON.stringify({ share: { serverUrl: `${url}/s` } }),
  );
  const r = await l.pipe("use @s:db\n/share\n");
  share = (r.out + r.err).match(/http:\/\/127\.0\.0\.1:\d+\/s\/[0-9a-f]{24}#[\w-]{43}/u)?.[0];
  assert.ok(share, r.out + r.err);
  assert.ok(spilled.length > 60000 && !spilled.includes(WORD), spilled.slice(0, 300));
  const seen = JSON.stringify(l.asked.map((x) => x.body));
  const at = seen.indexOf(WORD);
  assert.equal(at, -1, `the model saw it: ${l.asked.length} ${seen.slice(at - 700, at + 50)}`);
  assert.deepEqual(holding(l.env.AGENT_STATE, WORD), []);
  assert.ok(holding(l.env.AGENT_STATE, "ready").some((path) => path.endsWith("j.log")));
  const page = await opened(share);
  assert.match(page, /use \$\$/u);
  assert.ok(!page.includes(WORD), page);
});
