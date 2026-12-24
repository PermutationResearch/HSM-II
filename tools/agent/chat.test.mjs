// Runs the built chat against a model that plays given steps. Build first:
//   blood build -o agent && node --test chat.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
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
    if (req.url.endsWith("/models"))
      return res.end(JSON.stringify({ data: [{ id: "m" }, { id: "m-large" }] }));
    const body = JSON.parse((await req.setEncoding("utf8").toArray()).join(""));
    asked.push({ body, auth: req.headers.authorization });
    const step = steps[asked.length - 1] ?? { say: "ok" };
    if (step.status) return res.writeHead(step.status).end(step.body ?? "no");
    res.writeHead(200, { "content-type": "text/event-stream" });
    const send = (delta, more = {}) =>
      `data: ${JSON.stringify({ choices: [{ index: 0, delta }], usage: null, ...more })}\n\n`;
    let out = ": keep-alive\n\n";
    if (step.think) out += send({ role: "assistant", reasoning_content: step.think });
    for (const piece of step.say?.match(/[^]{1,3}/gu) ?? []) out += send({ content: piece });
    for (const [index, [name, args]] of (step.calls ?? []).entries()) {
      out += send({
        tool_calls: [
          { index, id: `c${index}`, type: "function", function: { name, arguments: "" } },
        ],
      });
      for (const piece of JSON.stringify(args).match(/[^]{1,7}/gu))
        out += send({ tool_calls: [{ index, function: { arguments: piece } }] });
    }
    if (!step.cut)
      out +=
        send(
          {},
          { usage: { prompt_tokens: 100, completion_tokens: 7, prompt_cache_hit_tokens: 60 } },
        ) + "data: [DONE]\n\n";
    // Break it in the middle of characters and lines.
    const bytes = Buffer.from(out);
    for (let k = 0; k < bytes.length; k += 37) {
      res.write(bytes.subarray(k, k + 37));
      if (k % 370 === 0) await new Promise((r) => setTimeout(r, 1));
    }
    if (step.hang) {
      await new Promise((r) => {
        res.on("close", r);
      });
      return;
    }
    res.end();
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  const url = `http://127.0.0.1:${server.address().port}/v1`;
  const env = {
    ...process.env,
    AGENT_STATE: join(root, "state"),
    AGENT_API_KEY: "k-1",
    CODE_INDEX_DB: join(root, "index.sqlite"),
    TERN_PANE: "",
    HSM_COMPANY_OS_NATIVE_GUARD_HOOK: "",
  };
  const words = (...more) => [
    "chat",
    src,
    "--model",
    "m",
    ...(more.includes("--resume") ? [] : ["--url", url]),
    ...more,
  ];
  /** Sends lines through a pipe. */
  const pipe = async (input, ...more) => {
    const child = spawn(BIN, words(...more), { env, stdio: ["pipe", "pipe", "pipe"] });
    let out = "",
      err = "";
    child.stdout.setEncoding("utf8").on("data", (x) => {
      out += x;
    });
    child.stderr.setEncoding("utf8").on("data", (x) => {
      err += x;
    });
    child.stdin.end(input);
    const [code] = await once(child, "close");
    return { code, out, err };
  };
  /** Types in a real terminal: each step waits for some text, then sends keys. */
  const type = async (keys, ...more) => {
    const extra = typeof more.at(-1) === "object" ? more.pop() : {};
    const child = spawn("python3", ["-c", PTY, JSON.stringify(keys), BIN, ...words(...more)], {
      env: { ...env, TERM: "xterm-256color", ...extra },
    });
    let out = "",
      err = "";
    child.stdout.setEncoding("utf8").on("data", (x) => {
      out += x;
    });
    child.stderr.setEncoding("utf8").on("data", (x) => {
      err += x;
    });
    const [code] = await once(child, "close");
    return { code, out, err };
  };
  const state = () => readdirSync(join(root, "state")).filter((n) => n.startsWith("chat-"));
  return {
    root,
    src,
    url,
    env,
    asked,
    pipe,
    type,
    state,
    talk: () =>
      readFileSync(join(root, "state", state()[0], "talk.jsonl"), "utf8")
        .trim()
        .split("\n")
        .map((l) => JSON.parse(l)),
  };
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
    {
      think: "look first",
      calls: [
        ["edit", { path: "greet.txt", old: "hello", new: "goodbye" }],
        ["bash", { command: "cat greet.txt; exit 3" }],
      ],
    },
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
  assert.deepEqual(
    l.asked[1].body.messages.slice(1).map((m) => m.content),
    ["a", "one", "b"],
  );
  assert.deepEqual(
    l.asked[2].body.messages.slice(1).map((m) => m.content),
    ["c"],
  );
  assert.equal(l.state().length, 1);
});

