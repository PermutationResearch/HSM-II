// omp settings of this area: sealed keys, telemetry, and vault notes.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  rmSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab, typing } from "./chat-bench.mjs";

const call = (name, args = {}) => ({ calls: [[name, args]] });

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
  // Only Linux keeps logins in files; elsewhere this would reach the person's own keychain.
  if (process.platform !== "linux") return t.skip("logins are not kept in files here");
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
  // `auth key` shows the master key, and another one seals everything again.
  const shown = await run(l.env, ["auth", "key"]);
  assert.equal(shown.out, `${readFileSync(ring, "utf8")}\n`, shown.err);
  const next = "ab".repeat(32);
  const set = await run(l.env, ["auth", "key", "-"], next);
  assert.match(set.out, /1 stored keys were sealed again/, set.err);
  assert.equal(readFileSync(ring, "utf8"), next);
  assert.equal((await run(l.env, ["token", "far"])).out, "sk-very-secret\n");
  assert.notEqual((await run(l.env, ["auth", "key", "short"])).code, 0);
  assert.equal(readFileSync(ring, "utf8"), next);
  l.env.OMP_AUTH_ENCRYPT = "0";
  await run(l.env, ["auth", "import", "-"], JSON.stringify(keys));
  assert.match(store()[0], /very-secret/);
});

