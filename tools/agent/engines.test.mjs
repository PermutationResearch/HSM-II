// Codex and omp in a chat, played by small programs that speak as they do.
import assert from "node:assert/strict";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { lab, typing } from "./chat-bench.mjs";

const CODEX = `#!/usr/bin/env python3
import json,os,sys
log=open(os.environ["TOLD"],"a")
log.write(json.dumps({"argv":sys.argv[1:]})+"\\n");log.flush()
if sys.argv[1]=="mcp":
    if os.path.exists(os.environ["TOLD"]+".old"): sys.exit(2)
    servers=[{"name":os.environ.get("SERVER","my notes"),"enabled":True}]
    if "plugins" not in sys.argv or "apps" not in sys.argv: servers.append({"name":"plugin-only","enabled":True})
    print(json.dumps(servers));sys.exit(0)
def out(x): print(json.dumps(x),flush=True)
if sys.argv[1]=="exec":
    out({"type":"thread.started","thread_id":"t-old"})
    out({"type":"item.completed","item":{"type":"agent_message","text":"all at once"}})
    out({"type":"turn.completed"});sys.exit(0)
for l in sys.stdin:
    m=json.loads(l);log.write(l);log.flush()
    if m.get("method")=="initialize": out({"id":m["id"],"result":{}})
    elif m.get("method") in("thread/start","thread/resume"): out({"id":m["id"],"result":{"thread":{"id":"t-9"}}})
    elif m.get("method")=="turn/start":
        p={"threadId":"t-9","turnId":"u"}
        out({"id":m["id"],"result":{"turn":{"id":"u"}}})
        out({"id":77,"method":"item/permissions/requestApproval","params":p})
        if "fail" in m["params"]["input"][0]["text"]:
            out({"method":"turn/completed","params":{"threadId":"t-9","turn":{"id":"u","status":"failed","error":{"message":"no more quota"}}}});continue
        call={"type":"mcpToolCall","id":"c","server":"agent","tool":"read","arguments":{"path":"greet.txt"},"status":"inProgress"}
        out({"method":"item/started","params":{**p,"item":call}})
        out({"method":"item/completed","params":{**p,"item":{**call,"result":{"content":[{"type":"text","text":"hello"}]}}}})
        out({"method":"item/agentMessage/delta","params":{"threadId":"someone else","itemId":"x","delta":"NOT OURS"}})
        for d in ["It ","says ","hello."]: out({"method":"item/agentMessage/delta","params":{**p,"itemId":"a","delta":d}})
        out({"method":"item/completed","params":{**p,"item":{"type":"agentMessage","id":"a","text":"It says hello."}}})
        out({"method":"turn/completed","params":{"threadId":"t-9","turn":{"id":"u","status":"completed"}}})
`;
const OMP = `#!/usr/bin/env python3
import json,os,sys
open(os.environ["TOLD"],"a").write(json.dumps({"argv":sys.argv[1:]})+"\\n")
def out(x): print(json.dumps(x),flush=True)
def d(kind,text=""): out({"type":"message_update","message":{"role":"assistant","content":[]},"assistantMessageEvent":{"type":kind,"delta":text}})
out({"type":"agent_start"})
out({"type":"tool_execution_start","toolCallId":"1","toolName":"mcp__agent_read","args":{"path":"greet.txt"}})
out({"type":"tool_execution_end","toolCallId":"1","toolName":"mcp__agent_read","result":{"content":[{"type":"text","text":"hello"}]}})
for x in ["One ","two."]: d("text_delta",x)
d("text_end")
out({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"One two."}],"usage":{"cost":{"total":0.25}}}})
`;

/** A chat with an engine of someone else, and what that was told. */
async function with_engine(t, name, body) {
  const l = await lab(t, []);
  const bin = join(l.root, "bin");
  mkdirSync(bin);
  writeFileSync(join(bin, name), body);
  chmodSync(join(bin, name), 0o755);
  l.env.PATH = `${bin}:${process.env.PATH}`;
  l.env.TOLD = join(l.root, "told");
  l.told = () => {
    const text = existsSync(l.env.TOLD) ? readFileSync(l.env.TOLD, "utf8").trim() : "";
    return text ? text.split("\n").map((x) => JSON.parse(x)) : [];
  };
  return l;
}

