// Runs a private copy of the installed guard: node --test guard.test.mjs
// GUARD_SOURCE picks the scripts under test (this folder by default), so the
// same tests show the faults of an older guard. No model account is used.
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  constants,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import http from "node:http";
import { homedir } from "node:os";
import { join } from "node:path";
import test from "node:test";

const HERE = import.meta.dirname;
const LIVE = join(homedir(), ".local/share/omp-blood-privacy");
const SOURCE = process.env.GUARD_SOURCE ?? HERE;
// Not every computer has omp: the tests are then skipped, not broken.
const LAUNCHER = join(homedir(), "bin/omp");
const OMP = existsSync(LAUNCHER) && readFileSync(LAUNCHER, "utf8").match(/omp-[0-9.]+/)?.[0];
const skip = process.platform !== "darwin" || !OMP || !existsSync(join(LIVE, "originals", OMP));

function lab(t) {
  // The agent knows the guard by this folder name. Sockets need a short path.
  const top = mkdtempSync(join(homedir(), ".gt-"));
  t.after(() => rmSync(top, { recursive: true, force: true }));
  const base = join(top, "omp-blood-privacy");
  for (const d of ["", "run", "originals", "engine"]) mkdirSync(join(base, d), { mode: 0o700 });
  writeFileSync(join(base, "policy-marker"), "", { mode: 0o600 });
  for (const f of ["blood-agent", OMP])
    execFileSync("/bin/cp", ["-cp", join(LIVE, "originals", f), join(base, "originals", f)]);
  execFileSync("/bin/cp", [
    "-cp",
    join(LIVE, "originals/blood-agent"),
    join(base, "engine/blood-agent"),
  ]);
  chmodSync(join(base, "engine/blood-agent"), 0o700);
  execFileSync("/bin/cp", ["-c", join(LIVE, "engine/checkout"), join(base, "engine/checkout")]);
  copyFileSync(join(SOURCE, "guard.py"), join(base, "guard.py"));
  if (SOURCE === LIVE)
    for (const f of ["launch", "shop.py", "shop.sb"]) copyFileSync(join(LIVE, f), join(base, f));
  else execFileSync("/usr/bin/python3", [join(HERE, "build.py"), join(base, "guard.py"), base]);
  chmodSync(join(base, "launch"), 0o700);
  const omp = join(top, "omp");
  writeFileSync(omp, `#!/bin/sh\nexec /usr/bin/python3 -I "${base}/guard.py" ${OMP} "$@"\n`, {
    mode: 0o755,
  });
  // guard.py names omp by the launcher in the home folder it runs with.
  const home = join(top, "h");
  mkdirSync(join(home, ".local/bin"), { recursive: true });
  copyFileSync(omp, join(home, ".local/bin/omp"), constants.COPYFILE_EXCL);
  chmodSync(join(home, ".local/bin/omp"), 0o755);
  const project = join(top, "p");
  mkdirSync(project);
  writeFileSync(join(project, "a.txt"), "MARKER-ONE\n");
  const env = {
    HOME: home,
    USER: process.env.USER,
    SHELL: "/bin/zsh",
    TERM: "xterm-256color",
    LANG: "en_US.UTF-8",
    TMPDIR: process.env.TMPDIR,
    PATH: `${top}:/usr/bin:/bin:/usr/sbin:/sbin`,
    OMP_BIN: omp,
  };
  return { top, base, omp, home, project, env };
}

// Answers as an OpenAI-style server would: one tool call for each step, then words.
async function model(t, steps) {
  const seen = [];
  const server = http.createServer((q, r) => {
    let body = "";
    q.on("data", (d) => (body += d));
    q.on("end", () => {
      if (!q.url.endsWith("/chat/completions")) return r.end('{"data":[]}');
      const b = JSON.parse(body);
      const results = b.messages
        .filter((m) => m.role === "tool")
        .map((m) => JSON.stringify(m.content));
      if (b.tools?.length) seen.splice(0, seen.length, ...results);
      const step = b.tools?.length ? steps[results.length] : undefined;
      const name =
        step &&
        b.tools.map((x) => x.function.name).find((n) => n === step[0] || n.endsWith("_" + step[0]));
      const delta = name
        ? {
            role: "assistant",
            tool_calls: [
              {
                index: 0,
                id: "c" + results.length,
                type: "function",
                function: { name, arguments: JSON.stringify(step[1]) },
              },
            ],
          }
        : { role: "assistant", content: "finished" };
      r.writeHead(200, { "content-type": "text/event-stream" });
      const send = (d, f) =>
        r.write(
          `data: ${JSON.stringify({ id: "x", object: "chat.completion.chunk", created: 1, model: "m", choices: [{ index: 0, delta: d, finish_reason: f }] })}\n\n`,
        );
      send(delta, null);
      send({}, name ? "tool_calls" : "stop");
      r.end("data: [DONE]\n\n");
    });
  });
  await new Promise((ok) => server.listen(0, "127.0.0.1", ok));
  t.after(() => server.close());
  return { seen, url: `http://127.0.0.1:${server.address().port}/v1` };
}

