// What the tests share: a stand-in for `gh`, one for `code-agent`, and a project.
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { createHmac } from "node:crypto";
import { once } from "node:events";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { homedir } from "node:os";
import { delimiter, join } from "node:path";
import { fileURLToPath } from "node:url";

const BIN = fileURLToPath(new URL("./issues", import.meta.url));
const CHECKOUT = process.env.CHECKOUT_BIN ?? join(import.meta.dirname, "../checkout/checkout");
const REAL_AGENT = process.env.AGENT_BIN ?? join(import.meta.dirname, "../agent/agent");

const GH = `
const fs = require("fs"), dir = process.env.FAKE, a = process.argv.slice(2);
const w = JSON.parse(fs.readFileSync(dir + "/world.json", "utf8"));
const arg = (n) => { const k = a.indexOf(n); return k < 0 ? "" : a[k + 1]; };
const file = arg("--body-file") || arg("--input");
fs.appendFileSync(dir + "/gh.jsonl", JSON.stringify({ a, text: file ? fs.readFileSync(file, "utf8") : "" }) + "\\n");
const say = (x) => console.log(typeof x === "string" ? x : JSON.stringify(x));
const fail = (t) => { console.error(t); process.exit(1); };
if (w.down) fail("no route to host");
const id = a.slice(0, 2).join(" ");
if (id === "repo view") say({ nameWithOwner: "o/r", url: "https://github.com/o/r", defaultBranchRef: { name: "main" } });
else if (id === "issue view") w.issues[a[2]] ? say(w.issues[a[2]]) : fail("no such issue");
else if (id === "pr view") say(w.pulls[a[2]]);
else if (id === "issue comment") say("https://github.com/o/r/issues/" + a[2] + "#issuecomment-900");
else if (id === "pr create") say("https://github.com/o/r/pull/50");
else if (id === "label list") say([{ name: "bug" }]);
else if (id === "run view" && a.includes("jobs")) say({ jobs: [{ name: "linux", conclusion: "failure", steps: [{ name: "Install", conclusion: "failure" }] }] });
else if (id === "run view") say("build: error: the lock file is old");
else if (a[0] === "api" && /reactions$|hooks$/.test(a[1])) say({ id: 1 });
else if (a[0] === "api" && a[1].includes("/git/ref/")) fail("Not Found");
else if (a[0] === "api" && a[1].includes("/git/")) say({ sha: a[1].split("/").pop() + "-1" });
else if (a[0] === "api" && a.includes("POST")) say({ html_url: "https://github.com/o/r/pull/" + a[1].split("/")[4] + "#pullrequestreview-1" });
else if (a[0] === "api") {
  const [path, q = ""] = a[1].split("?");
  const p = new URLSearchParams(q);
  let all = w.api[path] ?? [];
  if (Array.isArray(all)) {
    if (p.get("since")) all = all.filter((x) => x.updated_at >= p.get("since"));
    if (p.get("state") === "open") all = all.filter((x) => x.state === "open");
    const page = Number(p.get("page") ?? 1);
    all = all.slice((page - 1) * 100, page * 100);
  }
  say(all);
} else say("");
`;

