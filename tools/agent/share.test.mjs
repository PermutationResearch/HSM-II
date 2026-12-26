// A chat that is shared: the host in a real terminal, guests from a terminal
// and from a client made here after the browser page.
import assert from "node:assert/strict";
import { createCipheriv, createDecipheriv, randomBytes } from "node:crypto";
import { spawn } from "node:child_process";
import { existsSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { once } from "node:events";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab } from "./chat-bench.mjs";

const wait = (ms) => new Promise((r) => setTimeout(r, ms));
async function until(what, ms = 20_000) {
  const end = Date.now() + ms;
  for (;;) {
    const x = await what();
    if (x) return x;
    assert.ok(Date.now() < end, `never: ${what}`);
    await wait(40);
  }
}

const TERMINAL = `
import fcntl,os,pty,select,struct,sys,termios
pid,fd=pty.fork()
if pid==0: os.execv(sys.argv[1],sys.argv[1:])
fcntl.ioctl(fd,termios.TIOCSWINSZ,struct.pack("HHHH",50,160,0,0))
while True:
    for f in select.select([fd,0],[],[])[0]:
        try: d=os.read(f,65536)
        except OSError: d=b""
        if not d: os.kill(pid,1) if f==0 else None; os._exit(0)
        os.write(1 if f==fd else fd,d)
`;

/** A program in a terminal of its own. */
function terminal(t, l, ...words) {
  const child = spawn("python3", ["-c", TERMINAL, BIN, ...words], {
    cwd: l.src,
    env: { ...l.env, TERM: "xterm-256color", USER: "ada" },
  });
  const me = { out: "", over: false };
  child.stdout.setEncoding("utf8").on("data", (x) => {
    me.out += x;
  });
  child.on("close", () => {
    me.over = true;
  });
  t.after(() => child.kill());
  me.keys = (k) => child.stdin.write(k);
  me.sees = (x, from = 0) =>
    until(() => me.out.slice(from).match(x)).catch((e) => {
      throw new Error(`never ${x} in:\n${me.out.slice(-3000)}`, { cause: e });
    });
  return me;
}

async function host(t, steps, ...more) {
  const l = await lab(t, steps);
  const words = ["chat", l.src, "--model", "m", "--url", l.url, ...more];
  const h = terminal(t, l, ...words);
  await h.sees(/\/help/);
  return { l, h };
}

const agent = async (l, words, input = "", ms = 20_000) => {
  const child = spawn(BIN, words, { cwd: l.src, env: { ...l.env, USER: "bob" } });
  let out = "";
  child.stdout.setEncoding("utf8").on("data", (x) => {
    out += x;
  });
  child.stderr.setEncoding("utf8").on("data", (x) => {
    out += x;
  });
  child.stdin.end(input);
  const timer = setTimeout(() => child.kill(), ms);
  const [code] = await once(child, "close");
  clearTimeout(timer);
  return { code, out };
};

/** Shares the chat, and gives the links. */
async function shared(h, word = "/collab") {
  const from = h.out.length;
  h.keys(`${word}\r`);
  await h.sees(/to look: +\S+/, from);
  const text = h.out.slice(from);
  return { full: text.match(/to work along: +(\S+)/)?.[1], look: text.match(/to look: +(\S+)/)[1] };
}

