// Help with writing: the next word, spelling, emoji and the next question.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { chmodSync, mkdirSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { once } from "node:events";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab } from "./chat-bench.mjs";

const PTY = `import fcntl,os,pty,select,struct,sys,termios
pid,fd=pty.fork()
if pid==0: os.execv(sys.argv[1],sys.argv[1:])
fcntl.ioctl(fd,termios.TIOCSWINSZ,struct.pack("HHHH",40,100,0,0))
while True:
    r,_,_=select.select([fd,0],[],[])
    if 0 in r:
        d=os.read(0,65536)
        if d: os.write(fd,d)
        else: break
    if fd in r:
        try: d=os.read(fd,65536)
        except OSError: break
        if not d: break
        os.write(1,d)
`;

/** A speller that speaks as ispell does, and knows two mistakes. */
const SPELLER = `#!/usr/bin/env python3
import sys
print("@(#) International Ispell Version 3.1.20",flush=True)
bad={"teh":"the, ten","recieve":"receive, relieve"}
for l in sys.stdin:
    w=l.strip()[1:]
    print((f"& {w} 2 1: {bad[w]}" if w in bad else "*")+"\\n",flush=True)
`;

/** A chat in a terminal. `see` waits until the screen's text has something. */
async function typing(t, l, ...args) {
  const speller = join(l.root, "speller");
  writeFileSync(speller, SPELLER);
  chmodSync(speller, 0o755);
  const child = spawn("python3", ["-c", PTY, BIN, ...args], {
    cwd: l.src,
    env: { ...l.env, AGENT_SPELLER: speller, TERM: "xterm" },
  });
  t.after(() => child.kill());
  let out = "";
  child.stdout.setEncoding("utf8").on("data", (d) => (out += d));
  let from = 0;
  const s = {
    type(text) {
      from = out.length;
      child.stdin.write(text);
    },
    async see(what, why = String(what)) {
      for (let k = 0; k < 400; k += 1) {
        const m = what.exec(out.slice(from));
        if (m) return m;
        await new Promise((r) => {
          setTimeout(r, 25);
        });
      }
      return assert.fail(`never saw ${why} in ${JSON.stringify(out.slice(from).slice(-1500))}`);
    },
    all: () => out.slice(from),
  };
  return s;
}
const set = (l, chat, more = {}) => {
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(join(l.root, "config", "config.json"), JSON.stringify({ chat, ...more }));
};
const DIM = "\u001b\\[2m";
const chat = (l) => ["chat", l.src, "--url", l.url, "--model", "m"];
/** Runs a command and waits, without stopping the servers in here. */
const run = async (l, ...args) => {
  const child = spawn(BIN, args, { env: l.env, stdio: ["ignore", "pipe", "pipe"] });
  const r = { out: "", err: "" };
  child.stdout.setEncoding("utf8").on("data", (d) => (r.out += d));
  child.stderr.setEncoding("utf8").on("data", (d) => (r.err += d));
  [r.code] = await once(child, "close");
  return r;
};

test("the next word comes from what the person wrote before", async (t) => {
  const l = await lab(t, []);
  await l.pipe("rename the harbour module\nmove the harbour module\n");
  const s = await typing(t, l, ...chat(l));
  await s.see(/›/);
  s.type("where is the harb");
  await s.see(new RegExp(`harb${DIM}our`));
  s.type("\u001b[C ");
  await s.see(new RegExp(`harbour ${DIM}module`), "the word that followed it before");
  s.type("\u001b[C\r");
  await s.see(/ok|done|error/i);
  assert.equal(
    l.asked
      .at(-1)
      .body.messages.at(-1)
      .content.split("\n\n")
      .at(-1)
      .includes("where is the harbour module"),
    true,
  );
});

test("a misspelt word is marked, Tab offers others, and code is left alone", async (t) => {
  const l = await lab(t, []);
  const s = await typing(t, l, ...chat(l));
  await s.see(/›/);
  s.type("fix teh `recieve` src/teh.c now ");
  await s.see(/fix \u001b\[4;31mteh\u001b\[24;39m `recieve` src\/teh\.c now/u);
  s.type("\u0015recieve");
  await new Promise((r) => {
    setTimeout(r, 300);
  });
  assert.ok(!s.all().includes("\u001b[4;31mrecieve"), "not while it is being written");
  s.type(" ");
  await s.see(/\u001b\[4;31mrecieve/u);
  s.type("\u007f\t");
  await s.see(/receive/);
});

test("a mistake is corrected only when that is asked for", async (t) => {
  const l = await lab(t, []);
  set(l, { autocorrect: true });
  const s = await typing(t, l, ...chat(l));
  await s.see(/›/);
  s.type("see teh ");
  await s.see(/see the /);
  s.type("\u0015:rock");
  await s.see(/:rocket 🚀/u);
  s.type("\t");
  await s.see(/› 🚀 /u);
});

test("a small model may go on with the text, and predict shows every way", async (t) => {
  const asked = [];
  const server = createServer(async (req, res) => {
    const text = (await req.setEncoding("utf8").toArray()).join("");
    asked.push([req.url, text && JSON.parse(text)]);
    res.writeHead(200, { "content-type": "application/json" });
    if (req.url === "/api/tags") res.end('{"models":[{"name":"smollm2:135m"}]}');
    else if (req.url === "/api/pull") res.end('{"status":"success"}');
    else res.end('{"choices":[{"text":" fox jumps ov"}]}');
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server.close());
  const url = `http://127.0.0.1:${server.address().port}/v1`;
  const l = await lab(t, []);
  set(l, { words: "model" }, { providers: { ollama: { url } } });
  const s = await typing(t, l, ...chat(l));
  await s.see(/›/);
  s.type("the quick brown");
  await s.see(new RegExp(`brown${DIM} fox jumps`));
  assert.equal(asked[0][0], "/v1/completions");
  assert.equal(asked.at(-1)[1].model, "smollm2:135m");
  const p = await run(l, "predict", "check the comm", "--dir", l.src);
  assert.match(p.out, /own {4}check the comm.*and/u);
  assert.match(p.out, /model {2}check the comm.* fox jumps/u);
  const tiny = await run(l, "tiny-models");
  assert.match(tiny.out, /✓ smollm /u);
  const got = await run(l, "tiny-models", "download", "qwen3-1.7b");
  assert.match(got.out, /ollama\/qwen3:1\.7b is here/);
  assert.deepEqual(asked.at(-1), ["/api/pull", { model: "qwen3:1.7b", stream: false }]);
  const no = await run(l, "tiny-models", "download", "nothing");
  assert.match(no.err, /no small model/);
});

test("the likely next question stands in the empty line, if that is on", async (t) => {
  const l = await lab(t, [
    { say: "It is fixed." },
    { say: "- run the tests\nshow the diff\ncommit it\nfourth" },
  ]);
  set(l, { predict: true });
  const s = await typing(t, l, ...chat(l));
  await s.see(/›/);
  s.type("fix it\r");
  await s.see(new RegExp(`› ${DIM}run the tests`));
  s.type("\t");
  await s.see(/› run the tests/);
  s.type("\t");
  await s.see(/› show the diff/);
  s.type("\t\t");
  await s.see(/› run the tests/);
  assert.match(l.asked[1].body.messages[0].content, /what the person may well ask next/);
});