const AGENT = `
const fs = require("fs"), cp = require("child_process"), dir = process.env.FAKE, a = process.argv.slice(2);
const arg = (n) => { const k = a.indexOf(n); return k < 0 ? "" : a[k + 1]; };
fs.appendFileSync(dir + "/agent.jsonl", JSON.stringify(a) + "\\n");
fs.appendFileSync(dir + "/env.jsonl", JSON.stringify({ a, env: process.env }) + "\\n");
const next = () => { const f = dir + "/answers.json", all = JSON.parse(fs.readFileSync(f, "utf8")), x = all.shift(); fs.writeFileSync(f, JSON.stringify(all)); return x; };
const desk = (n) => process.env.AGENT_STATE + "/" + n;
const keep = (n, d) => { fs.mkdirSync(desk(n), { recursive: true }); fs.writeFileSync(desk(n) + "/draft.json", JSON.stringify(d)); };
if (a[0] === "ask") { const x = next(); if (x === "native") { const set = JSON.parse(process.env.AGENT_SHOP_ENV); cp.spawnSync(set.RUSTC_WRAPPER, [], { env: { ...process.env, ...set } }); console.log(JSON.stringify(next())); } else if (x === "hang") { console.error("thinking hard"); setTimeout(() => {}, 60000); } else if (!x) { console.error("no money left"); process.exit(1); } else console.log(JSON.stringify(x)); }
else if (a[0] === "issue") {
  const x = next(), n = a[1] === "--resume" ? a[2] : "issue-" + a[1] + "-20261224-101500-7";
  if (x === "cut") { console.error("checkout: /work/" + n); return setTimeout(() => {}, 60000); }
  if (x !== "ok" && x !== "ask") { console.error("the check fails\\ndiscard: checkout rm " + n + " --force"); process.exit(1); }
  // Where a test says the run worked, and what it wants to have posted.
  const more = fs.existsSync(dir + "/offer.json") ? JSON.parse(fs.readFileSync(dir + "/offer.json", "utf8")) : {};
  keep(n, { repo: "o/r", posted: "", branch: x === "ok" ? "agent/issue-7" : "", ...more });
  fs.writeFileSync(desk(n) + "/log.jsonl", JSON.stringify({ at: "2026-12-24T10:15:00Z", tool: "write", input: { path: "a" } }) + "\\n");
  console.error("post:    code-agent post " + n + "   (shows it all and asks first)");
} else if (a[0] === "review") {
  const seen = cp.execFileSync("git", ["-C", a[1], "diff", arg("--base") + "...HEAD"], { encoding: "utf8" });
  fs.writeFileSync(dir + "/reviewed.diff", seen);
  const x = next(); console.log(JSON.stringify(x)); process.exit(x.correct ? 0 : 1);
} else if (a[0] === "run") {
  console.error("checkout: /work/fix-1\\ncheck passed: x\\napply:   checkout apply fix-1");
  fs.mkdirSync(desk("fix-1"), { recursive: true });
} else if (a[0] === "post") {
  process.stdout.write("the change\\nPost it? Type yes: ");
  const b = Buffer.alloc(100), said = b.toString("utf8", 0, fs.readSync(0, b)).trim();
  if (said !== "yes") process.exit(1);
  if (process.env.AGENT_AFTER_YES) cp.execFileSync("/bin/sh", ["-c", process.env.AGENT_AFTER_YES], { stdio: "inherit" });
  fs.writeFileSync(dir + "/author", cp.execFileSync("git", ["config", "user.email"], { encoding: "utf8" }));
  const d = JSON.parse(fs.readFileSync(desk(a[1]) + "/draft.json", "utf8"));
  keep(a[1], { ...d, posted: "https://github.com/o/r/pull/50" });
}
`;

const TERMINAL = `import os,pty,sys
pid,fd=pty.fork()
if pid==0: os.execvp(sys.argv[2],sys.argv[2:])
seen=b"";words=sys.argv[1].split(",");at=0
while True:
    try: d=os.read(fd,65536)
    except OSError: break
    if not d: break
    seen+=d
    if words and b"Type yes: " in seen[at:]:
        at=len(seen); os.write(fd,(words.pop(0)+"\\n").encode())
sys.stdout.buffer.write(seen)
sys.exit(os.waitstatus_to_exitcode(os.waitpid(pid,0)[1]))`;

const at = (seconds = 0) => new Date(Date.now() + seconds * 1000).toISOString().slice(0, 19) + "Z";
const issue = (number, title, body, more = {}) => ({
  number,
  title,
  body,
  url: `https://github.com/o/r/issues/${number}`,
  state: "OPEN",
  author: { login: "sam" },
  comments: [],
  labels: [],
  ...more,
});