test("Codex answers word by word, with only our tools", async (t) => {
  const l = await with_engine(t, "codex", CODEX);
  const r = await l.pipe("what does it say?\nand again\n", "--engine", "codex");
  assert.equal(r.code, 0, r.err);
  assert.match(r.out, /read[^]*greet\.txt[^]*It says hello\./u);
  assert.equal(r.out.match(/It says hello\./gu).length, 2, "said once for each question");
  assert.ok(!r.out.includes("NOT OURS"));
  const told = l.told();
  const server = told.find((x) => x.argv?.[0] === "app-server").argv.join(" ");
  const discovery = told.find((x) => x.argv?.[0] === "mcp").argv.join(" ");
  assert.match(discovery, /--disable apps/);
  assert.match(discovery, /--disable plugins/);
  assert.doesNotMatch(server, /mcp_servers\.plugin-only/);
  assert.match(server, /--disable shell_tool --disable unified_exec/);
  assert.match(server, /mcp_servers\.my notes\.enabled=false/);
  assert.match(server, /sandbox_mode="read-only"/);
  if (process.env.TEST_MANAGED_BLOOD === "1") {
    assert.ok(server.includes('mcp_servers.agent.env_vars=["OMP_BLOOD_RUN"]'));
  } else {
    assert.ok(!server.includes("OMP_BLOOD_RUN"));
  }
  const asked = told.filter((x) => x.method);
  assert.deepEqual(
    asked.map((x) => x.method).filter((m) => m.startsWith("t")),
    ["thread/start", "turn/start", "thread/resume", "turn/start"],
  );
  assert.equal(asked.find((x) => x.method === "thread/resume").params.threadId, "t-9");
  assert.equal(told.find((x) => x.id === 77).error.code, -32601, "it may not ask for more");
  const bad = await l.pipe("fail now\n", "--engine", "codex");
  assert.match(bad.out, /no more quota/);
});

test("a Codex whose own servers cannot be turned off is used the older way", async (t) => {
  const l = await with_engine(t, "codex", CODEX);
  writeFileSync(`${l.env.TOLD}.old`, "");
  const r = await l.pipe("hi\n", "--engine", "codex");
  assert.match(r.out, /all at once/);
  assert.ok(l.told().some((x) => x.argv?.includes("--ignore-user-config")));
  rmSync(`${l.env.TOLD}.old`);
  l.env.SERVER = "a.b";
  assert.match((await l.pipe("hi\n", "--engine", "codex")).out, /all at once/);
  assert.ok(!l.told().some((x) => x.argv?.[0] === "app-server"));
});

test("omp answers word by word", async (t) => {
  const l = await with_engine(t, "omp", OMP);
  const model = "test-provider/team/model:Q8_0";
  const r = await l.pipe("count\nagain\n", "--engine", "omp", "--model", model);
  assert.equal(r.code, 0, r.err);
  assert.match(r.out, /read[^]*greet\.txt[^]*One two\./u);
  assert.equal(r.out.match(/One two\./gu).length, 2);
  assert.match(r.out, /\$0\.250/);
  for (const { argv } of l.told()) {
    assert.ok(argv.includes("--model"));
    assert.equal(argv[argv.indexOf("--model") + 1], model);
    assert.ok(!argv.includes("--api-key"));
  }
  assert.ok(l.told()[1].argv.includes("--continue"));
});

// Claude only has to say what it was asked: the words are what is looked at.
const CLAUDE_TOLD = `#!/usr/bin/env python3
import json,os,sys
open(os.environ["TOLD"],"a").write(json.dumps({"argv":sys.argv[1:]})+"\\n")
`;

test("no engine is sent `off` or `persistent` as a word it refuses", async (t) => {
  for (const [word, claude, codex, pi] of [
    ["off", undefined, "none", "off"],
    ["persistent", "high", "high", "high"],
  ]) {
    for (const [name, body] of [
      ["claude", CLAUDE_TOLD],
      ["codex", CODEX],
      ["omp", OMP],
    ]) {
      const l = await with_engine(t, name, body);
      await l.pipe("hi\n", "--engine", name, "--think", word);
      const told = l.told();
      const argv = told.flatMap((x) => x.argv ?? []);
      const after = (flag) => (argv.includes(flag) ? argv[argv.indexOf(flag) + 1] : undefined);
      assert.ok(told.length, `${name} ${word}`);
      if (name === "claude") assert.equal(after("--effort"), claude, word);
      if (name === "omp") assert.equal(after("--thinking"), pi, word);
      if (name === "codex") {
        const turn = told.find((x) => x.method === "turn/start");
        assert.equal(turn?.params.effort, codex, word);
      }
    }
  }
});