/** What the browser page does, without a browser. */
function web(t, link, name = "eve") {
  const [base, rest] = link.split("/#");
  const [room, secret] = rest.split(".");
  const raw = Buffer.from(secret, "base64url");
  const key = raw.subarray(0, 32);
  const g = { all: [], id: randomBytes(6).toString("hex"), over: false, base, room, key };
  const stop = new AbortController();
  t.after(() => stop.abort());
  g.token = raw.subarray(32).toString("base64url");
  g.send = async (kind, text = "", to = "", token = g.token) => {
    const iv = randomBytes(12);
    const c = createCipheriv("aes-256-gcm", key, iv).setAAD(Buffer.from("agent room 1"));
    const once = randomBytes(8).toString("hex");
    const body = JSON.stringify({ once, id: g.id, name, kind, text, token, to });
    const all = Buffer.concat([iv, c.update(body), c.final(), c.getAuthTag()]);
    const r = await fetch(`${base}/r/${room}/in`, { method: "POST", body: all.toString("base64") });
    return r.status;
  };
  (async () => {
    const r = await fetch(`${base}/r/${room}/out?from=0`, { signal: stop.signal });
    let had = "";
    for await (const piece of r.body.pipeThrough(new TextDecoderStream())) {
      had += piece;
      for (let k; (k = had.indexOf("\n\n")) >= 0; had = had.slice(k + 2)) {
        const event = had.slice(0, k);
        if (event.includes("event: over")) g.over = true;
        const line = event.match(/^data: (.{20,})$/m)?.[1];
        if (!line) continue;
        const b = Buffer.from(line, "base64");
        const d = createDecipheriv("aes-256-gcm", key, b.subarray(0, 12))
          .setAAD(Buffer.from("agent room 1"))
          .setAuthTag(b.subarray(-16));
        g.all.push(...JSON.parse(Buffer.concat([d.update(b.subarray(12, -16)), d.final()])));
      }
    }
  })().catch(() => {});
  g.text = () =>
    g.all
      .filter((f) => f.kind === "text")
      .map((f) => f.text)
      .join("");
  g.sees = (kind, text = "") =>
    until(() => g.all.find((f) => f.kind === kind && f.text.includes(text)));
  return g;
}

test("a guest reads what was said, writes, and everybody sees the answer", async (t) => {
  const { l, h } = await host(t, [
    { say: "First answer." },
    { say: "Second answer." },
    { say: "Third." },
  ]);
  h.keys("hello\r");
  await h.sees(/First answer/);
  const { full, look } = await shared(h);
  assert.notEqual(full, look);
  const g = web(t, full);
  await g.sees("text", "First answer.");
  assert.ok(g.all.some((f) => f.kind === "ask" && f.text === "hello"));
  await g.send("hello");
  await g.send("say", "what else?");
  await h.sees(/Second answer/);
  await until(() => g.text().includes("Second answer."));
  assert.equal(g.all.filter((f) => f.kind === "ask" && f.text === "what else?").length, 1);
  assert.equal(g.all.find((f) => f.kind === "ask" && f.text === "what else?").who, "eve");
  // The model gets the words alone.
  assert.equal(l.asked[1].body.messages.at(-1).content, "what else?");
  // What the person here writes is seen, too.
  h.keys("and now\r");
  await until(() => g.text().includes("Third."));
  await g.sees("done", "m · src");
  h.keys("/quit\r");
  await until(() => g.over && g.all.some((f) => f.kind === "bye"));
});

test("the relay cannot read, and who only looks cannot write", async (t) => {
  const { l, h } = await host(t, [{ say: "Between us." }]);
  h.keys("a private matter\r");
  await h.sees(/Between us/);
  const { full, look } = await shared(h);
  const relay = readdirSync(l.env.AGENT_STATE).find((n) => n.startsWith("relay-"));
  const room = join(l.env.AGENT_STATE, relay, full.split("#")[1].split(".")[0]);
  const kept = readFileSync(join(room, "out"), "utf8");
  assert.ok(kept.length > 100 && !/private|Between/.test(kept));
  assert.ok(!Buffer.from(kept, "base64").includes("private"));
  const g = web(t, look, "sam");
  await g.sees("text", "Between us.");
  for (const [kind, token] of [
    ["say", ""],
    ["stop", ""],
    ["say", "AAAAAAAAAAAAAAAAAAAAAA"],
    ["answer", ""],
    ["tell", ""],
  ])
    assert.equal(await g.send(kind, "rm it all", "", token), 200);
  await until(() => g.all.filter((f) => f.kind === "refused").length === 5);
  // To the people they may speak.
  await g.send("chat", "hi there");
  await g.sees("chat", "hi there");
  assert.equal(l.asked.length, 1);
  // Nobody else may write as the host, or read what guests send.
  const at = `${g.base}/r/${g.room}`;
  assert.equal((await fetch(`${at}/out`, { method: "POST", body: "AAAA" })).status, 401);
  assert.equal((await fetch(`${at}/in`)).status, 401);
  assert.equal((await fetch(`${at}/end`, { method: "POST" })).status, 401);
  assert.equal((await fetch(`${g.base}/r/..%2f..%2fx/out`)).status, 404);
});

