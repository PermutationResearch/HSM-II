// The tools beyond files and commands, called through the built server.
//   blood build -o agent && node --test tools.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import {
  chmodSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
  existsSync,
} from "node:fs";
import { once } from "node:events";
import { createServer } from "node:http";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";
import test from "node:test";

const BIN = process.env.AGENT_BIN ?? resolve(import.meta.dirname, "agent");

/** A tool server that stays, as an engine keeps it for a turn. */
function shop(t, more = [], env = {}) {
  const root = realpathSync(mkdtempSync(join(homedir(), ".agent-tools-")));
  const src = join(root, "src");
  for (const d of ["src", "desk", "desk/tmp"]) mkdirSync(join(root, d));
  execFileSync("git", ["init", "-q"], { cwd: src });
  const child = spawn(
    BIN,
    [
      "tools",
      "--root",
      src,
      "--scratch",
      join(root, "desk/tmp"),
      "--log",
      join(root, "desk/log.jsonl"),
      ...more,
    ],
    {
      stdio: ["pipe", "pipe", "inherit"],
      env: {
        ...process.env,
        AGENT_CONFIG: join(root, "config"),
        AGENT_STATE: join(root, "state"),
        CODE_INDEX_DB: join(root, "i.sqlite"),
        ...env,
      },
    },
  );
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  t.after(async () => {
    child.kill();
    await new Promise((r) => setTimeout(r, 300));
    rmSync(root, { recursive: true, force: true });
  });
  let id = 0;
  const raw = async (method, params) => {
    child.stdin.write(`${JSON.stringify({ id: ++id, method, params })}\n`);
    return JSON.parse((await lines.next()).value).result;
  };
  const call = async (name, args = {}) => {
    const r = await raw("tools/call", { name, arguments: args });
    return { bad: r.isError, text: r.content[0].text, part: r.content[0] };
  };
  const put = (name, text) => writeFileSync(join(src, name), text);
  return { root, src, child, raw, call, put, get: (name) => readFileSync(join(src, name), "utf8") };
}

test("a shell remembers its folder, variables and functions", async (t) => {
  const s = shop(t);
  await s.call("bash", { command: "mkdir -p in && cd in && export A=1 && f() { echo F$1; }" });
  const r = await s.call("bash", { command: "f $A; pwd" });
  assert.equal(r.text, `F1\n${s.src}/in\n`);
  assert.match((await s.call("bash", { command: "exit 3" })).text, /\[exit 3\]/);
  assert.match(
    (await s.call("bash", { command: "tty", terminal: true })).text,
    /\/dev\/(tty|console)/,
  );
});