// Reassemble a frame only on its final APC, just as the terminal does.
function transcriptUpdates(wire) {
  const events = [];
  const updates = [];
  let pending = "";
  for (const [, chunk, more, body] of wire.matchAll(
    /\x1b_tsp;f;(?:c=([^;]+);(m=1;)?)?([^\x1b]+)\x1b\\/g,
  )) {
    assert.ok(Buffer.byteLength(body) <= 65536);
    if (chunk) pending += body;
    if (more) continue;
    const frame = JSON.parse(chunk ? pending : body);
    pending = "";
    for (const [op, field, value, , node] of frame.ops) {
      const props =
        op === "add" && field === "dock"
          ? node.c[0].p
          : op === "set" && field === "input"
            ? value
            : null;
      if (!props) continue;
      assert.ok(props.event_base <= events.length);
      events.length = props.event_base;
      events.push(...props.events);
      updates.push(events.slice());
    }
  }
  return updates;
}

test("BloodTerminal opens the transcript for --say before the first editor paint", async (t) => {
  const first = "Read this before the editor opens.";
  const reply = "A long line should wrap only in the viewport. ".repeat(6).trim();
  const l = await lab(t, [{ say: reply }, { say: "Follow-up." }]);
  Object.assign(l.env, {
    TERM_PROGRAM: "BloodTerminal",
    BTERM_OMP_HOME: "1",
    BTERM_OMP_TSP: "1",
    BLOOD_TEST_COLUMNS: "55",
  });
  const ui = await typing(
    t,
    l,
    "chat",
    "--engine",
    "local",
    "--model",
    "m",
    "--url",
    l.url,
    "--say",
    first,
  );
  await ui.see(/"busy":false/);
  let wire = ui.all();
  const completed = (kind) =>
    transcriptUpdates(wire)
      .at(-1)
      .filter((e) => e.kind === kind && e.state === "done")
      .map((e) => e.text);
  assert.deepEqual(completed("user"), [first]);
  assert.deepEqual(completed("reply"), [reply]);
  ui.type("again\r");
  await ui.see(/Follow-up\.[^]*"busy":false/);
  wire += ui.all();
  assert.deepEqual(completed("user"), [first, "again"]);
  assert.deepEqual(completed("reply"), [reply, "Follow-up."]);
  assert.equal(wire.match(/_tsp;o;/g)?.length, 1);
  assert.doesNotMatch(
    wire.replace(/\x1b_tsp;[^\x1b]+\x1b\\/g, ""),
    /Read this before|A long line|Follow-up\./,
  );
  ui.type("/quit\r");
  await ui.see(/_tsp;x;/);
});

for (const [mode, config] of Object.entries({
  "TSP disabled": null,
  "program status disabled": { terminal: { programStatus: false } },
  Vim: { chat: { vim: true } },
  "IME-safe cursor": { tui: { imeSafeCursor: true } },
  "soft cursor": { showHardwareCursor: false },
  ASCII: { chat: { symbolPreset: "ascii" } },
  "box composer": { composer: { shape: "box" } },
})) {
  test("BloodTerminal leaves --say and the next turn in the terminal with " + mode, async (t) => {
    const l = await lab(t, [{ say: "First visible." }, { say: "Still visible." }]);
    mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
    writeFileSync(join(l.env.AGENT_CONFIG, "config.json"), JSON.stringify(config ?? {}));
    Object.assign(l.env, {
      TERM_PROGRAM: "BloodTerminal",
      BTERM_OMP_HOME: "1",
      BTERM_OMP_TSP: config ? "1" : "0",
    });
    const ui = await typing(
      t,
      l,
      "chat",
      "--engine",
      "local",
      "--model",
      "m",
      "--url",
      l.url,
      "--say",
      "first",
    );
    await ui.see(/First visible\./);
    assert.doesNotMatch(ui.all(), /_tsp;[of];/);
    ui.type("second\r");
    await ui.see(/Still visible\./);
    assert.doesNotMatch(ui.all(), /_tsp;[of];/);
    ui.type("/quit\r");
  });
}

test("BloodTerminal accepts an initial omp --say turn with a tool call", async (t) => {
  const l = await with_engine(t, "omp", OMP);
  Object.assign(l.env, { TERM_PROGRAM: "BloodTerminal", BTERM_OMP_HOME: "1", BTERM_OMP_TSP: "1" });
  const ui = await typing(
    t,
    l,
    "chat",
    "--engine",
    "omp",
    "--model",
    "studio/small",
    "--say",
    "read once",
  );
  await ui.see(/One two\.[^]*"busy":false/);
  const events = transcriptUpdates(ui.all()).at(-1);
  assert.equal(events[0]?.text, "read once");
  assert.ok(events.some((e) => e.kind === "tool" && e.title.includes("greet.txt")));
  assert.equal(events.findLast((e) => e.kind === "reply" && e.state === "done")?.text, "One two.");
  ui.type("/quit\r");
  await ui.see(/_tsp;x;/);
});