function lab(t, set = {}) {
  const root = realpathSync(mkdtempSync(join(homedir(), ".issues-test-")));
  t.after(() => rmSync(root, { recursive: true, force: true, maxRetries: 5 }));
  const fake = join(root, "fake");
  const bin = join(root, "bin");
  const src = join(root, "src");
  for (const d of [fake, bin, src]) mkdirSync(d);
  const tool = (name, text) =>
    writeFileSync(join(bin, name), `#!${process.execPath}\n${text}`, { mode: 0o755 });
  tool("gh", GH);
  tool("code-agent", AGENT);
  // Posting runs outside src. Supply a test identity even in a clean CI home,
  // and let an explicit author override it through Git's normal precedence.
  const config = join(root, "gitconfig");
  writeFileSync(config, "[user]\n  name = Pat\n  email = pat@example.com\n");
  const env = {
    ...process.env,
    GIT_CONFIG_GLOBAL: config,
    FAKE: fake,
    PATH: `${bin}${delimiter}${process.env.PATH}`,
    ISSUES_HOME: join(root, "home"),
    AGENT_BIN: join(bin, "code-agent"),
    AGENT_STATE: join(root, "agent"),
    AGENT_CONFIG: join(root, "config"),
    CHECKOUT_BIN: CHECKOUT,
    CHECKOUTS_DIR: join(root, "work"),
    CHECKOUTS_STATE: join(root, "checkouts"),
  };
  const git = (...a) => execFileSync("git", a, { cwd: src, encoding: "utf8" }).trimEnd();
  const remote = join(root, "o/r.git");
  execFileSync("git", ["init", "-q", "--bare", remote]);
  git("init", "-q", "-b", "main");
  git("config", "user.name", "Pat");
  git("config", "user.email", "pat@example.com");
  git("remote", "add", "origin", remote);
  writeFileSync(join(src, "add.sh"), "one\ntwo\necho $(($1 - $2))\nfour\n");
  git("add", "add.sh");
  git("commit", "-qm", "one");
  git("push", "-q", "origin", "main");

  const run = (...a) => spawnSync(BIN, a, { env, encoding: "utf8", timeout: 120_000 });
  const ok = (...a) => {
    const r = run(...a);
    assert.equal(r.status, 0, r.stdout + r.stderr);
    return r.stdout;
  };
  const lines = (f) =>
    existsSync(join(fake, f))
      ? readFileSync(join(fake, f), "utf8")
          .trim()
          .split("\n")
          .map((x) => JSON.parse(x))
      : [];
  const l = {
    root,
    src,
    env,
    git,
    remote,
    run,
    ok,
    world: (w) =>
      writeFileSync(
        join(fake, "world.json"),
        JSON.stringify({ issues: {}, pulls: {}, api: {}, ...w }),
      ),
    answers: (...x) => writeFileSync(join(fake, "answers.json"), JSON.stringify(x)),
    bin,
    fake,
    gh: () => lines("gh.jsonl"),
    /** The variables each call of the stand-in `code-agent` had. */
    envs: () => lines("env.jsonl"),
    /** What was changed at GitHub. */
    sent: () =>
      lines("gh.jsonl").filter(
        ({ a }) => /^(comment|edit|close|create)$/.test(a[1]) || a.includes("POST"),
      ),
    agent: () => lines("agent.jsonl"),
    events: () => JSON.parse(ok("ls", "--all", "--json")),
    drafts: () => JSON.parse(ok("drafts", "--json")),
    /** Posts at a keyboard where someone types these words. */
    post: (id, words) => l.at(words, "post", id),
    at: (words, ...a) =>
      spawnSync("python3", ["-c", TERMINAL, words, BIN, ...a], {
        env,
        encoding: "utf8",
        timeout: 60_000,
      }),
    config: (f) => {
      const p = join(root, "home/config.json");
      const c = JSON.parse(readFileSync(p, "utf8"));
      f(c, c.repos[0]);
      writeFileSync(p, JSON.stringify(c));
    },
  };
  l.world({});
  l.answers();
  ok("watch", "o/r", "--dir", src, "--check", "true");
  l.config((c, r) => {
    c.port = 0;
    Object.assign(r, set);
  });
  return l;
}