test("a job goes on, takes text, is waited for, and ends with its owner", async (t) => {
  const s = shop(t);
  assert.match(
    (await s.call("bash", { command: "read x; echo GOT $x; exit 4", background: true })).text,
    /started as job-1/,
  );
  assert.match((await s.call("job", { action: "list" })).text, /job-1 {2}running/);
  await s.call("job", { action: "send", name: "job-1", text: "it\n" });
  assert.match(
    (await s.call("job", { action: "wait", name: "job-1" })).text,
    /GOT it\n\n\[ended with 4/,
  );
  await s.call("bash", { command: "echo up; sleep 60", background: true, name: "server" });
  assert.match(
    (await s.call("bash", { command: "echo two; sleep 60", background: true, name: "server" }))
      .text,
    /started as server/,
  );
  assert.match((await s.call("job", { action: "list" })).text, /^server {2}running .*two/m);
  assert.match((await s.call("job", { action: "stop", name: "server" })).text, /ended with 143/);
  await s.call("bash", { command: "sleep 61.7", background: true, name: "left" });
  s.child.kill();
  await new Promise((r) => setTimeout(r, 1000));
  assert.ok(existsSync(join(s.root, "desk/jobs/left.exit")), "it did not end with its owner");
});

/** `agent ps` for the folder of a shop. */
const ps = (s, ...words) => {
  const env = { ...process.env, AGENT_STATE: join(s.root, "state") };
  return spawnSync(BIN, ["ps", ...words, "--dir", join(s.root, "src")], { env, encoding: "utf8" });
};
const listed = (s) => JSON.parse(ps(s, "list", "--json").stdout);
async function until(what, ms = 10_000) {
  const end = Date.now() + ms;
  for (;;) {
    const x = await what();
    if (x) return x;
    assert.ok(Date.now() < end, `never: ${what}`);
    await new Promise((r) => setTimeout(r, 50));
  }
}

test("a service outlives its chat, and is looked after from outside", async (t) => {
  const s = shop(t);
  const command =
    "trap 'echo bye; exit 5' TERM; trap 'echo int' INT; echo up; while :; do read -t 0.2 x && echo GOT $x; done";
  await s.call("bash", { command, background: true, name: "web", stays: "detached" });
  await s.call("bash", { command: "sleep 62.3", background: true, name: "own" });
  s.child.kill();
  await until(() => listed(s).find((j) => j.name === "own").state === "exited");
  const [web] = listed(s).filter((j) => j.name === "web");
  assert.deepEqual([web.state, web.mode, web.restarts], ["running", "detached", 0]);
  assert.match(ps(s).stdout, /^ID +NAME +STATE +PID/);
  const log = () => ps(s, "logs", "web").stdout;
  await until(() => log().includes("up"));
  assert.equal(ps(s, "send", "web", "hello\\n").status, 0);
  await until(() => log().includes("GOT hello"));
  assert.equal(ps(s, "send", "web", "--signal", "SIGINT").status, 0);
  await until(() => log().includes("int"));
  assert.equal(ps(s, "logs", "web", "--grep", "^GOT").stdout, "GOT hello\n");
  assert.equal(ps(s, "logs", "web", "--head", "-n", "1").stdout, "up\n");
  const old = web.pid;
  assert.equal(ps(s, "restart", "web").status, 0);
  await until(() =>
    listed(s).some((j) => j.name === "web" && j.state === "running" && j.pid !== old),
  );
  const follow = spawn(BIN, ["ps", "logs", web.id, "-f", "--dir", join(s.root, "src")], {
    env: { ...process.env, AGENT_STATE: join(s.root, "state") },
  });
  let heard = "";
  follow.stdout.on("data", (x) => (heard += x));
  await until(() => log().includes("up"));
  // It is given time to say goodbye.
  assert.match(ps(s, "stop", "web").stdout, /ended with 5/);
  await once(follow, "close");
  assert.match(heard, /bye/);
  assert.match(ps(s, "restart", "own").stderr, /its chat is over/);
  assert.match(ps(s, "info", "nobody").stderr, /there is no job nobody/);
  assert.equal(JSON.parse(ps(s, "info", "web").stdout).exitCode, "5");
});

test("a service that fails is started again, and one that will not end is killed", async (t) => {
  const s = shop(t);
  await s.call("bash", {
    command: "echo try; sleep 0.1; exit 3",
    background: true,
    name: "bad",
    stays: "persist",
  });
  await until(() => listed(s)[0].restarts >= 2);
  assert.match(ps(s, "logs", "bad").stdout, /try\n\[ended with 3; started again\]\ntry/);
  assert.equal(ps(s, "mode", "bad", "session").status, 0);
  await until(() => listed(s)[0].state === "exited");
  await s.call("bash", {
    command: "trap '' TERM; echo on; while :; do sleep 0.1; done",
    background: true,
    name: "deaf",
    stays: "detached",
  });
  await until(() => ps(s, "logs", "deaf").stdout.includes("on"));
  assert.match(ps(s, "stop", "deaf", "--timeout", "1").stdout, /ended with 137/);
  assert.match(ps(s, "mode", "deaf", "forever").stderr, /mode is persist/);
});

test("a job is waited for until it is ready", async (t) => {
  const s = shop(t);
  const go = (command, ready, name = "r") =>
    s.call("bash", { command, background: true, name, ready });
  assert.match(
    (await go("sleep 0.3; echo listening on 1; sleep 60", { log: "^listening" })).text,
    /r is ready\nlistening/,
  );
  const serve = "sleep 0.3; python3 -m http.server 8765 --bind 127.0.0.1";
  assert.match((await go(serve, { port: 8765 })).text, /r is ready/);
  assert.match((await go("exit 4", { port: 8766 })).text, /not ready: it ended with 4/);
  assert.match(
    (await go("sleep 60", { log: "no", timeout: 0.5 })).text,
    /still running, but not ready/,
  );
  assert.ok((await go("x", { log: "(" })).bad);
});

test("cells of Python and JavaScript remember, and show errors", async (t) => {
  const s = shop(t);
  for (const [language, first, second, bad] of [
    ["python", "import math\nn = 2", "print('p')\nmath.pow(n, 3)", "n / 0"],
    [
      "javascript",
      "const fs = require('fs'); n = 2",
      "console.log('p'); await Promise.resolve(n * 4)",
      "nope()",
    ],
  ]) {
    assert.equal((await s.call("eval", { language, code: first })).bad, false);
    const r = await s.call("eval", {
      language,
      code: language === "javascript" ? "console.log('p'); n * 4" : second,
    });
    assert.match(r.text, /^p\n8/, r.text);
    const e = await s.call("eval", { language, code: bad });
    assert.ok(e.bad && /ZeroDivision|not defined/.test(e.text), e.text);
  }
  assert.match(
    (await s.call("eval", { language: "python", code: "while True: pass", timeout_seconds: 1 }))
      .text,
    /stopped after 1 seconds/,
  );
});

/** A PDF with one page that shows `drawing`, made a little wrong, as many are. */
function pdf(drawing) {
  const parts = [
    "<</Type/Catalog/Pages 2 0 R>>",
    "<</Type/Pages/Kids[3 0 R]/Count 1>>",
    "<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 200]/Contents 4 0 R/Resources<</Font<</F1 5 0 R>>>>>>",
    `<</Length ${drawing.length}>>stream\n${drawing}\nendstream`,
    "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>",
  ];
  let out = "%PDF-1.4\n";
  const at = parts.map((p, k) => {
    const from = out.length;
    out += `${k + 1} 0 obj${p}endobj\n`;
    return from;
  });
  const table = at.map((n) => `${String(n).padStart(10, "0")} 00000 n \n`).join("");
  return `${out}xref\n0 6\n0000000000 65535 f \n${table}trailer<</Size 6/Root 1 0 R>>\nstartxref\n${out.length}\n%%EOF\n`;
}

test("pictures, folders, archives, databases and documents can be read", async (t) => {
  const s = shop(t);
  const sh = (c) => execFileSync("/bin/bash", ["-c", c], { cwd: s.src });
  s.put("a.txt", "inside\n");
  sh(
    'zip -q a.zip a.txt; tar czf a.tgz a.txt; sqlite3 d.db \'create table t(a,b); insert into t values(1,"x"),(2,"y")\'',
  );
  if (process.platform === "darwin") {
    sh(
      "printf 'WORDS here' > w.txt; textutil -convert docx w.txt; cupsfilter w.txt > w.pdf 2>/dev/null || true",
    );
  } else {
    mkdirSync(join(s.src, "word"));
    s.put(
      "word/document.xml",
      "<w:document><w:p><w:r><w:t>WORDS here</w:t></w:r></w:p><w:p><w:t>a &lt; b</w:t></w:p></w:document>",
    );
    sh(
      "zip -q w.docx word/document.xml; printf 'WORDS here' > w.txt; magick -size 300x100 xc:white scan.pdf",
    );
    s.put("w.pdf", pdf("BT /F1 12 Tf 20 100 Td (WORDS here) Tj ET"));
  }
  // One red dot.
  writeFileSync(
    join(s.src, "p.png"),
    Buffer.from(
      "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg==",
      "base64",
    ),
  );
  const p = await s.call("read", { path: "p.png" });
  assert.equal(p.part.type, "image");
  assert.equal(p.part.mimeType, "image/jpeg");
  assert.match((await s.call("read", { path: "." })).text, /a\.txt\t7B?\n/);
  assert.match((await s.call("read", { path: "a.zip" })).text, /a\.txt/);
  assert.equal((await s.call("read", { path: "a.zip:a.txt" })).text, "1\tinside\n");
  assert.equal((await s.call("read", { path: "a.tgz:a.txt" })).text, "1\tinside\n");
  assert.match((await s.call("read", { path: "d.db" })).text, /table t/i);
  assert.match((await s.call("read", { path: "d.db:t" })).text, /2\t2\ty/);
  assert.match((await s.call("read", { path: "d.db:t:1" })).text, /1\tx/);
  assert.match((await s.call("read", { path: "d.db:select sum(a) s from t" })).text, /3/);
  assert.ok((await s.call("read", { path: "d.db:with x as (select 1) delete from t" })).bad);
  assert.match((await s.call("read", { path: "w.docx" })).text, /WORDS here/);
  if (process.platform === "linux") {
    assert.match((await s.call("read", { path: "w.docx" })).text, /WORDS here\n2\ta < b/);
    assert.match((await s.call("read", { path: "w.pdf" })).text, /^1\t\[page 1\]\n2\tWORDS here/);
    assert.match((await s.call("read", { path: "scan.pdf" })).text, /has no text/);
    s.put("not.png", "not a picture");
    assert.match((await s.call("read", { path: "not.png" })).text, /is not a picture/);
  }
  if (readFileSync(join(s.src, "w.pdf")).length)
    assert.match((await s.call("read", { path: "w.pdf" })).text, /WORDS here/);
});

test("files are found by name, without the ignored ones", async (t) => {
  const s = shop(t);
  mkdirSync(join(s.src, "lib/deep"), { recursive: true });
  for (const f of ["lib/a.ts", "lib/deep/b.ts", "c.js", "skip.ts"]) s.put(f, "");
  s.put(".gitignore", "skip.ts\n");
  const glob = async (pattern, more) =>
    (await s.call("glob", { pattern, ...more })).text.split("\n").sort();
  assert.deepEqual(await glob("*.ts"), ["lib/a.ts", "lib/deep/b.ts"]);
  assert.deepEqual(await glob("lib/*.ts"), ["lib/a.ts"]);
  assert.deepEqual(await glob("lib/**/*.{ts,js}"), ["lib/a.ts", "lib/deep/b.ts"]);
  assert.deepEqual(await glob("?.js"), ["c.js"]);
  assert.deepEqual(await glob("deep", { kind: "folder" }), ["lib/deep"]);
});

test("a patch is done as a whole or not at all, and an edit forgives depth", async (t) => {
  const s = shop(t);
  s.put("a.py", "def f():\n    x = 1\n    return x\n");
  s.put("b.txt", "one\ntwo\n");
  const patch = (end) =>
    `*** Begin Patch\n*** Update File: a.py\n@@\n def f():\n-    x = 1\n+    x = 2\n     return x\n*** Update File: b.txt\n*** Move to: c.txt\n@@\n one\n-${end}\n+three\n*** Add File: d.txt\n+new\n*** End Patch`;
  const no = await s.call("apply_patch", { patch: patch("nothing") });
  assert.ok(no.bad);
  assert.match(s.get("a.py"), /x = 1/);
  const yes = await s.call("apply_patch", { patch: patch("two") });
  assert.equal(yes.bad, false, yes.text);
  assert.match(s.get("a.py"), /x = 2/);
  assert.equal(s.get("c.txt"), "one\nthree\n");
  assert.equal(s.get("d.txt"), "new\n");
  assert.ok(!existsSync(join(s.src, "b.txt")));
  await s.call("edit", { path: "a.py", old: "x = 2\nreturn x", new: "y = 3\nreturn y" });
  assert.equal(s.get("a.py"), "def f():\n    y = 3\n    return y\n");
});

test("merge conflicts are listed and settled one by one", async (t) => {
  const s = shop(t);
  const c = (n) => `<<<<<<< HEAD\nours${n}\n=======\ntheirs${n}\n>>>>>>> b\n`;
  s.put("m.txt", `top\n${c(1)}mid\n${c(2)}end\n`);
  assert.match(
    (await s.call("conflicts", { path: "m.txt" })).text,
    /## 2, line 8\nours:\nours2\ntheirs:\ntheirs2/,
  );
  assert.match((await s.call("conflicts", { path: "m.txt", at: 2, take: "both" })).text, /^1 left/);
  await s.call("conflicts", { path: "m.txt", take: "theirs" });
  assert.equal(s.get("m.txt"), "top\ntheirs1\nmid\nours2\ntheirs2\nend\n");
});

test("the web is closed unless opened, and never leads to this computer", async (t) => {
  const server = createServer((req, res) => {
    res.setHeader("content-type", "text/html");
    if (req.url.startsWith("/html"))
      return res.end(
        '<a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fex.org%2Fa%3Fb%3D1&amp;rut=1">An <b>answer</b></a><a class="result__snippet" href="x">Some &amp; text</a>',
      );
    res.end("<h1>SECRET ADMIN</h1>");
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server.close());
  const at = `http://127.0.0.1:${server.address().port}`;
  const shut = shop(t);
  assert.match((await shut.call("read", { path: at })).text, /web is closed/);
  assert.ok(!(await shut.raw("tools/list", {})).tools.some((x) => x.name === "web_search"));
  const keys = {
    BRAVE_API_KEY: "",
    TAVILY_API_KEY: "",
    EXA_API_KEY: "",
    SEARXNG_URL: "",
    AGENT_SEARCH_URL: `${at}/html/`,
  };
  const open = shop(t, ["--web"], keys);
  assert.match((await open.call("read", { path: at })).text, /leads to this computer/);
  assert.match(
    (await open.call("web_search", { query: "é b" })).text,
    /1\. An answer\n {3}https:\/\/ex\.org\/a\?b=1\n {3}Some & text/,
  );
  const near = shop(t, ["--web", "--network", "local"], keys);
  assert.match((await near.call("read", { path: at })).text, /SECRET ADMIN/);
});

test("a page is converted by fcb, or by textutil without it", async (t) => {
  const server = createServer((req, res) => {
    if (req.url === "/old") return res.writeHead(302, { location: "/new/" }).end();
    res.setHeader("content-type", "text/html");
    res.end('<h1>Title</h1><aside class="note">Use ARM64</aside><aside>Menu</aside>');
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server.close());
  const at = `http://127.0.0.1:${server.address().port}`;
  const dir = realpathSync(mkdtempSync(join(homedir(), ".agent-fcb-")));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const read = async (body) => {
    const bin = join(dir, `fcb-${body.length}`);
    if (body) writeFileSync(bin, `#!/bin/sh\n${body}\n`, { mode: 0o755 });
    const s = shop(t, ["--web", "--network", "local"], { FCB_BIN: bin });
    return (await s.call("read", { path: `${at}/old` })).text;
  };
  const good = await read('echo "# $1 $3"; cat "$2"');
  assert.ok(good.includes(`# file ${at}/new/`), good);
  assert.ok(good.includes("<div>Use ARM64</div><aside>Menu</aside>"), good);
  // Not installed, failing, and finding nothing.
  for (const body of ["", "echo BROKEN; exit 1", "echo"]) {
    const text = await read(body);
    assert.match(text, /Title\n2\tUse ARM64/);
    assert.ok(!text.includes("BROKEN") && !text.includes("<h1>"), text);
  }
});

test("another folder can be opened for changes, but not its Git settings", async (t) => {
  const other = realpathSync(mkdtempSync(join(homedir(), ".agent-also-")));
  t.after(() => rmSync(other, { recursive: true, force: true }));
  execFileSync("git", ["init", "-q"], { cwd: other });
  const s = shop(t, ["--also", other]);
  assert.equal((await s.call("write", { path: join(other, "x"), content: "1" })).bad, false);
  assert.equal(
    (await s.call("write", { path: join(other, ".git/config"), content: "1" })).bad,
    true,
  );
});

test("a language server finds, explains, renames and reports", async (t) => {
  const s = shop(t);
  s.put(
    "a.c",
    "int twice(int n) { return 2 * n; }\nint main(void) { return twice(4) - twice(4); }\n",
  );
  const lsp = async (action, more = {}) => {
    const r = await s.call("lsp", { action, path: "a.c", ...more });
    return r.bad ? `BAD ${r.text}` : r.text;
  };
  assert.match(await lsp("symbols"), /^twice.* :1\nmain.* :2/);
  assert.match(await lsp("definition", { symbol: "twice", line: 2 }), /^a\.c:1: int twice/);
  assert.equal((await lsp("references", { symbol: "twice" })).trim().split("\n").length, 3);
  assert.match(await lsp("hover", { symbol: "twice", line: 2 }), /int n/);
  assert.match(await lsp("rename", { symbol: "twice", to: "dé" }), /renamed in a\.c/);
  assert.equal(
    s.get("a.c"),
    "int dé(int n) { return 2 * n; }\nint main(void) { return dé(4) - dé(4); }\n",
  );
  assert.equal(await lsp("diagnostics"), "nothing is wrong in a.c");
  s.put("a.c", "int main(void) {\n      return nope;\nint x; }\n");
  assert.match(await lsp("diagnostics"), /a\.c:2: error: .*nope/);
  assert.match(await lsp("format"), /^tidied/);
  assert.match(s.get("a.c"), /\n {2,4}return nope;\n/);
  assert.match(await lsp("hover", { symbol: "absent" }), /^BAD absent is not in a\.c/);
  assert.match(
    (await s.call("lsp", { action: "symbols", path: "x.txt" })).text,
    /no language server is known/,
  );
});

// Speaks as debugpy does, and "runs" a program of which it knows the values.
const ADAPTER = `import json,sys
def say(o):
    b=json.dumps(o).encode(); sys.stdout.buffer.write(b"Content-Length: %d\\r\\n\\r\\n"%len(b)+b); sys.stdout.buffer.flush()
def event(n,**b): say({"type":"event","event":n,"body":b})
held=None; k=0
while True:
    head=sys.stdin.buffer.readline()
    if not head: break
    sys.stdin.buffer.readline(); r=json.loads(sys.stdin.buffer.read(int(head.split(b":")[1])))
    c=r["command"]; a=r["arguments"]; body={}
    def ok(q=r,b=None): say({"type":"response","request_seq":q["seq"],"success":True,"command":q["command"],"body":b or {}})
    if c=="launch": held=r; path=a["program"]; event("initialized"); continue
    if c=="setBreakpoints": stop=a["breakpoints"][0]; body={"breakpoints":[{"verified":True}]}
    if c=="stackTrace": body={"stackFrames":[{"id":7,"name":"total","line":stop["line"]+k,"source":{"path":path}},{"id":8,"name":"<module>","line":9,"source":{"path":path}}]}
    if c=="scopes": body={"scopes":[{"name":"Locals","variablesReference":1}]}
    if c=="variables": body={"variables":[{"name":"all","value":"[1, 2]","variablesReference":2}] if a["variablesReference"]==1 else [{"name":"0","value":"1","variablesReference":0}]}
    if c=="evaluate":
        if a["expression"]=="nope": say({"type":"response","request_seq":r["seq"],"success":False,"command":c,"message":"NameError"}); continue
        body={"result":a["expression"]+"!","variablesReference":0}
    ok(b=body)
    if c=="configurationDone": ok(held); event("output",category="stdout",output="hello\\n"); event("stopped",reason="breakpoint "+stop.get("condition",""),threadId=5)
    if c=="next": assert a["threadId"]==5; k=1; event("stopped",reason="step",threadId=5)
    if c=="continue": event("exited",exitCode=3); event("terminated")
`;

test("a program is debugged: stops, values, steps and the end", async (t) => {
  const s = shop(t);
  mkdirSync(join(s.src, ".venv/bin"), { recursive: true });
  s.put("adapter.py", ADAPTER);
  s.put(".venv/bin/python", '#!/bin/sh\n[ "$1" = -c ] || exec python3 adapter.py\n');
  chmodSync(join(s.src, ".venv/bin/python"), 0o755);
  s.put("p.py", "def total():\n    all = [1, 2]\n    return all\n");
  const debug = async (action, more = {}) => {
    const r = await s.call("debug", { action, seconds: 10, ...more });
    return r.bad ? `BAD ${r.text}` : r.text;
  };
  const first = await debug("start", {
    program: "p.py",
    stops: [{ path: "p.py", line: 2, when: "x" }],
  });
  assert.match(
    first,
    /^hello\n\n\[stopped: breakpoint x\]\n0 total p\.py:2 {2}all = \[1, 2\]\n1 <module> p\.py:9/,
  );
  assert.match(await debug("vars"), /Locals:\n {2}all = \[1, 2\]\n {4}0 = 1/);
  assert.equal(await debug("value", { text: "k" }), "k!");
  assert.match(await debug("value", { text: "nope" }), /^BAD .*NameError/);
  assert.match(await debug("next"), /stopped: step[^]*p\.py:3 {2}return all/);
  assert.match(await debug("go"), /the program ended with 3/);
  assert.match(await debug("vars"), /^BAD nothing is being debugged/);
  if (spawnSync("DevToolsSecurity", ["-status"], { encoding: "utf8" }).stdout?.includes("disabled"))
    assert.match(await debug("start", { program: "x" }), /does not let programs be debugged/);
});

test("files are formatted on change, and only the chosen tools are there", async (t) => {
  const s = shop(t, ["--tidy", "--tools=-bash,-eval"]);
  await s.call("write", { path: "a.c", content: "int x(void){\n        return 1;\n  }\nint y;\n" });
  assert.match(s.get("a.c"), /^int x\(void\) ?\{ return 1; \}\nint y;\n/);
  const names = async (of) => (await of.raw("tools/list", {})).tools.map((x) => x.name);
  assert.ok(!(await names(s)).includes("bash") && (await names(s)).includes("read"));
  assert.match((await s.call("bash", { command: "echo hi" })).text, /there is no tool bash/);
  assert.deepEqual(await names(shop(t, ["--tools", "read, glob"])), ["read", "glob"]);
});