test("BloodTerminal keeps a single TSP dock through omp tool output and streaming", async (t) => {
  const l = await with_engine(t, "omp", OMP);
  Object.assign(l.env, { TERM_PROGRAM: "BloodTerminal", BTERM_OMP_HOME: "1", BTERM_OMP_TSP: "1" });
  const ui = await typing(t, l, "chat", "--engine", "omp", "--model", "studio/small");
  await ui.see(/"k":"editor"/);
  let wire = "";
  for (const message of ["write code", "continue"]) {
    ui.type(message + "\r");
    await ui.see(/"busy":true[^]*greet\.txt[^]*One two\.[^]*"busy":false/);
    assert.doesNotMatch(ui.all(), /_tsp;[ox];|╭─ omp ·/);
    assert.match(
      ui.all(),
      /"chat":true,"voice":"","sendable":false,"busy":true,"bar":"[^"]*studio\/small/,
    );
    wire += ui.all();
    assert.doesNotMatch(wire.replace(/\x1b_tsp;[^\x1b]+\x1b\\/g, ""), /greet\.txt|One two\./);
    const updates = transcriptUpdates(wire);
    const tools = updates.flat().filter((e) => e.kind === "tool");
    const running = tools.findLast((e) => e.state === "running");
    assert.equal(running.title, "Read · greet.txt");
    assert.ok(tools.some((e) => e.id === running.id && e.state === "done"));
    assert.ok(updates.some((events) => events.at(-1)?.text === "One "));
    assert.equal(
      updates.at(-1).findLast((e) => e.kind === "reply" && e.state === "done")?.text,
      "One two.",
    );
    assert.equal(
      updates
        .at(-1)
        .filter((e) => e.kind === "user")
        .at(-1).text,
      message,
    );
  }
  ui.type("next draft");
  await ui.see(/"text":"next draft"/);
  assert.doesNotMatch(ui.all(), /_tsp;[ox];/);
  ui.type("\x15/quit\r");
  await ui.see(/_tsp;x;/);
});

function nativeReplay(t) {
  const root = mkdtempSync(join(tmpdir(), "agent-context-"));
  t.after(() => rmSync(root, { recursive: true, force: true, maxRetries: 5 }));
  const src = join(root, "project");
  const config = join(root, "config");
  const stub = join(root, "fixture-omp");
  mkdirSync(src);
  mkdirSync(config);
  writeFileSync(
    join(config, "config.json"),
    JSON.stringify({ ompImport: { models: [{ id: "studio/small", contextWindow: 10000 }] } }),
  );
  const env = {
    PATH: process.env.PATH,
    HOME: root,
    AGENT_CONFIG: config,
    AGENT_STATE: join(root, "state"),
    AGENT_KEYCHAIN: "/usr/bin/false",
    OMP_BIN: stub,
    TERM_PROGRAM: "BloodTerminal",
    BTERM_OMP_HOME: "1",
    BTERM_OMP_TSP: "1",
  };
  // The local executable only replays JSON. No HTTP server or real provider.
  const replay = (usage, before = []) => {
    const event = {
      type: "message_end",
      message: { role: "assistant", content: [{ type: "text", text: "Done" }], usage },
    };
    const records = [...before, event].map((record) => JSON.stringify(record)).join("\n");
    writeFileSync(stub, "#!/bin/sh\nprintf '%s\\n' '" + records + "'\n", { mode: 0o700 });
  };
  return { src, env, replay };
}