test("after a refusal the question can be asked again, and nothing broken is kept", async (t) => {
  const l = await lab(t, [
    { status: 400, body: "bad request, sorry" },
    { say: "half", calls: [["write", { path: "x", content: "y" }]], cut: true },
    { say: "fine" },
  ]);
  const r = await l.pipe("a\nb\nc\n");
  assert.match(r.out, /bad request, sorry/);
  assert.match(r.out, /broke off/);
  assert.ok(!existsSync(join(l.src, "x")), "a call that did not fully arrive does not run");
  assert.deepEqual(
    l.asked[2].body.messages.slice(1).map((m) => m.content),
    ["b", "half", "c"],
  );
});

test("the model and its commands cannot steer the terminal or reach a login", async (t) => {
  const l = await lab(t, [
    { say: "\u001b]0;evil\u0007x" },
    { calls: [["bash", { command: "echo $AGENT_API_KEY-none; printf '\\033[2J'" }]] },
  ]);
  const r = await l.pipe("a\nb\n");
  assert.ok(!r.out.includes("\u001b]0;") && !r.out.includes("\u001b[2J"));
  assert.match(l.asked[2].body.messages.at(-1).content, /^-none/);
  assert.ok(!r.out.includes("k-1"));
});

test("in a terminal: typing, history, a paste, and leaving", async (t) => {
  const l = await lab(t, [{ say: "ONE" }, { say: "TWO" }, { say: "THREE" }]);
  const r = await l.type([
    ["› ", "helo\u001b[Dl\r"],
    ["7 out", "\u001b[A!\r"],
    ["7 out", "\u001b[200~x\ry\u001b[201~\r"],
    ["7 out", "\u0004"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.deepEqual(
    l.asked.map((a) => a.body.messages.at(-1).content),
    ["hello", "hello!", "x\ny"],
  );
  assert.match(r.out, /--resume chat-/);
});

test("ctrl-c stops the model, then a command, and the chat goes on", async (t) => {
  const l = await lab(t, [
    { say: "thinking aloud", hang: true, cut: true },
    { calls: [["bash", { command: "echo started > mark; sleep 20" }]] },
    { say: "FINE" },
  ]);
  const started = Date.now();
  const r = await l.type([
    ["› ", "a\r"],
    ["thinking", "\u0003"],
    ["› ", "b\r"],
    ["sleep 20", "\u0003"],
    ["stopped", ""],
    ["› ", "c\r"],
    ["7 out", "\u0004"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.ok(Date.now() - started < 15_000);
  assert.ok(existsSync(join(l.src, "mark")));
  const last = l.asked[2].body.messages;
  assert.deepEqual(
    last.map((m) => m.role),
    ["system", "user", "assistant", "user", "assistant", "tool", "user"],
  );
  assert.match(last[5].content, /stopped by the person/);
});

test("a key is never sent in the open", async (t) => {
  const l = await lab(t, []);
  const child = spawn(BIN, ["chat", l.src, "--url", "http://example.com/v1"], {
    env: { ...process.env, AGENT_STATE: join(l.root, "state"), AGENT_API_KEY: "k-1" },
    stdio: ["ignore", "ignore", "pipe"],
  });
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
  const r = await l.type(
    [
      ["› ", "please wait\r"],
      ["greet.txt", "\u0003"],
      ["stopped", "again\r"],
      ["0.012", "\u0004"],
    ],
    "--engine",
    "claude",
    { CLAUDE_BIN: program, ARGS: join(l.root, "args") },
  );
  assert.equal(r.code, 0, r.err + r.out);
  assert.ok(Date.now() - started < 15_000);
  assert.match(r.out, /Let me \u001b\[1mlook\u001b\[22m\./);
  assert.match(r.out, /bash \u001b\[2mls -a/);
  assert.match(
    readFileSync(join(l.root, "args"), "utf8").trim().split("\n").at(-1),
    /--resume s-1 -- again$/,
  );
});

test("what is typed during an answer waits for the next prompt", async (t) => {
  const l = await lab(t, [
    { calls: [["bash", { command: "sleep 1; echo SLEPT" }]] },
    { say: "ONE" },
    { say: "TWO" },
  ]);
  const r = await l.type([
    ["› ", "a\r"],
    ["sleep 1", "next one\r"],
    ["TWO", ""],
    ["7 out", "\u0004"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.deepEqual(
    l.asked.map((a) => a.body.messages.at(-1).content).filter((_, k) => k !== 1),
    ["a", "next one"],
  );
});

test("a command of the person runs confined and stays out of the talk", async (t) => {
  const l = await lab(t, [{ say: "ok" }]);
  const r = await l.pipe("!cat greet.txt; echo x > ../out\nhi\n");
  assert.match(r.out, /hello\n[^]*(not permitted|denied)[^]*\[exit 1\]/);
  assert.ok(!existsSync(join(l.root, "out")));
  assert.deepEqual(roles(l.asked[0]), ["system", "user"]);
});

test("search results are shown as places", async (t) => {
  const l = await lab(t, [
    { calls: [["code_search", { query: "greeting hello" }]] },
    { say: "ok" },
  ]);
  const r = await l.pipe("find it\n");
  if (/not installed/.test(r.out)) return t.skip("code-index is not installed");
  assert.match(r.out, /  greet\.txt:1-1\n/);
});

test("the terminal is as it was afterwards, also when the chat cannot start", async (t) => {
  const l = await lab(t, [{ say: "ONE" }]);
  const script = join(l.root, "both.sh");
  writeFileSync(
    script,
    `stty -g > ${l.root}/before; "$BIN" "$@"; "$BIN" chat ${l.src} --url http://example.com; stty -g > ${l.root}/after; echo OVER\n`,
  );
  const child = spawn(
    "python3",
    [
      "-c",
      PTY,
      JSON.stringify([
        ["› ", "a\r"],
        ["7 out", "\u0004"],
      ]),
      "/bin/sh",
      script,
      "chat",
      l.src,
      "--model",
      "m",
      "--url",
      l.url,
    ],
    {
      env: {
        ...process.env,
        BIN,
        AGENT_STATE: join(l.root, "state"),
        AGENT_API_KEY: "k-1",
        TERM: "xterm",
      },
    },
  );
  const out = (await child.stdout.setEncoding("utf8").toArray()).join("");
  assert.match(out, /not https[^]*OVER/);
  assert.equal(
    readFileSync(join(l.root, "after"), "utf8"),
    readFileSync(join(l.root, "before"), "utf8"),
  );
});

test("it cannot leave a Git hook that would run later without limits", async (t) => {
  const tries = [
    "echo x > .git/hooks/pre-commit",
    "git config core.hooksPath /tmp/x",
    "cp -R .git g && echo x > g/hooks/pre-commit && mv .git old && mv g .git",
  ];
  const l = await lab(t, [
    { calls: tries.map((command) => ["bash", { command }]) },
    {
      calls: [
        [
          "bash",
          {
            command:
              "git add greet.txt && git -c user.name=t -c user.email=t@example.com commit -qm works && git log --format=%s",
          },
        ],
      ],
    },
    { say: "ok" },
  ]);
  const before = readFileSync(join(l.src, ".git/config"), "utf8");
  await l.pipe("go\n");
  assert.ok(!existsSync(join(l.src, ".git/hooks/pre-commit")));
  assert.equal(readFileSync(join(l.src, ".git/config"), "utf8"), before);
  assert.equal(l.asked[2].body.messages.at(-1).content.trim(), "works", "committing still works");
});

test("tab completes a path, the title says how it goes, and /model lists models", async (t) => {
  const l = await lab(t, [{ say: "ok" }]);
  const r = await l.type(
    [
      ["› ", "read gr\t please\r"],
      ["7 out", "/mo\t\r"],
      ["m-large", "\u0004"],
    ],
    { TERN_PANE: undefined, TERM_PROGRAM: "other" },
  );
  assert.equal(r.code, 0, r.err + r.out);
  assert.equal(l.asked[0].body.messages.at(-1).content, "read greet.txt  please");
  assert.match(r.out, /\]2;● read greet[^]*\]2;✓ read greet[^]*● m\r?\n  m-large[^]*\]2;\u001b/);
  assert.ok(!r.out.includes("]7501;") && !r.out.includes("]99;"), "a short answer calls nobody");
});

test("files and folders named with @ go with the question, other words with @ do not", async (t) => {
  const l = await lab(t, []);
  mkdirSync(join(l.src, "sub"));
  writeFileSync(join(l.src, "sub", "it's.txt"), "x");
  const r = await l.pipe("look at @greet.txt, @sub and @types/node or @../state\n");
  const said = l.asked[0].body.messages.at(-1).content;
  assert.match(
    said,
    /^look at @greet\.txt, @sub[^]*<file path="greet\.txt">\n1\thello[^]*<file path="sub">\nit's\.txt/,
  );
  assert.doesNotMatch(said, /path="types/);
  assert.match(r.out, /\+ greet\.txt\n/);
});

test("plan mode locks the files until /go", async (t) => {
  const l = await lab(t, [
    {
      calls: [
        ["write", { path: "a", content: "x" }],
        ["bash", { command: "echo x > b; cat greet.txt" }],
        ["bash", { command: "echo ok > $TMPDIR/t && cat $TMPDIR/t" }],
      ],
    },
    { say: "the plan" },
    { calls: [["write", { path: "a", content: "x" }]] },
    { say: "made" },
  ]);
  const r = await l.pipe("/plan add a file\n/go but call it a\n/go\n");
  const got = l.asked[1].body.messages.slice(-3).map((m) => m.content);
  assert.match(got[0], /plan mode/);
  assert.match(got[1], /not permitted[^]*hello/);
  assert.equal(got[2], "ok\n");
  assert.match(l.asked[0].body.messages[1].content, /^\[Plan mode[^]*add a file$/);
  assert.equal(l.asked[2].body.messages.at(-1).content, "Go ahead with the plan. but call it a");
  assert.ok(existsSync(join(l.src, "a")) && !existsSync(join(l.src, "b")));
  assert.match(r.out, /there is no plan/);
});

test("a fork or a later chat stays in plan mode", async (t) => {
  const write = { calls: [["write", { path: "a", content: "x" }]] };
  const l = await lab(t, [{ say: "plan" }, write, {}, write, {}]);
  await l.pipe("/plan b\n/fork\nc\n");
  const r = await l.pipe("d\n", "--resume", "last");
  assert.ok(!existsSync(join(l.src, "a")));
  assert.match(r.out, /no network · plan mode/);
});

test("how much to think is sent, and kept for later", async (t) => {
  const l = await lab(t, []);
  await l.pipe("a\n/think high\nb\n");
  await l.pipe("c\n/think default\nd\n", "--resume", "last");
  assert.deepEqual(
    l.asked.map((a) => a.body.reasoning_effort),
    [undefined, "high", "high", undefined],
  );
});

test("a fork goes its own way, and /resume goes back", async (t) => {
  const l = await lab(t, [{ say: "one" }, { say: "two" }, { say: "three" }]);
  const r = await l.pipe("a\n/fork\nb\n/chats\n/resume 2\nc\n/export talk.md\n");
  assert.equal(r.code, 0, r.err);
  const said = l.asked.map((a) =>
    a.body.messages
      .slice(1)
      .map((m) => m.content)
      .join(),
  );
  assert.deepEqual(said, ["a", "a,one,b", "a,one,c"]);
  assert.match(r.out, /● 1  \d{8}  a\n  2  \d{8}  a\n/);
  assert.match(
    readFileSync(join(l.src, "talk.md"), "utf8"),
    /## You\n\na\n\n## Agent\n\none\n\n## You\n\nc\n\n## Agent\n\nthree\n$/,
  );
  assert.equal(l.state().length, 2);
});

test("an export cannot land outside the folder", async (t) => {
  const l = await lab(t, []);
  const r = await l.pipe("a\n/export ../out.md\n");
  assert.ok(!existsSync(join(l.root, "out.md")));
  assert.match(r.out, /not permitted/);
});

test("the project's skills are told to the model, and can be asked for", async (t) => {
  const l = await lab(t, []);
  mkdirSync(join(l.src, ".claude/skills/release"), { recursive: true });
  writeFileSync(
    join(l.src, ".claude/skills/release/SKILL.md"),
    "---\nname: release\ndescription: >-\n  How to ship.\n  Use it before a tag.\n---\nSteps\n",
  );
  await l.pipe("/release version 2\n");
  assert.match(
    l.asked[0].body.messages[0].content,
    /- \.claude\/skills\/release\/SKILL\.md: How to ship\. Use it before a tag\./,
  );
  assert.equal(
    l.asked[0].body.messages[1].content,
    "Read .claude/skills/release/SKILL.md and work by it.\n\nversion 2",
  );
});

test("claude is told the plan mode, the thinking and the fork", async (t) => {
  const l = await lab(t, []);
  const program = join(l.root, "claude");
  writeFileSync(program, CLAUDE, { mode: 0o755 });
  const child = spawn(BIN, ["chat", l.src, "--engine", "claude", "--think", "low"], {
    env: { ...l.env, CLAUDE_BIN: program, ARGS: join(l.root, "args") },
    stdio: ["pipe", "ignore", "inherit"],
  });
  child.stdin.end("a\n/fork\n/plan b\n");
  await once(child, "close");
  const args = readFileSync(join(l.root, "args"), "utf8").split("--print ").slice(1);
  assert.match(args[0], /--effort low/);
  assert.doesNotMatch(args[0], /--fork-session|--looking/);
  assert.match(args[1], /--looking[^]*--fork-session[^]*--effort low --resume s-1/);
});

test("Blood Terminal gets the full status, and nothing twice", async (t) => {
  const l = await lab(t, [{ say: "ok" }]);
  const r = await l.type(
    [
      ["› ", "a\r"],
      ["7 out", "\u0004"],
    ],
    { TERN_PANE: undefined, TERM_PROGRAM: "BloodTerminal" },
  );
  assert.deepEqual(
    [...r.out.matchAll(/\]7501;state=(\w+)/g)].map((x) => x[1]),
    ["working", "done", "clear"],
  );
  assert.ok(!r.out.includes("]2;") && !r.out.includes("]99;"));
});

test("a chat of the first version is still found", async (t) => {
  const l = await lab(t, [{ say: "one" }, { say: "two" }]);
  await l.pipe("a\n");
  const desk = join(l.root, "state", l.state()[0]);
  rmSync(join(desk, "turns.jsonl"));
  writeFileSync(join(desk, "asked.jsonl"), '"a"\n');
  await l.pipe("b\n", "--resume", "last");
  assert.deepEqual(
    l.asked[1].body.messages.slice(1).map((m) => m.content),
    ["a", "one", "b"],
  );
});