function start(program, args, options) {
  return new Promise((ok) => {
    const p = spawn(program, args, { ...options, stdio: ["ignore", "pipe", "pipe"] });
    let out = "";
    p.stdout.on("data", (d) => (out += d));
    p.stderr.on("data", (d) => (out += d));
    const timer = setTimeout(() => p.kill("SIGKILL"), 110_000);
    p.on("close", (code) => {
      clearTimeout(timer);
      ok({ code, out });
    });
  });
}

test(
  "an agent on the omp engine can read, change files and run commands",
  { skip, timeout: 120_000 },
  async (t) => {
    const l = lab(t);
    const m = await model(t, [
      ["read", { path: "a.txt" }],
      ["write", { path: "b.txt", content: "MARKER-TWO\n" }],
      ["bash", { command: "cat a.txt b.txt" }],
    ]);
    mkdirSync(join(l.home, ".omp/agent"), { recursive: true });
    writeFileSync(
      join(l.home, ".omp/agent/models.yml"),
      `providers:\n  fake:\n    baseUrl: ${m.url}\n    apiKey: none\n    api: openai-completions\n    models:\n      - id: m\n        name: m\n        contextWindow: 100000\n        maxTokens: 1000\n`,
    );
    // A background omp of another, unguarded session must not be the one that serves us.
    const other = spawn(join(l.base, "originals", OMP), ["__omp_worker_daemon"], {
      env: l.env,
      stdio: "ignore",
    });
    other.on("error", () => {});
    t.after(() => other.kill());
    const child = spawn(
      join(l.base, "launch"),
      [
        "blood-agent",
        "chat",
        "--json",
        "--fleeting",
        "--engine",
        "omp",
        "--model",
        "fake/m",
        l.project,
      ],
      { env: l.env, stdio: ["pipe", "pipe", "pipe"] },
    );
    t.after(() => child.kill());
    let out = "";
    child.stderr.on("data", (d) => (out += d));
    await new Promise((ok) => {
      const timer = setTimeout(ok, 90_000);
      child.stdout.on("data", (d) => {
        out += d;
        if (/"type":\s*"done"/.test(out)) {
          clearTimeout(timer);
          ok();
        }
      });
      child.on("close", ok);
      child.stdin.write('{"say":"go"}\n');
    });
    assert.equal(m.seen.length, 3, out.slice(-3000));
    assert.match(m.seen[0], /MARKER-ONE/);
    assert.match(m.seen[2], /MARKER-ONE.*MARKER-TWO/);
    assert.equal(readFileSync(join(l.project, "b.txt"), "utf8"), "MARKER-TWO\n");
  },
);

test(
  "what omp asks the terminal to start again goes through the guard",
  { skip, timeout: 150_000 },
  async (t) => {
    const l = lab(t);
    const file = join(l.top, "s.jsonl");
    const script = `import os,pty,re,select,sys,time,base64,signal
pid,fd=pty.fork()
if pid==0: os.execv(sys.argv[1],sys.argv[1:])
import fcntl,termios,struct
fcntl.ioctl(fd,termios.TIOCSWINSZ,struct.pack("HHHH",40,120,0,0))
buf=b"";end=time.time()+100;sent=False;asked=time.time()+8
while time.time()<end:
    if select.select([fd],[],[],.2)[0]:
        try: d=os.read(fd,65536)
        except OSError: break
        if not d: break
        buf+=d
    m=re.search(rb"\\x1b\\]7577;[^\\x1b\\x07]*argv=([^:]*)",buf)
    if m:
        print("REPORT "+"|".join(base64.b64decode(x).decode() for x in m.group(1).split(b",")));break
else: print("NONE",re.sub(rb"[^ -~]+",b" ",buf[-1500:]).decode())
os.kill(pid,signal.SIGKILL)
`;
    const now = new Date().toISOString();
    const id = "01a2c0a6-ad42-7053-99f5-4a9cbf410ff3";
    writeFileSync(
      file,
      [
        { type: "session", version: 3, id, timestamp: now, cwd: l.project },
        {
          type: "message",
          id: "aaaaaaaa",
          parentId: null,
          timestamp: now,
          message: { role: "user", content: [{ type: "text", text: "hi" }], timestamp: 1 },
        },
      ]
        .map((x) => JSON.stringify(x) + "\n")
        .join(""),
    );
    const r = await start("/usr/bin/python3", ["-c", script, l.omp, "--resume", file], {
      cwd: l.project,
      env: { ...l.env, OSC7577_TOKEN: "testtoken-0123456789-abcdef" },
    });
    const words = r.out.match(/REPORT (.*)/)?.[1].split("|");
    assert.ok(words, r.out);
    assert.equal(words[0], join(l.home, ".local/bin/omp"));
  },
);