test("telemetry sends a span, metrics and a log without the words, only where OTEL_ says", async (t) => {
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
  assert.deepEqual(
    got.map((x) => x.path),
    ["/v1/traces", "/v1/metrics", "/v1/logs"],
  );
  assert.equal(got[0].auth, "Bearer t0ken");
  const [span] = JSON.parse(got[0].body).resourceSpans[0].scopeSpans[0].spans;
  assert.equal(span.attributes[0].value.stringValue, "m");
  const [turns, cost] = JSON.parse(got[1].body).resourceMetrics[0].scopeMetrics[0].metrics;
  assert.deepEqual([turns.name, cost.name], ["agent.turns", "agent.cost_usd"]);
  const [record] = JSON.parse(got[2].body).resourceLogs[0].scopeLogs[0].logRecords;
  assert.equal(record.traceId, span.traceId);
  for (const one of got) assert.doesNotMatch(one.body, /private/);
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
  // On the Mac the real one does the work.
  const works = process.platform === "darwin" ? `exec /usr/bin/ditto "$@"` : `cp -R "$2" "$3"`;
  const other = join(l.root, "other-ditto");
  writeFileSync(other, `#!/bin/sh\necho "$2" >> ${log}\n${works}\n`, { mode: 0o755 });
  l.env.AGENT_DITTO = other;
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

test("providers.cacheWarming: the cache is refreshed while a tool runs long", async (t) => {
  for (const [cacheWarming, asked] of [
    ["streaming", 3],
    ["off", 2],
  ]) {
    const steps = [call("bash", { command: "sleep 3" }), { say: "." }, { say: "ok" }];
    if (asked === 2) steps.splice(1, 1);
    const l = await lab(t, steps);
    config(l, { providers: { cacheWarming }, cache: { warmEvery: 1, warmMost: 1 } });
    await l.pipe("go\n");
    assert.equal(l.asked.length, asked);
    if (asked === 3) {
      assert.deepEqual(l.asked[1].body.messages, l.asked[0].body.messages);
      assert.equal(l.asked[1].body.max_tokens ?? l.asked[1].body.max_completion_tokens, 1);
    }
  }
});

test("cycleOrder: /model next goes round the models of the roles", async (t) => {
  const l = await lab(t, [{ say: "A" }, { say: "B" }, { say: "C" }]);
  config(l, {
    modelRoles: { smol: "tiny-one", default: "m", slow: "deep-one" },
    cycleOrder: ["default", "slow"],
  });
  await l.pipe("hi\n/model next\nhi\n/model next\nhi\n");
  assert.deepEqual(
    l.asked.map((x) => x.body.model),
    ["m", "deep-one", "m"],
  );
});

test("modelRoles: commit has its model, and a list's others stand in for the first", async (t) => {
  const l = await lab(t, [{ status: 500 }, { say: "ok" }]);
  config(l, {
    modelRoles: { default: ["first-one", "second-one"] },
    retry: { max_retries: 0 },
  });
  const { out } = await run(l.env, ["chat", l.src, "--url", l.url, "--approve", "never"], "hi\n");
  assert.deepEqual(
    l.asked.map((x) => x.body.model),
    ["first-one", "second-one"],
    out,
  );
});

test("modelPresets: /modelpreset saves the models in use, and goes to one", async (t) => {
  const l = await lab(t, [{ say: "A" }, { say: "B" }]);
  config(l, {
    modelRoles: { default: "first-one", smol: "tiny-one" },
    modelPresets: { deep: { modelRoles: { default: "deep-one" } } },
  });
  const { out } = await run(
    l.env,
    ["chat", l.src, "--url", l.url, "--approve", "never"],
    "hi\n/modelpreset save mine\n/modelpreset deep\nhi\n",
  );
  assert.deepEqual(
    l.asked.map((x) => x.body.model),
    ["first-one", "deep-one"],
    out,
  );
  const kept = JSON.parse(readFileSync(join(l.env.AGENT_CONFIG, "config.json"), "utf8"));
  assert.equal(kept.modelPresets.mine.modelRoles.default, "first-one");
  assert.equal(kept.modelPresets.mine.modelRoles.smol, "tiny-one");
});

test("a ditto planted in PATH is not run", async (t) => {
  const l = await lab(t, [{ say: "ok" }]);
  const log = join(l.root, "planted");
  standIn(l, "ditto", `echo ran >> ${log}`);
  const desk = join(l.env.AGENT_STATE, "chat-idle");
  mkdirSync(desk, { recursive: true });
  const kept = { root: l.src, network: "None", engine: "Local", model: "m", url: "" };
  writeFileSync(join(desk, "chat.json"), JSON.stringify(kept));
  const long_ago = new Date(Date.now() - 90 * 86_400_000);
  for (const f of ["chat.json", "."]) utimesSync(join(desk, f), long_ago, long_ago);
  config(l, { gc: { autoCompress: true } });
  const r = await run(l.env, ["gc", "--compress", "--apply"]);
  assert.equal(r.code, 0, r.err);
  await l.pipe("hi\n");
  assert.equal(existsSync(log), false);
});

test("modelRoles.judge: it judges, and a list's next stands in", async (t) => {
  const l = await lab(t, [{ status: 500 }, { say: '{"effort":"high"}' }, { say: "ok" }]);
  config(l, { modelRoles: { judge: ["judge-one", "judge-two"] }, chat: { think: "auto" } });
  const r = await run(
    l.env,
    ["chat", l.src, "--model", "m", "--url", l.url, "--approve", "never"],
    "a hard one\n",
  );
  assert.deepEqual(
    l.asked.map((x) => x.body.model),
    ["judge-one", "judge-two", "m"],
    r.out + r.err,
  );
  assert.equal(l.asked[2].body.reasoning_effort, "high");
});

// Every place a key could go is a stand-in, never this computer's keychain.
const keyring = (l) => {
  const log = join(l.root, "keychain.log");
  const program = join(l.root, "keychain");
  writeFileSync(program, `#!/bin/sh\nif [ "$1" = -i ]; then cat >> "${log}"; else exit 44; fi\n`);
  chmodSync(program, 0o755);
  l.env.AGENT_KEYCHAIN = program;
  return log;
};

test("bare terminal can postpone login and choose a local model without sending a prompt", async (t) => {
  const l = await lab(t, []);
  delete l.env.AGENT_API_KEY;
  delete l.env.DEEPSEEK_API_KEY;
  l.env.TERM_PROGRAM = "BloodTerminal";
  keyring(l);
  const piped = await run(l.env, []);
  assert.notEqual(piped.code, 0);
  assert.match(piped.err, /subcommand/);
  const ui = await typing(t, l);
  await ui.see(/Which provider/);
  ui.type("\r");
  await ui.see(/Ask a question/);
  const bar = await ui.see(/\]7501;state=idle:id=composer:bar=([A-Za-z0-9+/=]+)/);
  assert.match(Buffer.from(bar[1], "base64").toString(), /^model\tNo model connected$/m);
  assert.doesNotMatch(ui.all(), /Which symbols|Which colours/);
  ui.type("draft only\r");
  await ui.see(/Your draft is still here/);
  ui.type("\x15/model ollama/local-demo\r");
  await ui.see(/model: ollama\/local-demo/);
  ui.type("/quit\r");
  assert.equal(l.asked.length, 0);
});

test("skip leaves setup and slash exposes commands with Tab selection and model status", async (t) => {
  const l = await lab(t, []);
  delete l.env.AGENT_API_KEY;
  keyring(l);
  const r = await l.type([
    ["Which provider", "skip\r"],
    ["Ask a question", "/"],
    ["Sign in to a provider", "\t"],
    ["› /model ", "\x15/quit\r"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.doesNotMatch(r.out, /Which symbols|Which colours/);
  assert.match(r.out, /agent setup/);
  assert.match(r.out, /Switch the model for this chat[^\r\n]*m/);
  assert.match(r.out, /Plan changes with files locked[^\r\n]*off/);
  assert.equal(l.asked.length, 0);
});

test("setup offers enabled models from local config without querying the provider", async (t) => {
  const l = await lab(t, []);
  config(l, {
    providers: {
      demo: { url: l.url, models: ["one", { id: "two" }, "one", "hidden-model"] },
      blocked: { url: l.url },
      cacheWarming: "off",
    },
    disabledProviders: ["blocked"],
    enabledModels: ["demo/one", "demo/two"],
  });
  const ui = await typing(t, l, "setup");
  await ui.see(/Which provider/);
  await ui.see(/demo/);
  assert.doesNotMatch(ui.all(), /cacheWarming|blocked/);
  ui.type("demo\r");
  await ui.see(/Configured models for demo/);
  await ui.see(/2 +two/);
  assert.doesNotMatch(ui.all(), /hidden-model|3 +one/);
  ui.type("2\r");
  await ui.see(/new chats start on demo\/two/);
  const saved = JSON.parse(readFileSync(join(l.env.AGENT_CONFIG, "config.json"), "utf8"));
  assert.equal(saved.modelRoles.default, "demo/two");
  assert.equal(l.asked.length, 0);
});

test("BloodTerminal account setup persists the selected model and keeps later picks local to chat", async (t) => {
  const l = await lab(t, []);
  delete l.env.AGENT_API_KEY;
  delete l.env.DEEPSEEK_API_KEY;
  delete l.env.AGENT_INSIDE;
  keyring(l);
  l.env.TERM_PROGRAM = "BloodTerminal";
  l.env.BTERM_OMP_HOME = "1";
  l.env.AGENT_OVERLAY = JSON.stringify({
    providers: {
      studio: {
        url: l.url,
        models: ["small", { id: "large", contextWindow: 32000 }, "hidden"],
      },
    },
    enabledModels: { enabledModels: ["studio/small", "studio/large"] },
  });
  const ui = await typing(t, l, "chat", "--model", "studio/small");
  await ui.see(/Press Enter to begin/);
  ui.type("\r");
  await ui.see(/omp · Blood \| providers \|/);
  ui.type("studio");
  await ui.see(/> studio \| Local/);
  ui.type("\r");
  await ui.see(/omp · Blood \| models \| 2/);
  await ui.see(/studio\/large \| Configured \| 32k/);
  assert.doesNotMatch(ui.all(), /studio\/hidden/);
  ui.type("\x1b[98;1~");
  await ui.see(/Ask a question/);
  const saved = () => JSON.parse(readFileSync(join(l.env.AGENT_CONFIG, "config.json"), "utf8"));
  assert.equal(saved().modelRoles.default, "studio/large");
  ui.type("/model\r");
  await ui.see(/> studio\/large \| Current/);
  ui.type("\x1b[A\r");
  await ui.see(/Ask a question/);
  ui.type("keep this draft");
  await ui.see(/keep this draft/);
  ui.type("\x1bp");
  await ui.see(/> studio\/small \| Current/);
  ui.type("\x1b[B\r");
  await ui.see(/keep this draft/);
  ui.type("\x15");
  ui.type("/model pick\r");
  await ui.see(/> studio\/large \| Current/);
  ui.type("\x1b");
  await ui.see(/Ask a question/);
  ui.type("/login\r");
  await ui.see(/omp · Blood \| login \|/);
  ui.type("\x1b");
  await ui.see(/Ask a question/);
  ui.type("/quit\r");
  assert.equal(saved().modelRoles.default, "studio/large");
  assert.equal(l.asked.length, 0);
});

test("startup.setupWizard asks once for provider, key and model", async (t) => {
  const l = await lab(t, []);
  delete l.env.AGENT_API_KEY;
  const stored = keyring(l);
  const leave = [["› ", "/quit\r"]];
  const first = await l.type([
    ["number or a name", "nosuch\r"],
    ["there is no provider nosuch", "3\r"],
    ["Where does the key", "1\r"],
    ["The key: ", "\r"],
    ["no key was given", "1\r"],
    ["The key: ", "sk-typed-here\r"],
    ["Which model", "some/model\r"],
    ["Which symbols", "nerd\r"],
    ["Which shape", "2\r"],
    ["Which colours", "purple\r"],
    ["there is no purple", "light\r"],
    ...leave,
  ]);
  assert.match(first.out, /stored/);
  assert.match(first.out, /agent models openrouter/);
  assert.match(first.out, /new chats start on openrouter\/some\/model/);
  assert.doesNotMatch(first.out, /sk-typed-here/);
  const hex = Buffer.from("sk-typed-here").toString("hex");
  assert.match(readFileSync(stored, "utf8"), new RegExp(`add-generic-password .*${hex}`));
  const kept = JSON.parse(readFileSync(join(l.env.AGENT_CONFIG, "config.json"), "utf8"));
  assert.equal(kept.modelRoles.default, "openrouter/some/model");
  assert.equal(kept.symbolPreset ?? kept.chat.symbolPreset, "nerd");
  assert.equal(kept.composer.shape, "band");
  assert.equal(kept.theme.dark, "light");
  assert.doesNotMatch((await l.type(leave)).out, /Setting up, once/);
});

test("the setup steps are not asked of a chat that a program started", async (t) => {
  const l = await lab(t, []);
  delete l.env.AGENT_API_KEY;
  keyring(l);
  l.env.AGENT_INSIDE = "1";
  assert.doesNotMatch((await l.type([["› ", "/quit\r"]])).out, /Setting up, once/);
});

test("every step of the setup can be left out", async (t) => {
  const l = await lab(t, []);
  delete l.env.AGENT_API_KEY;
  keyring(l);
  const { code, out } = await l.type([
    ["number or a name", "\r"],
    ["Which model", "\r"],
    ["Which symbols", "\r"],
    ["Which shape", "\r"],
    ["Which colours", "\r"],
    ["› ", "/quit\r"],
  ]);
  assert.equal(code, 0, out);
});

test("setup at a terminal asks the steps, each left out with Enter (Linux)", async (t) => {
  if (process.platform !== "linux") return t.skip("script(1) of Linux");
  const l = await lab(t, []);
  const steps = [
    ["Which provider", "\n"],
    ["Which model", "picked/one\n"],
    ["Which symbols", "3\n"],
    ["Which shape", "\n"],
    ["Which colours", "\n"],
  ];
  const child = spawn("script", ["-qec", `${BIN} setup`, "/dev/null"], { env: l.env });
  let out = "";
  child.stdout.setEncoding("utf8").on("data", (d) => {
    out += d;
    if (steps.length && out.includes(steps[0][0])) child.stdin.write(steps.shift()[1]);
  });
  const code = await new Promise((done) => child.on("close", done));
  assert.equal(code, 0, out);
  assert.equal(steps.length, 0, out);
  const kept = JSON.parse(readFileSync(join(l.env.AGENT_CONFIG, "config.json"), "utf8"));
  assert.equal(kept.modelRoles.default, "picked/one");
  assert.equal(kept.symbolPreset ?? kept.chat.symbolPreset, "ascii");
  assert.equal(kept.composer, undefined);
});

test("startup.showSplash draws the name, unless startup.quiet", async (t) => {
  const l = await lab(t, []);
  for (const [startup, drawn] of [
    [{ showSplash: true }, true],
    [{ showSplash: true, quiet: true }, false],
    [{}, false],
  ]) {
    config(l, { startup });
    const { out } = await l.type([["› ", "/quit\r"]]);
    assert.equal(out.includes("|___/"), drawn, out);
  }
});

test("archive.enabled: eval cells read the prompts, projects and chats of before", async (t) => {
  const code = [
    "print(await archive.prompts(query='blue'))",
    "print(await archive.projects())",
    "print(await archive.sessions(limit=5))",
  ].join("\n");
  const l = await lab(t, [
    { say: "noted" },
    call("eval", { language: "py", code }),
    call("eval", { language: "js", code: "await archive.prompts({ query: 'door' })" }),
    { say: "ok" },
  ]);
  config(l, { archive: { enabled: true } });
  await l.pipe("remember the blue door\n");
  await l.pipe("look back\n");
  const about = l.asked[1].body.tools.find((x) => x.function.name === "eval").function.description;
  assert.match(about, /archive\.prompts/);
  const said = (k) => l.asked[k].body.messages.at(-1).content;
  assert.match(said(2), /"prompt":"remember the blue door"/);
  assert.match(said(2), /"root":/);
  assert.match(said(2), /"turns":1/);
  assert.match(said(3), /blue door/);
});

test("modelProviderOrder: a bare name goes to the first provider that lists it", async (t) => {
  for (const [modelProviderOrder, asked] of [
    [["second", "first"], "/second/"],
    [["first"], "/first/"],
  ]) {
    const l = await lab(t, []);
    const paths = [];
    const server = createServer((req, res) => {
      paths.push(req.url);
      req.resume();
      res.end(
        `data: ${JSON.stringify({ choices: [{ index: 0, delta: { content: "ok" } }] })}\n\ndata: [DONE]\n\n`,
      );
    });
    await new Promise((done) => server.listen(0, "127.0.0.1", done));
    t.after(() => server.close());
    const at = `http://127.0.0.1:${server.address().port}`;
    const provider = (name) => ({ url: `${at}/${name}/v1`, models: [{ id: "shared-model" }] });
    config(l, {
      providers: { first: provider("first"), second: provider("second") },
      modelProviderOrder,
    });
    const words = ["chat", l.src, "--model", "shared-model", "--approve", "never"];
    const r = await run(l.env, words, "hi\n");
    assert.ok(paths[0]?.startsWith(asked), `${paths.join()} ${r.out} ${r.err}`);
  }
});

test("modelTags: /model shows the roles of a model under their names", async (t) => {
  const l = await lab(t, []);
  const server = createServer((req, res) =>
    res.end(JSON.stringify({ data: [{ id: "m" }, { id: "other" }] })),
  );
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  t.after(() => server.close());
  config(l, {
    modelRoles: { default: "m", reviewer: "other" },
    modelTags: { reviewer: { name: "Reads the diff" } },
  });
  const url = `http://127.0.0.1:${server.address().port}/v1`;
  const { out } = await run(l.env, ["chat", l.src, "--model", "m", "--url", url], "/model\n");
  assert.match(out, /m {2}\[default\]/);
  assert.match(out, /other {2}\[Reads the diff\]/);
});

test("dev.perfSampling: a run is profiled, and the hot functions are summed", async (t) => {
  const l = await lab(t, [call("bash", { command: "sleep 3" }), { say: "ok" }]);
  const sampler = join(l.root, "sampler");
  writeFileSync(
    sampler,
    "#!/bin/sh\nsleep 0.3\nprintf 'Sort by top of stack, same collapsed:\\n        hot_one  (in agent)        7\\n\\n'\n",
    { mode: 0o755 },
  );
  l.env.AGENT_SAMPLE = sampler;
  l.env.AGENT_SAMPLE_EVERY = "0";
  config(l, { dev: { perfSampling: true } });
  await l.pipe("go\n", "--approve", "never");
  const sums = readFileSync(join(l.env.AGENT_STATE, "perf", "hotspots.tsv"), "utf8");
  const [, count] = sums.match(/^(\d+)\thot_one \(in agent\)$/m) ?? [];
  assert.ok(Number(count) >= 14 && Number(count) % 7 === 0, sums);
  const stall = readFileSync(join(l.env.AGENT_STATE, "perf", "longest-stall-ms"), "utf8");
  assert.match(stall, /^\d+\n$/);
});

// An Ollama of its own: the tags it holds, and what its native chat was asked.
async function ollama(t, tags) {
  const native = [];
  const server = createServer(async (req, res) => {
    let body = "";
    for await (const chunk of req) body += chunk;
    if (req.url === "/api/tags")
      return res.end(JSON.stringify({ models: tags.map((name) => ({ name })) }));
    if (req.url === "/api/chat") {
      native.push(JSON.parse(body));
      return res.end(JSON.stringify({ message: { content: "A small title" } }));
    }
    res.end(
      `data: ${JSON.stringify({ choices: [{ index: 0, delta: { content: "ok" } }] })}\n\ndata: [DONE]\n\n`,
    );
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  t.after(() => server.close());
  return { native, url: `http://127.0.0.1:${server.address().port}/v1` };
}

test("tinyModelDevice and tinyModelDtype are Ollama's num_gpu and tag", async (t) => {
  for (const [providers, model, sent, said] of [
    [{ tinyModelDevice: "cpu" }, "tiny:1b", { num_gpu: 0 }],
    [{ tinyModelDevice: "gpu", tinyModelDtype: "q8" }, "tiny:1b-q8_0", { num_gpu: 999 }],
    [{ tinyModelDtype: "fp16" }, undefined, undefined, /Ollama holds no fp16 form of tiny:1b/],
    [{ tinyModelDevice: "metal" }, "tiny:1b", { num_gpu: 999 }],
    [{ tinyModelDevice: "abacus" }, undefined, undefined, /there is no device abacus/],
  ]) {
    const l = await lab(t, []);
    const o = await ollama(t, ["tiny:1b", "tiny:1b-q8_0"]);
    config(l, {
      providers: { ...providers, ollama: { url: o.url } },
      chat: { titles: "ollama/tiny:1b" },
    });
    const { out } = await l.pipe("hello\n", "--model", "ollama/tiny:1b");
    assert.equal(o.native[0]?.model, model, out);
    assert.deepEqual(o.native[0]?.options, sent, out);
    if (said) assert.match(out, said);
  }
});

test("cacheWarmingStrategy: a long tool call is bridged by summing up while the cache is warm", async (t) => {
  for (const [cacheWarmingStrategy, bridged] of [
    ["auto", true],
    ["compact", true],
    ["keepalive", false],
    [undefined, false],
  ]) {
    let turns = 0;
    const answer = (body) => {
      if (JSON.stringify(body.messages.at(-1)).includes("Write down what is needed"))
        return { say: "THE-SUMMARY" };
      if (body.stream === false) return { say: "" };
      turns += 1;
      return turns === 2 ? call("bash", { command: "sleep 6" }) : { say: `answer ${turns}` };
    };
    const l = await lab(t, Array(8).fill(answer));
    config(l, {
      providers: {
        cacheWarming: "streaming",
        cacheWarmingStrategy,
        cacheWarmingCompactTokens: 1,
        cacheWarmingCompactPercent: 0,
      },
      cache: { warmEvery: 1, warmMost: 1 },
      compaction: { keep_recent_tokens: 10 },
    });
    await l.pipe("the first question\nsecond\n", "--approve", "never");
    const summaries = l.asked.filter((x) =>
      JSON.stringify(x.body).includes("Write down what is needed"),
    );
    assert.equal(summaries.length, bridged ? 1 : 0, String(cacheWarmingStrategy));
    const last = JSON.stringify(l.asked.at(-1).body.messages);
    assert.equal(last.includes("THE-SUMMARY"), bridged, last);
    assert.equal(last.includes("the first question"), !bridged, last);
  }
});

test("BloodTerminal stays in omp after a model pick with an imported band composer", async (t) => {
  const l = await lab(t, []);
  l.env.TERM_PROGRAM = "BloodTerminal";
  l.env.BTERM_OMP_HOME = "1";
  const ids = ["studio/small", "studio/team/large"];
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  writeFileSync(
    join(l.env.AGENT_CONFIG, "config.json"),
    JSON.stringify({
      chat: { engine: "omp", symbolPreset: "nerd" },
      modelRoles: { default: ids[0] },
      composer: { shape: "band" },
      ompImport: {
        providers: [{ id: "studio", accounts: 2 }],
        models: ids.map((id) => ({ id })),
        recent: ids,
      },
    }),
  );
  const ui = await typing(t, l, "chat");
  await ui.see(/(?:Ask a question|╰─)/);
  ui.type("/model\r");
  await ui.see(/> studio\/small \| Current/);
  ui.type("\x1b[B\r");
  await ui.see(/╭─ omp · Blood/);
  await ui.see(/Ask a question/);
  ui.type("unfinished draft");
  await ui.see(/unfinished draft/);
  ui.type("\x1bp");
  await ui.see(/> studio\/team\/large \| Current/);
  ui.type("\x1b[98;1~");
  await ui.see(/╭─ omp · Blood/);
  await ui.see(/unfinished draft/);
  ui.type("\x15/quit\r");
  assert.equal(l.asked.length, 0);
});

test("BloodTerminal opens Git and moves the same draft only after Move here", async (t) => {
  const l = await lab(t, []);
  l.env.TERM_PROGRAM = "BloodTerminal";
  l.env.BTERM_OMP_HOME = "1";
  mkdirSync(join(l.src, "folder space"));
  const ui = await typing(t, l, "chat");
  await ui.see(/Ask a question/);
  ui.type("keep draft");
  await ui.see(/keep draft/);
  ui.type("\x1b[95;2~");
  await ui.see(/greet\.txt/);
  ui.type("\x1b");
  await ui.see(/keep draft/);
  ui.type("\x1b[95;1~");
  await ui.see(/folder space\//);
  ui.type("space\r");
  await ui.see(/Folder: [^\r\n]*folder space/);
  ui.type("\x1b");
  await ui.see(/keep draft/);
  ui.type("\x1b[95;1~");
  await ui.see(/folder space\//);
  ui.type("\x1b[98;2~");
  await ui.see(/Folder: [^\r\n]*folder space/);
  ui.type("\x1b[98;0~");
  await ui.see(/keep draft/);
  ui.type("\x1b[95;1~");
  await ui.see(/Folder: [^\r\n]*folder space/);
  ui.type("\x1b");
  await ui.see(/keep draft/);
  ui.type("\x15/quit\r");
  assert.equal(l.asked.length, 0);
});

test("BloodTerminal keeps predictions and wrapped drafts in the native composer", async (t) => {
  const l = await lab(t, []);
  await l.pipe("rename the harbour module\n");
  l.env.TERM_PROGRAM = "BloodTerminal";
  l.env.BTERM_OMP_HOME = "1";
  const ui = await typing(t, l, "chat");
  await ui.see(/Ask a question/);
  const sent = l.asked.length;
  ui.type("@gre");
  await ui.see(/@.*greet\.txt/);
  assert.match(ui.all(), /╭─ omp · Blood/);
  ui.type("\x1b[99;0~");
  await ui.see(/@greet\.txt /);
  assert.match(ui.all(), /╭─ omp · Blood/);
  ui.type("\x15");
  await ui.see(/Ask a question/);
  ui.type("rena");
  await ui.see(/me the harbour/);
  assert.match(ui.all(), /╭─ omp · Blood/);
  ui.type("x");
  await ui.see(/renax/);
  assert.match(ui.all(), /╭─ omp · Blood/);
  ui.type(" ab".repeat(540) + " tail");
  await ui.see(/tail/);
  assert.match(ui.all(), /╭─ omp · Blood/);
  ui.type("\x15/quit\r");
  assert.equal(l.asked.length, sent);
});

test("BloodTerminal keeps one TSP editor for text, suggestions and caret updates", async (t) => {
  const l = await lab(t, []);
  await l.pipe("rename the harbour module\n");
  Object.assign(l.env, { TERM_PROGRAM: "BloodTerminal", BTERM_OMP_HOME: "1", BTERM_OMP_TSP: "1" });
  const ui = await typing(t, l, "chat");
  await ui.see(/"k":"editor"/);
  ui.type("rena");
  await ui.see(/"ghost":"me the harbour/);
  assert.doesNotMatch(ui.all(), /_tsp;o;|╭─ omp · Blood/);
  ui.type("\x15@gre");
  await ui.see(/"choices":\[.*greet\.txt/);
  ui.type("\x1b[99;0~");
  await ui.see(/"text":"@greet\.txt /);
  ui.type("\x15a🌱");
  await ui.see(/"text":"a🌱","cursor":3/);
  ui.type("\x1b[D");
  await ui.see(/"text":"a🌱","cursor":1/);
  ui.type("\x1b[94;0;5~");
  await ui.see(/"text":"a🌱","cursor":3/);
  ui.type("\x15" + "x".repeat(82));
  await ui.see(/x\\nx+/);
  ui.type("\x1b[94;0;2~");
  await ui.see(/"cursor":2,/);
  ui.type("\x05\x15/quit\r");
  await ui.see(/_tsp;x;/);
});

test("BloodTerminal keeps its native dock in a narrow pane below the ANSI cutoff", async (t) => {
  const l = await lab(t, []);
  Object.assign(l.env, {
    TERM_PROGRAM: "BloodTerminal",
    BTERM_OMP_HOME: "1",
    BTERM_OMP_TSP: "1",
    BLOOD_TEST_COLUMNS: "40",
  });
  const ui = await typing(t, l, "chat");
  await ui.see(/"k":"editor"/);
  ui.type("keep my draft");
  await ui.see(/"text":"keep my draft"/);
  assert.doesNotMatch(ui.all(), /_tsp;x;|╭─ omp · Blood/);
  ui.type("\x15/quit\r");
  await ui.see(/_tsp;x;/);
});