test("commands of a guest are not carried out", async (t) => {
  const { l, h } = await host(t, [{ say: "Ready." }]);
  const { full } = await shared(h);
  const g = web(t, full);
  for (const x of ["!touch made-by-guest", "  /quit", "/delete last"]) await g.send("say", x);
  await until(() => g.all.filter((f) => f.kind === "refused").length === 3);
  await g.send("say", "still there?");
  await until(() => g.text().includes("Ready."));
  assert.ok(!existsSync(join(l.src, "made-by-guest")));
});

test("a guest in a pipe asks and gets the answer", async (t) => {
  const { l, h } = await host(t, [{ say: "Forty-two." }, { say: "Bye." }]);
  const { full, look } = await shared(h);
  const r = await agent(l, ["join", full, "--name", "bob"], "the question\n");
  assert.equal(r.code, 0, r.out);
  assert.match(r.out, /you can write, too/);
  assert.match(r.out, /› bob: the question/);
  assert.match(r.out, /Forty-two\./);
  // The same link in its other forms.
  const [base, rest] = full.split("/#");
  const [room, key] = rest.split(".");
  for (const x of [
    `${base.replace("http", "ws")}/r/${rest}`,
    `${base}/r/${room}#${key}`,
    `https://elsewhere.example/#${base}/r/${rest}`,
    `${base}/#${room}%23${key}`,
  ]) {
    const again = await agent(l, ["join", x], "/leave\n");
    assert.equal(again.code, 0, `${x}\n${again.out}`);
  }
  assert.match((await agent(l, ["join", look], "/leave\n")).out, /you can only look/);
  assert.match(
    (await agent(l, ["join", `${base}/#${room}.${"A".repeat(43)}`])).out,
    /does not open the chat/,
  );
  assert.match((await agent(l, ["join", `${base}/#${"b".repeat(16)}.${key}`])).out, /no such chat/);
  assert.match((await agent(l, ["join", "nonsense"])).out, /no link to a shared chat/);
});

test("the list has no links, and the link is given when asked for", async (t) => {
  const steps = [{ calls: [["bash", {}]] }];
  const { l, h } = await host(t, steps);
  const at = join(l.env.AGENT_STATE, "shared");
  steps[0].calls[0][1].command = `ls -la ${at}; cat ${at}/*`;
  assert.match((await agent(l, ["collab", "list"])).out, /no chat is shared/);
  const { full, look } = await shared(h);
  const list = await agent(l, ["collab", "list", "-j"]);
  const { version, hosts } = JSON.parse(list.out);
  assert.equal(version, 1);
  assert.equal(hosts.length, 1);
  assert.deepEqual(
    [hosts[0].access, hosts[0].busy, hosts[0].cwd, hosts[0].inputKind],
    ["control", false, l.src, null],
  );
  assert.ok(!list.out.includes(full.split(".").at(-1)));
  const id = hosts[0].instanceId;
  assert.equal((await agent(l, ["collab", "link", id])).out.trim(), full);
  assert.equal(
    (await agent(l, ["collab", "link", String(hosts[0].pid), "--view"])).out.trim(),
    look,
  );
  assert.equal(JSON.parse((await agent(l, ["collab", "link", id, "--json"])).out).url, full);
  // The model's commands cannot read where the links are.
  h.keys("look\r");
  await until(() => l.asked.length === 2);
  assert.match(l.asked[1].body.messages.at(-1).content, /total|ls:|cat:/);
  assert.ok(!l.asked[1].body.messages.at(-1).content.includes(id));
  const from = h.out.length;
  h.keys("/leave\r");
  await h.sees(/no longer shared/, from);
  assert.match((await agent(l, ["collab", "list"])).out, /no chat is shared/);
  assert.equal((await agent(l, ["collab", "link", id])).code, 2);
});