test("a command from outside the session is refused", { skip }, async (t) => {
  const l = lab(t);
  const child = spawn(
    join(l.base, "launch"),
    [
      "blood-agent",
      "chat",
      "--json",
      "--fleeting",
      "--engine",
      "local",
      "--model",
      "m",
      "--url",
      "http://127.0.0.1:9/v1",
      l.project,
    ],
    { env: l.env, stdio: ["pipe", "ignore", "ignore"] },
  );
  t.after(() => child.kill());
  const run = join(l.base, "run");
  let session;
  for (let i = 0; i < 100 && !session; i++) {
    session = spawnSync("/bin/ls", [run], { encoding: "utf8" }).stdout.trim().split("\n")[0];
    await new Promise((ok) => setTimeout(ok, 100));
  }
  assert.ok(session);
  await new Promise((ok) => setTimeout(ok, 1500));
  const outside = spawnSync(
    "/usr/bin/python3",
    [
      "-I",
      "-S",
      join(l.base, "shop.py"),
      "client",
      join(run, session),
      l.project,
      l.top,
      "write",
      "[]",
      "/bin/echo",
      "let-in",
    ],
    { encoding: "utf8" },
  );
  assert.doesNotMatch(outside.stdout, /let-in/);
  assert.notEqual(outside.status, 0);
  // Nor does a missing member file open the door.
  rmSync(join(run, session, "member"), { force: true });
  const later = spawnSync(
    "/usr/bin/python3",
    [
      "-I",
      "-S",
      join(l.base, "shop.py"),
      "client",
      join(run, session),
      l.project,
      l.top,
      "write",
      "[]",
      "/bin/echo",
      "let-in",
    ],
    { encoding: "utf8" },
  );
  assert.doesNotMatch(later.stdout, /let-in/);
});

test(
  "commands reach HTTPS through the relay, and nothing else",
  { skip, timeout: 240_000 },
  async (t) => {
    const l = lab(t);
    const curl = "curl -sS -m 15 -o /dev/null -w 'CODE%{http_code}' ";
    const commands = [
      curl + "https://example.com",
      curl + "http://example.com",
      curl + "https://qa.omp.sh",
      curl + "--noproxy '*' https://1.1.1.1",
      "nc -z -w 5 140.82.112.3 22; echo CODE$?",
      "cat ~/.ssh/key",
    ];
    mkdirSync(join(l.home, ".ssh"));
    writeFileSync(join(l.home, ".ssh/key"), "PRIVATE-KEY");
    const ask = async (network) => {
      const m = await model(
        t,
        commands.map((command) => ["bash", { command }]),
      );
      const r = await start(
        join(l.base, "launch"),
        [
          "blood-agent",
          "chat",
          "--approve",
          "never",
          "--network",
          network,
          "--engine",
          "local",
        ].concat(["--model", "m", "--url", m.url, "-p", "go"]),
        { cwd: l.project, env: l.env },
      );
      assert.equal(m.seen.length, commands.length, r.out.slice(-3000));
      return [...m.seen];
    };
    const open = await ask("all");
    assert.match(open[0], /CODE200/);
    assert.match(open[1], /CODE403/);
    for (const shut of open.slice(2, 4)) assert.match(shut, /CODE000/);
    assert.match(open[4], /CODE1/);
    assert.doesNotMatch(open[5], /PRIVATE-KEY/);
    for (const shut of (await ask("none")).slice(0, 4)) assert.match(shut, /CODE000/);
  },
);

test("without --network the setting decides, and only `all` opens the relay", { skip }, (t) => {
  const l = lab(t);
  const file = join(l.top, "c.json");
  const says = (option, text) => {
    writeFileSync(file, text);
    return execFileSync(
      "/usr/bin/python3",
      [
        "-c",
        "import sys,pathlib;sys.path.insert(0,sys.argv[1]);import shop;print(shop.relayed(sys.argv[2],pathlib.Path(sys.argv[3])))",
        l.base,
        option,
        file,
      ],
      { encoding: "utf8" },
    ).trim();
  };
  const all = '{"chat":{"network":"all"}}';
  assert.equal(says("", all), "True");
  assert.equal(says("none", all), "False");
  assert.equal(says("all", "{}"), "True");
  for (const shut of ["{}", "broken", "[]", '{"chat":{"network":"local"}}'])
    assert.equal(says("", shut), "False");
});
