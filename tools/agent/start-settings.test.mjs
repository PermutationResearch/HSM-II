// omp settings of this area: sealed keys, telemetry, and vault notes.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import {
  chmodSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab } from "./chat-bench.mjs";

const run = (env, words, input = "") =>
  new Promise((done) => {
    const child = spawn(BIN, words, { env });
    let out = "";
    let err = "";
    child.stdout.setEncoding("utf8").on("data", (d) => (out += d));
    child.stderr.setEncoding("utf8").on("data", (d) => (err += d));
    child.stdin.end(input);
    child.on("close", (code) => done({ code, out, err }));
  });

/** A program of ours in PATH, standing in for another's. */
function standIn(l, name, script) {
  const bin = join(l.root, "bin");
  mkdirSync(bin, { recursive: true });
  writeFileSync(join(bin, name), `#!/bin/bash\n${script}\n`);
  chmodSync(join(bin, name), 0o755);
  l.env.PATH = `${bin}:${l.env.PATH}`;
}

const config = (l, more) => {
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  writeFileSync(join(l.env.AGENT_CONFIG, "config.json"), JSON.stringify(more));
};

test("auth.encrypt seals the file store under a key of the keyring", async (t) => {
  const l = await lab(t);
  delete l.env.AGENT_KEYCHAIN;
  delete l.env.AGENT_API_KEY;
  l.env.HOME = join(l.root, "home");
  mkdirSync(l.env.HOME);
  const ring = join(l.root, "ring");
  standIn(l, "secret-tool", `if [ "$1" = store ]; then cat > ${ring}; else cat ${ring}; fi`);
  const keys = { credentials: [{ host: "far.test", account: "", key: "sk-very-secret" }] };
  const store = () => {
    const folder = join(l.env.HOME, ".local/share/agent/secrets");
    return readdirSync(folder).map((f) => readFileSync(join(folder, f), "utf8"));
  };
  config(l, { auth: { encrypt: true }, providers: { far: { url: "https://far.test/v1" } } });
  const kept = await run(l.env, ["auth", "import", "-"], JSON.stringify(keys));
  assert.equal(kept.code, 0, kept.err);
  assert.match(store()[0], /^sealed:/);
  assert.doesNotMatch(store()[0], /very-secret/);
  assert.match(readFileSync(ring, "utf8"), /^[0-9a-f]{64}$/);
  const used = await run(l.env, ["token", "far"]);
  assert.equal(used.out, "sk-very-secret\n", used.err);
  l.env.OMP_AUTH_ENCRYPT = "0";
  await run(l.env, ["auth", "import", "-"], JSON.stringify(keys));
  assert.match(store()[0], /very-secret/);
});

test("telemetry sends a span without the words, only where OTEL_ says", async (t) => {
  const got = [];
  const server = createServer((req, res) => {
    let body = "";
    req.on("data", (d) => (body += d));
    req.on("end", () => {
      got.push({ path: req.url, auth: req.headers.authorization, body });
      res.end("{}");
    });
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  t.after(() => server.close());
  const l = await lab(t, [{ say: "a private answer" }, { say: "a private answer" }]);
  const ask = () =>
    run(l.env, [
      "ask",
      "a private question",
      "--dir",
      l.src,
      "--engine",
      "local",
      "--model",
      "m",
      "--url",
      l.url,
    ]);
  assert.equal((await ask()).code, 0);
  assert.equal(got.length, 0);
  l.env.OTEL_EXPORTER_OTLP_ENDPOINT = `http://127.0.0.1:${server.address().port}`;
  l.env.OTEL_EXPORTER_OTLP_HEADERS = "Authorization=Bearer%20t0ken";
  assert.equal((await ask()).code, 0);
  assert.equal(got.length, 1);
  assert.equal(got[0].path, "/v1/traces");
  assert.equal(got[0].auth, "Bearer t0ken");
  const [span] = JSON.parse(got[0].body).resourceSpans[0].scopeSpans[0].spans;
  assert.equal(span.attributes[0].value.stringValue, "m");
  assert.doesNotMatch(got[0].body, /private/);
});

test("vault.enabled: a note is read and written by its vault:// address", async (t) => {
  const steps = [
    { calls: [["read", { path: "vault://Notes/day.md" }]] },
    { calls: [["write", { path: "vault://Notes/new/idea.md", content: "an idea\n" }]] },
    { calls: [["read", { path: "vault://Notes/../out.md" }]] },
    { say: "done" },
  ];
  const l = await lab(t, steps);
  const vault = join(l.root, "vault");
  mkdirSync(vault);
  writeFileSync(join(vault, "day.md"), "the day's note\n");
  standIn(l, "obsidian", `[ "$1" = vault=Notes ] && echo ${vault}`);
  config(l, { vault: { enabled: true } });
  const r = await run(
    l.env,
    ["chat", l.src, "--model", "m", "--url", l.url, "--approve", "never"],
    "go\n",
  );
  assert.equal(r.code, 0, r.err);
  const answers = l.asked.slice(1).map((x) => x.body.messages.at(-1).content);
  assert.match(answers[0], /the day's note/);
  assert.equal(readFileSync(join(vault, "new/idea.md"), "utf8"), "an idea\n");
  assert.match(answers[2], /inside the vault/);
});

test("gc.compress and gc.autoCompress give idle chats to ditto", async (t) => {
  const l = await lab(t, [{ say: "ok" }, { say: "ok" }]);
  const log = join(l.root, "packed");
  // A stand-in for the Mac's: copies the folder, and notes which.
  standIn(l, "ditto", `echo "$2" >> ${log}; cp -R "$2" "$3"`);
  const state = l.env.AGENT_STATE;
  const desk = join(state, "chat-idle");
  mkdirSync(desk, { recursive: true });
  const kept = { root: l.src, network: "None", engine: "Local", model: "m", url: "" };
  writeFileSync(join(desk, "chat.json"), JSON.stringify(kept));
  const long_ago = new Date(Date.now() - 90 * 86_400_000);
  for (const f of ["chat.json", "."]) utimesSync(join(desk, f), long_ago, long_ago);
  const packed = () => readFileSync(log, "utf8").trim().split("\n");
  const r = await run(l.env, ["gc", "--compress", "--apply"]);
  assert.equal(r.code, 0, r.err);
  assert.deepEqual(packed(), [desk]);
  assert.equal(JSON.parse(readFileSync(join(desk, "chat.json"), "utf8")).model, "m");
  writeFileSync(log, "");
  for (const f of ["chat.json", "."]) utimesSync(join(desk, f), long_ago, long_ago);
  config(l, { gc: { autoCompress: true } });
  await l.pipe("hi\n");
  assert.deepEqual(packed(), [desk]);
  writeFileSync(log, "");
  await l.pipe("hi\n");
  assert.deepEqual(packed(), [""]);
});