test("a guest answers a question and gives leave", async (t) => {
  const { l, h } = await host(
    t,
    [
      { calls: [["ask", { question: "Which colour?", choices: ["red", "blue"] }]] },
      { calls: [["bash", { command: "echo made > made.txt" }]] },
      { say: "All done." },
    ],
    "--approve",
    "changes",
  );
  const { full, look } = await shared(h);
  const g = web(t, full);
  const s = web(t, look);
  await g.send("say", "go");
  const q = await g.sees("question", "Which colour?");
  assert.deepEqual(q.choices, ["red", "blue"]);
  const list = async () => JSON.parse((await agent(l, ["collab", "list", "-j"])).out).hosts[0];
  assert.deepEqual([(await list()).inputKind, (await list()).busy], ["ask", true]);
  await s.send("answer", "1", q.id);
  await s.sees("refused");
  await g.send("answer", "2", q.id);
  const p = await g.sees("question", "Run: echo made");
  assert.equal(p.tool, "allow");
  assert.equal((await list()).inputKind, "approval");
  await g.send("answer", "y", p.id);
  await until(() => g.text().includes("All done."));
  assert.equal(l.asked[1].body.messages.at(-1).content, "blue");
  assert.equal(readFileSync(join(l.src, "made.txt"), "utf8"), "made\n");
  assert.equal(g.all.filter((f) => f.kind === "answered").length, 2);
});

test("a guest stops the agent", async (t) => {
  const { h } = await host(t, [{ say: "I begin", hang: true, cut: true }, { say: "Fresh." }]);
  const { full } = await shared(h);
  const g = web(t, full);
  await g.send("say", "long work");
  await until(() => g.text().includes("I begin"));
  await g.send("stop");
  await g.sees("error", "stopped");
  await g.send("say", "again");
  await until(() => g.text().includes("Fresh."));
});

test("a guest in a terminal types, chats and stops", async (t) => {
  const { l, h } = await host(t, [
    { say: "One\ntwo\nthree." },
    { say: "I begin\n", hang: true, cut: true },
  ]);
  const { full } = await shared(h);
  const g = terminal(t, l, "join", full);
  await g.sees(/you can write, too/);
  await h.sees(/./);
  g.keys("count\r");
  await g.sees(/three\./);
  await h.sees(/three\./);
  g.keys("/chat only for you\r");
  const s = web(t, full);
  await s.sees("chat", "only for you");
  g.keys("more\r");
  await g.sees(/I begin/);
  g.keys("\x1b");
  await g.sees(/stopped/);
  g.keys("/leave\r");
  await until(() => g.over);
  assert.equal(l.asked.length, 2);
});

test("sharing starts by itself, and a new talk gets a new link", async (t) => {
  const l = await lab(t, [{ say: "Old talk." }, { say: "New talk." }]);
  await agent(l, ["config", "collab.auto", "view"]);
  const h = terminal(t, l, "chat", l.src, "--model", "m", "--url", l.url);
  const link = async () => {
    const { hosts } = JSON.parse((await agent(l, ["collab", "list", "--json"])).out);
    if (hosts.length !== 1) return;
    assert.equal(hosts[0].access, "view");
    assert.match(
      (await agent(l, ["collab", "link", hosts[0].instanceId])).out,
      /only shared to look/,
    );
    return (await agent(l, ["collab", "link", hosts[0].instanceId, "--view"])).out.trim();
  };
  const old = await until(link);
  const a = web(t, old);
  h.keys("first\r");
  await until(() => a.text().includes("Old talk."));
  h.keys("/new\r");
  await until(() => a.over);
  const next = await until(link);
  assert.notEqual(next, old);
  const b = web(t, next);
  h.keys("second\r");
  await until(() => b.text().includes("New talk."));
  assert.ok(!b.text().includes("Old"));
});

