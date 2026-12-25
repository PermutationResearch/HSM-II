// omp's `secrets.enabled`: the model gets placeholders, a tool gets the secret,
// and no file of ours holds it.
import assert from "node:assert/strict";
import { mkdirSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { lab } from "./chat-bench.mjs";

const PROMPT = "› ";
const PASS = "Zebra-Quartz-93711";
const TOKEN = "ghp_" + "a1B2".repeat(9);
const ENVY = "envy-value-55120";
const URLPASS = "pgpass-771204";

/** Every file below a folder that holds `word`. */
function holding(folder, word) {
  return readdirSync(folder, { recursive: true })
    .map((name) => join(folder, name))
    .filter((path) => statSync(path).isFile() && readFileSync(path).includes(word));
}

const stand = (text) => /\$\$[A-Z0-9_]*[0-9A-Z]{12}(?::[ULCM])?\$\$/u.exec(text)?.[0];

async function bench(t, steps, mode, yml) {
  const l = await lab(t, steps);
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  if (mode !== undefined) {
    writeFileSync(
      join(l.env.AGENT_CONFIG, "config.json"),
      JSON.stringify({ secrets: { enabled: mode } }),
    );
  }
  if (yml !== undefined) writeFileSync(join(l.env.AGENT_CONFIG, "secrets.yml"), yml);
  Object.assign(l.env, {
    MY_PASSPHRASE: ENVY,
    DATABASE_URL: `postgres://app:${URLPASS}@db.invalid/app`,
  });
  const run = (say) => l.pipe("", "--say", say);
  return { ...l, run };
}

const sent = (l) => l.asked.map((a) => JSON.stringify(a.body)).join("\n");

test("with on, a listed secret goes as a placeholder, a tool gets it, no file has it", async (t) => {
  const write = (body) => {
    const at = stand(JSON.stringify(body));
    return { calls: [["write", { path: "out.txt", content: `pw=${at}\n` }]] };
  };
  const l = await bench(
    t,
    [
      write,
      { calls: [["bash", { command: "cat out.txt; env | grep PASSPHRASE" }]] },
      { say: "done" },
    ],
    "on",
    `- type: plain\n  content: ${PASS}\n  friendlyName: Db pass\n`,
  );
  await l.run(`the password is ${PASS}, write it to out.txt`);
  assert.equal(readFileSync(join(l.src, "out.txt"), "utf8"), `pw=${PASS}\n`);
  assert.ok(!sent(l).includes(PASS), "the model saw the secret");
  assert.ok(!sent(l).includes(ENVY), "the model saw the environment");
  assert.match(sent(l), /\$\$DBPASS_[0-9A-Z]{12}:M\$\$/u);
  assert.deepEqual(holding(l.env.AGENT_STATE, PASS), []);
  assert.deepEqual(holding(l.env.AGENT_STATE, ENVY), []);
});

test("with on, keys, environment and address passwords are found; replace is one way", async (t) => {
  const l = await bench(
    t,
    [{ calls: [["bash", { command: "cat creds" }]] }, { say: "seen" }],
    "on",
    "- type: plain\n  content: hunter2\n  mode: replace\n  replacement: '*******'\n" +
      "- type: regex\n  content: '/ACME-[0-9]{6}/i'\n",
  );
  writeFileSync(join(l.src, "creds"), `${TOKEN}\n${URLPASS}\nhunter2\nacme-123456\n`);
  await l.run("look at creds");
  for (const word of [TOKEN, URLPASS, "hunter2", "acme-123456"]) {
    assert.ok(!sent(l).includes(word), `the model saw ${word}`);
  }
  assert.ok(sent(l).includes("*******"));
  for (const word of [TOKEN, URLPASS, "acme-123456"]) {
    assert.deepEqual(holding(l.env.AGENT_STATE, word), []);
  }
});

test("off sends the text as it is; auto takes the listed ones", async (t) => {
  const yml = `- type: plain\n  content: ${PASS}\n`;
  const off = await bench(t, [{ say: "ok" }], "off", yml);
  await off.run(`it is ${PASS}`);
  assert.ok(sent(off).includes(PASS));
  const auto = await bench(t, [{ say: "ok" }], undefined, yml);
  await auto.run(`it is ${PASS}`);
  assert.ok(!sent(auto).includes(PASS));
});

test("a secrets.yml that is no list is left out with a warning", async (t) => {
  const l = await bench(t, [{ say: "ok" }], "on", "content: nothing\n");
  const out = await l.run("hello");
  assert.match(JSON.stringify(out), /secrets\.yml is not a list/u);
});

test("a job masks a secret that is held for the chat only", async (t) => {
  const run = (body) => ({
    calls: [
      [
        "bash",
        {
          command: `echo '${stand(JSON.stringify(body))}'; echo up`,
          background: true,
          name: "j",
          ready: { log: "up" },
        },
      ],
    ],
  });
  const l = await bench(t, [run, { say: "done" }], undefined);
  await l.type([
    [PROMPT, `use \u001b[200~${TOKEN}\u001b[201~`],
    ["looks like a secret", "\r"],
    ["@s:lock-1", " please\r", 0.5],
    ["done", "\u0004", 0.8],
  ]);
  assert.ok(holding(l.env.AGENT_STATE, "up").some((path) => path.endsWith("j.log")));
  assert.deepEqual(holding(l.env.AGENT_STATE, TOKEN), []);
  assert.ok(!sent(l).includes(TOKEN));
});

test("a pasted key is held: Enter locks it for the chat, a name saves it", async (t) => {
  const echo = (body) => ({
    calls: [["bash", { command: `printf '%s' '${stand(JSON.stringify(body))}' >> got.txt` }]],
  });
  const l = await bench(t, [echo, { say: "done" }, echo, { say: "done" }], undefined);
  const paste = `\u001b[200~${TOKEN}\u001b[201~`;
  const asks = "looks like a secret";
  await l.type([
    [PROMPT, `use ${paste}`],
    [asks, "\r"],
    ["@s:lock-1", " please\r", 0.5],
    ["done", "\u0004", 0.8],
  ]);
  assert.ok(!sent(l).includes(TOKEN), "the model saw the pasted key");
  assert.equal(readFileSync(join(l.src, "got.txt"), "utf8"), TOKEN);
  assert.deepEqual(holding(l.env.AGENT_STATE, TOKEN), []);
  await l.type([
    [PROMPT, `keep ${paste}`],
    [asks, "deploy\r"],
    ["@s:deploy", "\r", 0.5],
    ["done", "\u0004", 0.8],
  ]);
  // Saved: a later chat knows it by its name.
  await l.pipe("", "--say", "use @s:deploy again");
  assert.match(JSON.stringify(l.asked.at(-1).body), /\$\$DEPLOY_[0-9A-Z]{12}:M\$\$/u);
  assert.ok(!sent(l).includes(TOKEN));
});
