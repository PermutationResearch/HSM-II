// Codex and omp in a chat, played by small programs that speak as they do.
import assert from "node:assert/strict";
import { chmodSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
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

test(
  "native Roam keeps the Codex thread, approvals and managed proxy",
  {
    skip: process.env.BLOOD_AGENT_ROAM_TEST !== "1" || process.env.TEST_MANAGED_BLOOD !== "1",
  },
  async (t) => {
    // Send CONNECT headers to the local guard only. No TLS or model traffic.
    const probe = `import os,socket,urllib.parse
proxy=urllib.parse.urlparse(os.environ["HTTPS_PROXY"])
assert proxy.hostname=="127.0.0.1"
assert os.environ["OTEL_SDK_DISABLED"]=="true"
for host in ("ab.chatgpt.com","qa.omp.sh","catalog.stencil.so"):
    with socket.create_connection((proxy.hostname,proxy.port),timeout=3) as link:
        link.sendall(("CONNECT "+host+":443 HTTP/1.1\\r\\n\\r\\n").encode())
        assert link.makefile("rb").readline().startswith(b"HTTP/1.1 403 ")
`;
    const l = await with_engine(
      t,
      "codex",
      CODEX.replace("import json,os,sys", probe + "import json,os,sys"),
    );
    const r = await l.pipe(
      "first question\n/roam\nsecond question\n/roam history\n/roam off\n",
      "--engine",
      "codex",
      "--model",
      "codex-fixture",
    );
    assert.equal(r.code, 0, r.err);
    assert.match(r.out, /Agent  It says hello\./);
    assert.doesNotMatch(r.out, /disconnected|NOT OURS/i);
    const calls = l.told();
    const threads = calls.filter((x) => x.method?.startsWith("thread/"));
    assert.deepEqual(
      threads.map((x) => x.method),
      ["thread/start", "thread/resume"],
    );
    assert.equal(threads[1].params.threadId, "t-9");
    assert.equal(threads[1].params.model, "codex-fixture");
    assert.equal(threads[1].params.sandbox, "read-only");
    const turns = calls.filter((x) => x.method === "turn/start");
    assert.equal(turns.length, 2);
    assert.doesNotMatch(JSON.stringify(turns), /\/roam|Pi Roam/);
    assert.equal(calls.filter((x) => x.id === 77 && x.error?.code === -32601).length, 2);
  },
);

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
    for (const [op, field, props] of frame.ops) {
      if (op !== "set" || field !== "input") continue;
      assert.ok(props.event_base <= events.length);
      events.length = props.event_base;
      events.push(...props.events);
      updates.push(events.slice());
    }
  }
  return updates;
}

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
    assert.match(ui.all(), /"chat":true,"busy":true,"bar":"[^"]*studio\/small/);
    wire += ui.all();
    assert.doesNotMatch(wire.replace(/\x1b_tsp;[^\x1b]+\x1b\\/g, ""), /greet\.txt|One two\./);
    const updates = transcriptUpdates(wire);
    const tools = updates.flat().filter((e) => e.kind === "tool");
    const running = tools.findLast((e) => e.state === "running");
    assert.equal(running.title, "Read · greet.txt");
    assert.ok(tools.some((e) => e.id === running.id && e.state === "done"));
    assert.ok(updates.some((events) => events.at(-1)?.text === "One "));
    assert.equal(updates.at(-1).at(-1).text, "One two.");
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
  assert.equal(events.at(-1).text, "One two.");
  ui.type("after");
  await ui.see(/"text":"after"/);
  assert.doesNotMatch(ui.all(), /last-row|_tsp;[ox];/);
  ui.type("\x15/quit\r");
  await ui.see(/_tsp;x;/);
});