test("a stream shows every chat of the folder, without its secrets", async (t) => {
  const l = await lab(t, [
    { calls: [["bash", { command: "echo sesame-from-env; echo my_token = abc; seq 30" }]] },
    {
      say: "The key is sk-abcdefghijklmnopqrstuvwxyz0123 and\nthe door is open-sesame-1234.\nFine.",
    },
  ]);
  writeFileSync(join(l.src, ".env"), "DOOR=open-sesame-1234\n");
  await agent(l, ["config", "stream.hide", '["Fine"]']);
  const s = terminal(t, l, "stream", "--title", "Refactoring");
  const link = (await s.sees(/● (\S+) +"Refactoring"/))[1];
  assert.match((await agent(l, ["stream"])).out, /streamed already/);
  const g = web(t, link);
  await g.sees("meta", "Refactoring");
  const h = terminal(t, l, "chat", l.src, "--model", "m", "--url", l.url);
  await s.sees(/\+ /);
  h.keys("show me\r");
  await h.sees(/Fine/);
  await until(() => g.all.some((f) => f.kind === "done"));
  const all = JSON.stringify(g.all);
  assert.ok(g.text().includes("the door is"), all);
  for (const x of ["sk-abcdef", "open-sesame", "abc;", "Fine"])
    assert.ok(!all.includes(x), `${x} in ${all}`);
  assert.ok(
    g.all.every(
      (f) => (f.kind === "meta" && !f.pane) || f.kind === "people" || f.pane.startsWith("chat-"),
    ),
  );
  assert.match(g.all.find((f) => f.kind === "result").text, /more lines/);
  // They talk with each other, and the owner answers.
  await g.send("chat", "nice!");
  await s.sees(/eve: nice!/);
  s.keys("thank you\r/title Tests\r");
  await g.sees("chat", "thank you");
  await g.sees("meta", "Tests");
  await g.send("say", "do my work");
  await g.sees("refused");
  await h.sees(/LIVE 1/);
  h.keys("/quit\r");
  await until(() => g.all.some((f) => f.kind === "bye" && f.pane));
  s.keys("\x03");
  await until(() => g.over);
});

test("chats of several computers meet at one relay", async (t) => {
  const l = await lab(t, [{ say: "From afar." }]);
  const r = terminal(t, l, "relay", "--bind", "127.0.0.1:0");
  const url = (await r.sees(/relay on (http\S+)/))[1];
  await agent(l, ["config", "collab.relay", url]);
  await agent(l, ["config", "collab.address", "https://chat.example/page"]);
  const other = { ...l, env: { ...l.env, AGENT_STATE: join(l.root, "other") } };
  const h = terminal(t, l, "chat", l.src, "--model", "m", "--url", l.url);
  await h.sees(/\/help/);
  const { full } = await shared(h);
  assert.ok(full.startsWith(`https://chat.example/page/#${url}/r/`), full);
  const said = await agent(other, ["join", full], "hello\n");
  assert.match(said.out, /From afar\./);
  assert.equal((await fetch(`${url}/healthz`)).status, 200);
  assert.match(await (await fetch(url)).text(), /<title>Shared chat/);
  // It goes when the relay goes.
  r.keys("\x03");
  await until(() => r.over);
  assert.match((await agent(other, ["join", full])).out, /no such chat|cannot be reached/);
});

test("the code of a link can be read by a camera", async (t) => {
  const { h } = await host(t, []);
  const { full } = await shared(h);
  await h.sees(/only this computer/);
  // eslint-disable-next-line no-control-regex
  const rows = h.out
    .split("\n")
    .filter((r) => r.includes("\x1b[30;107m"))
    .map((r) => [...r.match(/107m([█▀▄ ]+)/)[1]]);
  const wide = rows[0].length;
  const dark = (x, y) => ["█", y % 2 ? "▄" : "▀"].includes(rows[(y + 2) >> 1][x + 2]);
  assert.equal(read(wide - 4, dark), full);
});