const sorted = (cls, more = {}) => ({
  class: cls,
  reason: "It says so.",
  answer: "",
  labels: [],
  duplicate_of: 0,
  branch: "",
  ...more,
});

async function serve(t, l) {
  const child = spawn(BIN, ["serve"], { env: l.env, stdio: ["ignore", "pipe", "pipe"] });
  t.after(async () => {
    child.kill();
    if (child.exitCode === null) await once(child, "exit");
  });
  let err = "";
  child.stderr.on("data", (x) => (err += x));
  let out = "";
  while (!out.includes("/webhook")) {
    const [x] = await Promise.race([
      once(child.stdout, "data"),
      once(child, "exit").then(() => assert.fail(err)),
    ]);
    out += x;
  }
  const [, base, key] = /(http:\S+)\/#(\w+)/.exec(out);
  const secret = readFileSync(join(l.root, "home/secret"), "utf8").trim();
  const hook = async (kind, body, sign = secret, { delivery, path = "/webhook" } = {}) => {
    const text = JSON.stringify(body);
    const r = await fetch(base + path, {
      method: "POST",
      body: text,
      headers: {
        "x-github-event": kind,
        ...(delivery && { "x-github-delivery": delivery }),
        "x-hub-signature-256": `sha256=${createHmac("sha256", sign).update(text).digest("hex")}`,
      },
    });
    return { status: r.status, ...(await r.json()) };
  };
  const api = async (path, body, headers = { "x-key": key }) => {
    const r = await fetch(
      base + path,
      body ? { method: "POST", body: JSON.stringify(body), headers } : { headers },
    );
    return { status: r.status, body: await r.json() };
  };
  return { base, key, hook, api };
}

async function until(what, f) {
  const end = Date.now() + 30_000;
  while (Date.now() < end) {
    const x = await f();
    if (x) return x;
    await new Promise((r) => setTimeout(r, 100));
  }
  assert.fail(`never happened: ${what}`);
}

const opened = (number, more = {}) => ({
  action: "opened",
  repository: { full_name: "o/r", default_branch: "main" },
  issue: {
    number,
    html_url: "u",
    user: { login: "sam", type: "User" },
    author_association: "NONE",
    ...more,
  },
});
const commented = (id, number, body, who = {}, pull = false) => ({
  action: "created",
  repository: { full_name: "o/r" },
  issue: { number, ...(pull && { pull_request: {} }) },
  comment: {
    id,
    body,
    html_url: `c${id}`,
    author_association: "NONE",
    user: { login: "sam", type: "User" },
    ...who,
  },
});
const OWNER = { author_association: "OWNER", user: { login: "pat", type: "User" } };

/** A stand-in for a model server, which takes these steps one after the other. */
async function model(t, steps) {
  let n = 0;
  const keys = new Set();
  const server = createServer(async (req, res) => {
    for await (const _ of req);
    keys.add(req.headers.authorization);
    const step = steps[n++] ?? "Done.";
    const message =
      typeof step === "string"
        ? { content: step }
        : {
            content: null,
            tool_calls: [
              {
                id: `c${n}`,
                type: "function",
                function: { name: step[0], arguments: JSON.stringify(step[1]) },
              },
            ],
          };
    res.end(JSON.stringify({ choices: [{ message }] }));
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server.close());
  const url = `http://127.0.0.1:${server.address().port}/v1`;
  return { url, keys };
}

export {
  BIN,
  CHECKOUT,
  REAL_AGENT,
  at,
  issue,
  lab,
  sorted,
  serve,
  until,
  opened,
  commented,
  OWNER,
  model,
};