test("BloodTerminal completion ranking uses explicit picks in the active chat without sending", async (t) => {
  const { src, env, replay } = nativeReplay(t);
  replay({ totalTokens: 75 });
  const ui = await typing(t, { src, env }, "chat", "--engine", "omp", "--model", "studio/small");
  await ui.see(/"k":"editor"/);
  ui.type("fixture\r");
  await ui.see(/"busy":true[^]*"chat":true[^]*"busy":false/);
  const menu = async () => {
    ui.type("\x15/");
    const [, rows] = await ui.see(/"chat":true[^]*?"choices":(\["  \/[^]*?\]),"selected":0/);
    return JSON.parse(rows).map((label) => label.trim().split(" ")[0]);
  };
  const first = await menu();
  assert.deepEqual(first.slice(0, 3), ["/model", "/login", "/settings"]);
  ui.type("\x1b[99;2~");
  await ui.see(/"text":"\/settings "/);
  assert.doesNotMatch(ui.all(), /"busy":true|_tsp;x;/);
  assert.deepEqual(await menu(), first);
  ui.type("\x1b[B\x1b[B\t");
  await ui.see(/"text":"\/settings "/);
  assert.doesNotMatch(ui.all(), /"busy":true|_tsp;x;/);
  assert.deepEqual(await menu(), ["/settings", ...first.filter((name) => name !== "/settings")]);
  ui.type("\r");
  await ui.see(/"text":"\/settings "[^]*"choices":\[\]/);
  assert.doesNotMatch(ui.all(), /"busy":true|_tsp;x;|command-[0-9]+/);
  ui.type("\x15/quit\r");
  await ui.see(/_tsp;x;/);
});

test("BloodTerminal context uses the latest measured omp counters without stale cache rows", async (t) => {
  const { src, env, replay } = nativeReplay(t);
  replay({ totalTokens: 6000, input: 5100, output: 300, cacheRead: 600, cacheWrite: 0 });
  const ui = await typing(t, { src, env }, "chat", "--engine", "omp", "--model", "studio/small");
  await ui.see(/"k":"editor"/);
  ui.type("first fixture\r");
  await ui.see(/"busy":true[^]*"busy":false[^]*context_pct\\t60%/);
  assert.match(
    ui.all(),
    /omp_tokens\\t6000\\t10000\\tinput=5100\\toutput=300\\tcacheRead=600\\tcacheWrite=0/,
  );
  replay({ totalTokens: 1200, output: 75 });
  ui.type("second fixture\r");
  await ui.see(/"busy":true[^]*"busy":false[^]*context_pct\\t12%/);
  assert.match(ui.all(), /omp_tokens\\t1200\\t10000\\toutput=75"/);
  replay(
    {
      totalTokens: 1200,
      contextTokens: 850,
      output: 200,
      reasoningTokens: 40,
      orchestration: { input: 50 },
    },
    [
      { type: "auto_compaction_start", reason: "threshold", action: "shake" },
      {
        type: "auto_compaction_end",
        action: "shake",
        aborted: false,
        willRetry: false,
        result: {
          firstKeptEntryId: "fixture",
          tokensBefore: 1200,
          summary: "fixture-private-summary",
        },
      },
      { type: "manual_compaction_start" },
      { type: "manual_compaction_end", aborted: true },
    ],
  );
  ui.type("compact fixture\r");
  await ui.see(/"busy":true[^]*"busy":false[^]*context_pct\\t9%/);
  assert.match(ui.all(), /omp_tokens\\t1200\\t10000\\toutput=75\\tcompacting=1/);
  assert.match(ui.all(), /omp_tokens\\t0\\t10000\\tcompactions=1\\tbefore=1200/);
  assert.match(
    ui.all(),
    /omp_tokens\\t850\\t10000\\toutput=200\\treasoningTokens=40\\torchestration=50\\tbillable=1200\\tcompactions=1\\tbefore=1200"/,
  );
  assert.doesNotMatch(ui.all(), /fixture-private-summary|compactions=2/);
  // A delayed End click must neither submit nor swallow typing in the same read.
  ui.type("I O M draft");
  await ui.see(/"text":"I O M draft"/);
  ui.type("\x1b[92;2~ more");
  await ui.see(/"text":"I O M draft more"[^]*"voice":""/);
  assert.doesNotMatch(ui.all(), /"busy":true|_tsp;x;|omp-live:2/);
  ui.type("\x15/quit\r");
  await ui.see(/_tsp;x;/);
});

test("BloodTerminal streams a multiline tool beyond one APC without replaying it on each key", async (t) => {
  const script = OMP.replaceAll("mcp__agent_read", "mcp__agent_bash").replace(
    '"text":"hello"',
    '"text":"first\\n"+("🐚"*18000)+"\\nlast-row"',
  );
  const l = await with_engine(t, "omp", script);
  Object.assign(l.env, { TERM_PROGRAM: "BloodTerminal", BTERM_OMP_HOME: "1", BTERM_OMP_TSP: "1" });
  const ui = await typing(t, l, "chat", "--engine", "omp", "--model", "studio/small");
  await ui.see(/"k":"editor"/);
  ui.type("show output\r");
  await ui.see(/last-row[^]*"busy":false/);
  const wire = ui.all();
  assert.match(wire, /;m=1;/);
  const events = transcriptUpdates(wire).at(-1);
  const tool = events.find((e) => e.kind === "tool");
  assert.ok(tool.text.includes("first\n" + "🐚".repeat(18000) + "\nlast-row"));
  assert.equal(events.findLast((e) => e.kind === "reply" && e.state === "done")?.text, "One two.");
  ui.type("after");
  await ui.see(/"text":"after"/);
  assert.doesNotMatch(ui.all(), /last-row|_tsp;[ox];/);
  ui.type("\x15/quit\r");
  await ui.see(/_tsp;x;/);
});

test("BloodTerminal keeps the first local knowledge turn and unwrapped pinned follow-up in the dock", async (t) => {
  const l = await lab(t, [
    { think: "Check the greeting.", calls: [["read", { path: "greet.txt" }]] },
    { say: "First response." },
    { say: "Second response." },
  ]);
  const helper = join(l.root, "read-page");
  writeFileSync(helper, "#!/bin/sh\nprintf 'Reviewed passage\\n'\n", { mode: 0o700 });
  const { AGENT_CONFIG, AGENT_STATE, CODE_INDEX_DB, PATH, TMPDIR } = l.env;
  l.env = {
    AGENT_CONFIG,
    AGENT_STATE,
    CODE_INDEX_DB,
    PATH,
    TMPDIR,
    HOME: l.root,
    GIT_CONFIG_NOSYSTEM: "1",
    GIT_CONFIG_GLOBAL: "/dev/null",
    OMP_BIN: "/usr/bin/false",
    AGENT_KEYCHAIN: "/usr/bin/false",
    AGENT_API_KEY: "fixture-only",
    OLLAMA_HOST: "127.0.0.1:9",
    BLOOD_KNOWLEDGE_BIN: helper,
    BLOOD_KNOWLEDGE_URL: "http://127.0.0.1:9/fixture",
    TERM_PROGRAM: "BloodTerminal",
    BTERM_OMP_HOME: "1",
    BTERM_OMP_TSP: "1",
  };
  const ui = await typing(t, l, "chat", "--model", "m", "--url", l.url);
  await ui.see(/"k":"editor"/);
  const first = "/knowledge ask /guide/example Check greet.txt and explain.";
  const pin = "/knowledge pin /guide/example";
  const second = "Confirm " + "an unbroken line with wide characters 界 ".repeat(5) + "once.";
  let wire = "";
  for (const [message, reply] of [
    [first, "First"],
    [second, "Second"],
  ]) {
    if (message === second) {
      ui.type(pin + "\r");
      await ui.see(/Pinned \/guide\/example[^]*Reviewed passage/);
      wire += ui.all();
    }
    ui.type(message + "\r");
    await ui.see(new RegExp('"busy":true[^]*' + reply + ' response\\.[^]*"busy":false'));
    wire += ui.all();
    const updates = transcriptUpdates(wire);
    const events = updates.at(-1);
    const completed = (kind) =>
      events.filter((e) => e.kind === kind && e.state === "done").map((e) => e.text);
    assert.deepEqual(completed("user"), message === first ? [first] : [first, pin, second]);
    assert.deepEqual(
      completed("reply"),
      message === first ? ["First response."] : ["First response.", "Second response."],
    );
    assert.deepEqual(completed("thought"), ["Check the greeting."]);
    assert.match(completed("status").at(-1), /tokens in/);
    assert.ok(
      updates.some((frame) =>
        frame.some((e) => e.kind === "reply" && e.state === "running" && e.text.startsWith(reply)),
      ),
    );
    const tool = events.find((e) => e.kind === "tool" && e.state === "done");
    assert.match(tool.title, /greet\.txt/);
    assert.ok(
      updates.some((frame) => frame.some((e) => e.id === tool.id && e.state === "running")),
    );
    assert.doesNotMatch(wire, /_tsp;[ox];/);
    assert.doesNotMatch(ui.all(), /Reviewed passage/);
    assert.doesNotMatch(
      wire.replace(/\x1b_tsp;[^\x1b]+\x1b\\/g, ""),
      /First response|Second response/,
    );
  }
  assert.match(JSON.stringify(l.asked[0].body.messages), /Reviewed passage/);
  ui.type("/quit\r");
  await ui.see(/_tsp;x;/);
});