/** Reads a code of level L with the first mask, and checks its correction. */
function read(size, dark) {
  const v = (size - 17) / 4;
  const spare = [7, 10, 15, 20, 26, 18, 20, 24, 30, 18][v - 1];
  const parts = [1, 1, 1, 1, 1, 2, 2, 2, 2, 4][v - 1];
  const mid = v >= 7 ? [6, 2 * v + 8, size - 7] : [6, size - 7];
  const fixed = (x, y) =>
    x === 6 ||
    y === 6 ||
    (x < 9 && y < 9) ||
    (x > size - 9 && y < 9) ||
    (x < 9 && y > size - 9) ||
    (v >= 7 && ((x > size - 12 && y < 6) || (y > size - 12 && x < 6))) ||
    (v > 1 &&
      mid.some((a) =>
        mid.some(
          (b) =>
            !((a === 6 && b === 6) || (a === 6 && b === size - 7) || (a === size - 7 && b === 6)) &&
            Math.abs(a - x) < 3 &&
            Math.abs(b - y) < 3,
        ),
      ));
  const bits = [];
  for (let right = size - 1, up = true; right > 0; right -= right === 8 ? 3 : 2, up = !up)
    for (let n = 0; n < size; n++)
      for (const x of [right, right - 1]) {
        const y = up ? size - 1 - n : n;
        if (!fixed(x, y)) bits.push(dark(x, y) !== ((x + y) % 2 === 0));
      }
  const all = [];
  for (let k = 0; k + 8 <= bits.length; k += 8)
    all.push(bits.slice(k, k + 8).reduce((a, b) => a * 2 + b, 0));
  const room = all.length - spare * parts;
  const short = Math.floor(room / parts);
  const few = parts - (room % parts);
  const blocks = Array.from({ length: parts }, () => []);
  let at = 0;
  for (let k = 0; k <= short; k++)
    for (let p = 0; p < parts; p++) if (k < short || p >= few) blocks[p].push(all[at++]);
  const data = blocks.flat();
  for (let k = 0; k < spare; k++) for (let p = 0; p < parts; p++) blocks[p].push(all[at++]);
  const mul = (a, b) => {
    let z = 0;
    for (let i = 7; i >= 0; i--) z = (z << 1) ^ ((z >> 7) * 0x11d) ^ (((b >> i) & 1) * a);
    return z;
  };
  for (const b of blocks)
    for (let k = 0, root = 1; k < spare; k++, root = mul(root, 2))
      assert.equal(
        b.reduce((sum, x) => mul(sum, root) ^ x, 0),
        0,
        "the correction is wrong",
      );
  const text = data.flatMap((b) => [b >> 4, b & 15]);
  assert.equal(text[0], 4);
  const wide = v < 10 ? 2 : 4;
  const n = text.slice(1, 1 + wide).reduce((a, b) => a * 16 + b, 0);
  const said = [];
  for (let k = 0; k < n; k++) said.push(text[1 + wide + 2 * k] * 16 + text[2 + wide + 2 * k]);
  return Buffer.from(said).toString();
}

test("a guest fills in a form, field by field", async (t) => {
  const html =
    '<form><label><input type="radio" name="db" value="pg"> Postgres</label><label><input type="radio" name="db" value="lite"> SQLite</label><p>Replicas</p><input type="number" name="n" max="5"></form>';
  const { l, h } = await host(t, [{ calls: [["ask", { html }]] }, { say: "All done." }]);
  const { full } = await shared(h);
  const g = web(t, full);
  await g.send("say", "go");
  const q = await g.sees("question", "A note: add");
  assert.deepEqual(q.choices, ["Postgres", "SQLite", "Other (type your own)"]);
  await g.send("answer", "2 -- small is enough", q.id);
  const p = await g.sees("question", "Replicas");
  await g.send("answer", "9", p.id);
  const again = await g.sees("question", "at most 5");
  await g.send("answer", "3", again.id);
  await until(() => g.text().includes("All done."));
  assert.equal(
    l.asked[1].body.messages.at(-1).content,
    'User answers:\n{\n  "db": "lite",\n  "n": 3\n}\nOption notes:\n- db / SQLite: small is enough',
  );
});

test("stream.serverUrl names the server a stream goes to", async (t) => {
  const l = await lab(t, []);
  const port = 20000 + ((process.pid + 7) % 20000);
  const relay = spawn(BIN, ["relay", "--bind", `127.0.0.1:${port}`], {
    env: l.env,
    stdio: "ignore",
  });
  t.after(() => relay.kill());
  const url = `http://127.0.0.1:${port}`;
  await until(() =>
    fetch(`${url}/healthz`).then(
      (r) => r.ok,
      () => false,
    ),
  );
  await agent(l, ["config", "stream.serverUrl", url]);
  const s = terminal(t, l, "stream", "--title", "Elsewhere");
  const link = (await s.sees(/● (\S+) +"Elsewhere"/))[1];
  assert.ok(link.includes(`127.0.0.1:${port}`), link);
});
