// Runs the built chat against a model that plays given steps. Build first:
//   blood build -o agent && node --test chat.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { once } from "node:events";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";

const BIN = process.env.AGENT_BIN ?? resolve(import.meta.dirname, "agent");

async function lab(t, steps) {
  const root = realpathSync(mkdtempSync(join(homedir(), ".agent-chat-test-")));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const src = join(root, "src");
  mkdirSync(src);
  writeFileSync(join(src, "greet.txt"), "hello\n");
  execFileSync("git", ["init", "-q"], { cwd: src });
  const asked = [];
  const server = createServer(async (req, res) => {
    const body = JSON.parse((await req.setEncoding("utf8").toArray()).join(""));
    asked.push({ body, auth: req.headers.authorization });
    const step = steps[asked.length - 1] ?? { say: "ok" };
    if (step.status) return res.writeHead(step.status).end(step.body ?? "no");
    res.writeHead(200, { "content-type": "text/event-stream" });
    const send = (delta, more = {}) => `data: ${JSON.stringify({ choices: [{ index: 0, delta }], usage: null, ...more })}\n\n`;
    let out = ": keep-alive\n\n";
    if (step.think) out += send({ role: "assistant", reasoning_content: step.think });
    for (const piece of step.say?.match(/[^]{1,3}/gu) ?? []) out += send({ content: piece });
    for (const [index, [name, args]] of (step.calls ?? []).entries()) {
      out += send({ tool_calls: [{ index, id: `c${index}`, type: "function", function: { name, arguments: "" } }] });
      for (const piece of JSON.stringify(args).match(/[^]{1,7}/gu)) out += send({ tool_calls: [{ index, function: { arguments: piece } }] });
    }
    if (!step.cut) out += send({}, { usage: { prompt_tokens: 100, completion_tokens: 7, prompt_cache_hit_tokens: 60 } }) + "data: [DONE]\n\n";
    // Break it in the middle of characters and lines.
    const bytes = Buffer.from(out);
    for (let k = 0; k < bytes.length; k += 37) { res.write(bytes.subarray(k, k + 37)); if (k % 370 === 0) await new Promise((r) => setTimeout(r, 1)); }
    if (step.hang) { await new Promise((r) => { res.on("close", r); }); return; }
    res.end();
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => { server.closeAllConnections(); server.close(); });
  const url = `http://127.0.0.1:${server.address().port}/v1`;
  const env = { ...process.env, AGENT_STATE: join(root, "state"), AGENT_API_KEY: "k-1", CODE_INDEX_DB: join(root, "index.sqlite"), TERN_PANE: "", HSM_COMPANY_OS_NATIVE_GUARD_HOOK: "" };
  const words = (...more) => ["chat", src, "--model", "m", ...(more.includes("--resume") ? [] : ["--url", url]), ...more];
  /** Sends lines through a pipe. */
  const pipe = async (input, ...more) => {
    const child = spawn(BIN, words(...more), { env, stdio: ["pipe", "pipe", "pipe"] });
    let out = "", err = "";
    child.stdout.setEncoding("utf8").on("data", (x) => { out += x; });
    child.stderr.setEncoding("utf8").on("data", (x) => { err += x; });
    child.stdin.end(input);
    const [code] = await once(child, "close");
    return { code, out, err };
  };
  /** Types in a real terminal: each step waits for some text, then sends keys. */
  const type = async (keys, ...more) => {
    const extra = typeof more.at(-1) === "object" ? more.pop() : {};
    const child = spawn("python3", ["-c", PTY, JSON.stringify(keys), BIN, ...words(...more)], { env: { ...env, TERM: "xterm-256color", ...extra } });
    let out = "", err = "";
    child.stdout.setEncoding("utf8").on("data", (x) => { out += x; });
    child.stderr.setEncoding("utf8").on("data", (x) => { err += x; });
    const [code] = await once(child, "close");
    return { code, out, err };
  };
  const state = () => readdirSync(join(root, "state")).filter((n) => n.startsWith("chat-"));
  return { root, src, url, asked, pipe, type, state, talk: () => readFileSync(join(root, "state", state()[0], "talk.jsonl"), "utf8").trim().split("\n").map((l) => JSON.parse(l)) };
}

const PTY = `
import fcntl,json,os,pty,select,struct,sys,termios,time
keys=json.loads(sys.argv[1]);pid,fd=pty.fork()
if pid==0: os.execv(sys.argv[2],sys.argv[2:])
fcntl.ioctl(fd,termios.TIOCSWINSZ,struct.pack("HHHH",24,60,0,0))
seen=b"";since=0;end=time.time()+25
while time.time()<end:
    if keys and keys[0][0].encode() in seen[since:]:
        since=len(seen);time.sleep(.15);os.write(fd,keys.pop(0)[1].encode())
    if select.select([fd],[],[],.05)[0]:
        try: d=os.read(fd,65536)
        except OSError: d=b""
        if not d: break
        seen+=d
else:
    os.kill(pid,9);sys.stderr.write("timed out waiting for "+repr(keys[:1]))
sys.stdout.buffer.write(seen);sys.stdout.flush();sys.exit(os.waitstatus_to_exitcode(os.waitpid(pid,0)[1])&255)
`;

const roles = (a) => a.body.messages.map((m) => m.role);

test("an answer arrives whole although it was sent in pieces", async (t) => {
  const l = await lab(t, [{ say: "Voilà, 漢字 🎉 done." }, { say: "Again." }]);
  const r = await l.pipe("first\nsecond\n");
  assert.equal(r.code, 0, r.err);
  assert.match(r.out, /Voilà, 漢字 🎉 done\./);
  assert.match(r.out, /100 tokens in \(60 cached\), 7 out/);
  assert.deepEqual(roles(l.asked[1]), ["system", "user", "assistant", "user"]);
  assert.equal(l.asked[0].auth, "Bearer k-1");
  assert.ok(l.asked[0].body.stream && l.asked[0].body.stream_options.include_usage);
});

test("it does what the model asks, in the folder, and sends its thoughts back", async (t) => {
  const l = await lab(t, [
    { think: "look first", calls: [["edit", { path: "greet.txt", old: "hello", new: "goodbye" }], ["bash", { command: "cat greet.txt; exit 3" }]] },
    { say: "Changed." },
  ]);
  const r = await l.pipe("change it\n");
  assert.equal(readFileSync(join(l.src, "greet.txt"), "utf8"), "goodbye\n");
  const sent = l.asked[1].body.messages;
  assert.deepEqual(roles(l.asked[1]), ["system", "user", "assistant", "tool", "tool"]);
  assert.equal(sent[2].reasoning_content, "look first");
  assert.match(sent[4].content, /Failed: goodbye\n\n?\[exit 3\]/);
  assert.match(r.out, /- hello[^]*\+ goodbye/);
  assert.ok(!r.out.includes("\u001b"), "no colours in a pipe");
});

test("a chat goes on where it stopped, and /new forgets it", async (t) => {
  const l = await lab(t, [{ say: "one" }, { say: "two" }, { say: "three" }]);
  await l.pipe("a\n");
  const r = await l.pipe("b\n/new\nc\n", "--resume", "last");
  assert.equal(r.code, 0, r.err);
  assert.deepEqual(l.asked[1].body.messages.slice(1).map((m) => m.content), ["a", "one", "b"]);
  assert.deepEqual(l.asked[2].body.messages.slice(1).map((m) => m.content), ["c"]);
  assert.equal(l.state().length, 1);
});

test("after a refusal the question can be asked again, and nothing broken is kept", async (t) => {
  const l = await lab(t, [{ status: 400, body: "bad request, sorry" }, { say: "half", calls: [["write", { path: "x", content: "y" }]], cut: true }, { say: "fine" }]);
  const r = await l.pipe("a\nb\nc\n");
  assert.match(r.out, /bad request, sorry/);
  assert.match(r.out, /broke off/);
  assert.ok(!existsSync(join(l.src, "x")), "a call that did not fully arrive does not run");
  assert.deepEqual(l.asked[2].body.messages.slice(1).map((m) => m.content), ["b", "half", "c"]);
});

test("the model and its commands cannot steer the terminal or reach a login", async (t) => {
  const l = await lab(t, [{ say: "\u001b]0;evil\u0007x" }, { calls: [["bash", { command: "echo $AGENT_API_KEY-none; printf '\\033[2J'" }]] }]);
  const r = await l.pipe("a\nb\n");
  assert.ok(!r.out.includes("\u001b]0;") && !r.out.includes("\u001b[2J"));
  assert.match(l.asked[2].body.messages.at(-1).content, /^-none/);
  assert.ok(!r.out.includes("k-1"));
});

test("in a terminal: typing, history, a paste, and leaving", async (t) => {
  const l = await lab(t, [{ say: "ONE" }, { say: "TWO" }, { say: "THREE" }]);
  const r = await l.type([["› ", "helo\u001b[Dl\r"], ["7 out", "\u001b[A!\r"], ["7 out", "\u001b[200~x\ry\u001b[201~\r"], ["7 out", "\u0004"]]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.deepEqual(l.asked.map((a) => a.body.messages.at(-1).content), ["hello", "hello!", "x\ny"]);
  assert.match(r.out, /--resume chat-/);
});

test("ctrl-c stops the model, then a command, and the chat goes on", async (t) => {
  const l = await lab(t, [{ say: "thinking aloud", hang: true, cut: true }, { calls: [["bash", { command: "echo started > mark; sleep 20" }]] }, { say: "FINE" }]);
  const started = Date.now();
  const r = await l.type([["› ", "a\r"], ["thinking", "\u0003"], ["› ", "b\r"], ["sleep 20", "\u0003"], ["stopped", ""], ["› ", "c\r"], ["7 out", "\u0004"]]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.ok(Date.now() - started < 15_000);
  assert.ok(existsSync(join(l.src, "mark")));
  const last = l.asked[2].body.messages;
  assert.deepEqual(last.map((m) => m.role), ["system", "user", "assistant", "user", "assistant", "tool", "user"]);
  assert.match(last[5].content, /stopped by the person/);
});

test("a key is never sent in the open", async (t) => {
  const l = await lab(t, []);
  const child = spawn(BIN, ["chat", l.src, "--url", "http://example.com/v1"], { env: { ...process.env, AGENT_STATE: join(l.root, "state"), AGENT_API_KEY: "k-1" }, stdio: ["ignore", "ignore", "pipe"] });
  const err = (await child.stderr.setEncoding("utf8").toArray()).join("");
  assert.match(err, /not https/);
  assert.ok(!existsSync(join(l.root, "state")), "a chat that did not start leaves nothing");
});

const CLAUDE = `#!/bin/sh
echo "$@" >> "$ARGS"
e() { echo '{"type":"stream_event","session_id":"s-1","event":'"$1"'}'; }
e '{"type":"content_block_delta","delta":{"type":"text_delta","text":"Let me **lo"}}'
e '{"type":"content_block_delta","delta":{"type":"text_delta","text":"ok**."}}'
e '{"type":"content_block_stop"}'
echo '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"mcp__agent__bash","input":{"command":"ls -a"}}]}}'
echo '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":[{"type":"text","text":"greet.txt"}]}]}}'
case "$*" in *wait*) sleep 30;; esac
echo '{"type":"result","subtype":"success","result":"Let me look.","session_id":"s-1","total_cost_usd":0.012}'
`;

test("claude is shown live, stopped with ctrl-c, and its talk goes on", async (t) => {
  const l = await lab(t, []);
  const program = join(l.root, "claude");
  writeFileSync(program, CLAUDE, { mode: 0o755 });
  const started = Date.now();
  const r = await l.type([["› ", "please wait\r"], ["greet.txt", "\u0003"], ["stopped", "again\r"], ["0.012", "\u0004"]], "--engine", "claude", { CLAUDE_BIN: program, ARGS: join(l.root, "args") });
  assert.equal(r.code, 0, r.err + r.out);
  assert.ok(Date.now() - started < 15_000);
  assert.match(r.out, /Let me \u001b\[1mlook\u001b\[22m\./);
  assert.match(r.out, /bash \u001b\[2mls -a/);
  assert.match(readFileSync(join(l.root, "args"), "utf8").trim().split("\n").at(-1), /--resume s-1 -- again$/);
});

test("what is typed during an answer waits for the next prompt", async (t) => {
  const l = await lab(t, [{ calls: [["bash", { command: "sleep 1; echo SLEPT" }]] }, { say: "ONE" }, { say: "TWO" }]);
  const r = await l.type([["› ", "a\r"], ["sleep 1", "next one\r"], ["TWO", ""], ["7 out", "\u0004"]]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.deepEqual(l.asked.map((a) => a.body.messages.at(-1).content).filter((_, k) => k !== 1), ["a", "next one"]);
});

test("a command of the person runs confined and stays out of the talk", async (t) => {
  const l = await lab(t, [{ say: "ok" }]);
  const r = await l.pipe("!cat greet.txt; echo x > ../out\nhi\n");
  assert.match(r.out, /hello\n[^]*(not permitted|denied)[^]*\[exit 1\]/);
  assert.ok(!existsSync(join(l.root, "out")));
  assert.deepEqual(roles(l.asked[0]), ["system", "user"]);
});

test("search results are shown as places", async (t) => {
  const l = await lab(t, [{ calls: [["code_search", { query: "greeting hello" }]] }, { say: "ok" }]);
  const r = await l.pipe("find it\n");
  if (/not installed/.test(r.out)) return t.skip("code-index is not installed");
  assert.match(r.out, /  greet\.txt:1-1\n/);
});

test("the terminal is as it was afterwards, also when the chat cannot start", async (t) => {
  const l = await lab(t, [{ say: "ONE" }]);
  const script = join(l.root, "both.sh");
  writeFileSync(script, `stty -g > ${l.root}/before; "$BIN" "$@"; "$BIN" chat ${l.src} --url http://example.com; stty -g > ${l.root}/after; echo OVER\n`);
  const child = spawn("python3", ["-c", PTY, JSON.stringify([["› ", "a\r"], ["7 out", "\u0004"]]), "/bin/sh", script, "chat", l.src, "--model", "m", "--url", l.url], { env: { ...process.env, BIN, AGENT_STATE: join(l.root, "state"), AGENT_API_KEY: "k-1", TERM: "xterm" } });
  const out = (await child.stdout.setEncoding("utf8").toArray()).join("");
  assert.match(out, /not https[^]*OVER/);
  assert.equal(readFileSync(join(l.root, "after"), "utf8"), readFileSync(join(l.root, "before"), "utf8"));
});

test("it cannot leave a Git hook that would run later without limits", async (t) => {
  const tries = [
    "echo x > .git/hooks/pre-commit",
    "git config core.hooksPath /tmp/x",
    "cp -R .git g && echo x > g/hooks/pre-commit && mv .git old && mv g .git",
  ];
  const l = await lab(t, [{ calls: tries.map((command) => ["bash", { command }]) }, { calls: [["bash", { command: "git add greet.txt && git -c user.name=t -c user.email=t@example.com commit -qm works && git log --format=%s" }]] }, { say: "ok" }]);
  const before = readFileSync(join(l.src, ".git/config"), "utf8");
  await l.pipe("go\n");
  assert.ok(!existsSync(join(l.src, ".git/hooks/pre-commit")));
  assert.equal(readFileSync(join(l.src, ".git/config"), "utf8"), before);
  assert.equal(l.asked[2].body.messages.at(-1).content.trim(), "works", "committing still works");
});
