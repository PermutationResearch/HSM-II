// omp's small commands: config, read, grep, worktree and mv.
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  renameSync,
  rmSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";
import "./keychain-bench.mjs";

const BIN = process.env.AGENT_BIN ?? resolve(import.meta.dirname, "agent");

function lab(t) {
  const root = realpathSync(mkdtempSync(join(homedir(), ".agent-start-")));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const src = join(root, "src");
  mkdirSync(src);
  const env = {
    ...process.env,
    AGENT_CONFIG: join(root, "config"),
    AGENT_STATE: join(root, "state"),
    // An Ollama of this computer is not part of the test.
    OLLAMA_HOST: "127.0.0.1:9",
  };
  const run = (args, more = {}) =>
    spawnSync(BIN, args, { cwd: src, encoding: "utf8", env: { ...env, ...more } });
  return { root, src, run, env };
}

test("config takes omp's actions", (t) => {
  const l = lab(t);
  assert.equal(l.run(["config", "set", "chat.model", "m1"]).status, 0);
  assert.equal(l.run(["config", "get", "chat.model"]).stdout, "m1\n");
  assert.deepEqual(JSON.parse(l.run(["config", "get", "chat.model", "--json"]).stdout), {
    key: "chat.model",
    value: "m1",
    source: "file",
  });
  assert.equal(l.run(["config", "list"]).stdout, "chat.model = m1\n");
  assert.equal(l.run(["config", "path"]).stdout, `${join(l.root, "config", "config.json")}\n`);
  mkdirSync(join(l.src, ".agent"));
  writeFileSync(join(l.src, ".agent/config.json"), '{"think":"high"}');
  assert.equal(l.run(["config", "list", "--scope", "project"]).stdout, "think = high\n");
  assert.equal(l.run(["config", "reset", "chat.model"]).status, 0);
  assert.equal(l.run(["config", "get", "chat.model"]).stdout, "(not set)\n");
  assert.equal(l.run(["config", "set", "chat.model"]).status, 2);
});

test("config get says what holds and where it comes from", (t) => {
  const l = lab(t);
  const get = (key, env) => JSON.parse(l.run(["config", "get", key, "--json"], env).stdout);
  const is = (key, value, source, env) =>
    assert.deepEqual(get(key, env), { key, value, source }, key);
  is("retry.maxRetries", 10, "default");
  is("images.urls.ttlHours", 72, "default");
  is("mcp.idleStopMinutes", 5, "default");
  is("exa.searchDelayMs", 1000, "default");
  is("display.smoothStreaming", true, "default");
  is("compaction.autoContinue", false, "default");
  is("dev.autoqa", false, "default");
  assert.equal(l.run(["config", "get", "todo.reminders"]).stdout, "false\n");
  l.run(["config", "set", "retry.maxRetries", "3"]);
  is("retry.maxRetries", 3, "file");
  l.run(["config", "set", "images.urls.ttlHours", "1"]);
  is("images.urls.ttlHours", 1, "file");
  const over = { AGENT_OVERLAY: '{"retry":{"max_retries":7}}' };
  is("retry.maxRetries", 7, "environment", over);
  is("searxng.endpoint", "http://s", "environment", { SEARXNG_ENDPOINT: "http://s" });
  l.run(["config", "set", "defaults.set", "omp"]);
  is("todo.reminders", true, "default");
  is("providers.cacheWarming", "idle", "default");
  is("memory.backend", "off", "default");
  is("stt.enabled", false, "default");
  is("retry.maxRetries", 3, "file");
});

test("config get shows no key, token or password", (t) => {
  const l = lab(t);
  l.run(["config", "set", "searxng.token", "not-a-real-token"]);
  for (const args of [
    ["searxng.token"],
    ["searxng.token", "--json"],
    ["searxng.basicPassword", "--json"],
  ]) {
    const r = l.run(["config", "get", ...args], { SEARXNG_BASIC_PASSWORD: "not-a-real-word" });
    assert.match(r.stdout, /\*{8}/, args.join(" "));
    assert.doesNotMatch(r.stdout + r.stderr, /not-a-real/);
  }
  assert.equal(l.run(["config", "list"]).stdout, "searxng.token = ********\n");
  assert.doesNotMatch(l.run(["config", "list", "--json"]).stdout, /not-a-real/);
});

test("config set refuses what omp refuses, and takes omp's names", (t) => {
  const l = lab(t);
  const set = (...a) => l.run(["config", "set", ...a]);
  for (const [key, value, why] of [
    ["nonsense.key", "1", /Unknown setting: nonsense\.key/],
    ["nonsense", "1", /Unknown setting: nonsense/],
    ["advisor.enabled", "maybe", /Invalid boolean value: maybe/],
    ["retry.maxRetries", "abc", /Invalid number: abc/],
    ["enabledModels", "m1", /Invalid array JSON/],
    ["modelRoles", "[1]", /Invalid record JSON/],
    ["tier.openai", "fast", /Invalid value: fast\. Valid values: none, auto/],
  ]) {
    const out = set(key, value);
    assert.equal(out.status, 2, `${key} ${value}: ${out.stdout}${out.stderr}`);
    assert.match(out.stderr, why);
  }
  const get = (key) => l.run(["config", "get", key]).stdout;
  assert.equal(set("advisor.enabled", "yes").status, 0);
  assert.equal(get("advisor.enabled"), "true\n");
  const taken = set("mnemopi.scoping", "per-project-tagged");
  assert.equal(taken.status, 0, taken.stderr);
  assert.match(taken.stderr, /omp's mnemopi\.scoping is bank\.scope here/);
  assert.equal(get("bank.scope"), "per-project-tagged\n");
  assert.deepEqual(JSON.parse(l.run(["config", "get", "mnemopi.scoping", "--json"]).stdout), {
    key: "mnemopi.scoping",
    value: "per-project-tagged",
    source: "file",
  });
  assert.equal(set("providers.mine.url", "http://127.0.0.1:1").status, 0);
});

test("a slip after a known group is refused, and the nearest name is said", (t) => {
  const l = lab(t);
  const run = (...a) => l.run(["config", ...a]);
  for (const [key, near] of [
    ["retry.nonsense", undefined],
    ["retry.maxRetrie", "retry.maxRetries"],
    ["maxRetries", "retry.maxRetries"],
    ["advisor.enabeld", "advisor.enabled"],
    ["providers.openaiWebsocket", "providers.openaiWebsockets"],
  ]) {
    for (const out of [run("set", key, "1"), run("get", key), run("reset", key)]) {
      assert.equal(out.status, 2, `${key}: ${out.stdout}${out.stderr}`);
      assert.match(out.stderr, /Unknown setting: /u);
      if (near) assert.ok(out.stderr.includes(`did you mean ${near}?`), out.stderr);
    }
  }
  assert.equal(run("set", "retry", '{"nonsense":1}').status, 2);
  assert.equal(run("set", "retry", '{"maxRetries":1}').status, 0);
  for (const [key, value] of [
    ["modelRoles.mine", "m1"],
    ["modelTags.mine", '{"name":"M"}'],
    ["models.fast", "a/b"],
    ["providers.anthropic.headers.x", "y"],
    ["providers.work", '{"url":"http://127.0.0.1:1"}'],
    ["retry.fallback_chains.default", '["a/b"]'],
    ["retry.fallbackChains.default", '["a/b"]'],
    ["chat.thinking_budgets.high", "9"],
    ["chat.thinkingBudgets.high", "9"],
    ["task.agentModelOverrides.task", "a/b"],
    ["mcp.notifications", "true"],
  ])
    assert.equal(run("set", key, value).status, 0, key);
});

test("a settings file with a name nothing reads still loads, with a warning once", (t) => {
  const l = lab(t);
  mkdirSync(join(l.root, "config"), { recursive: true });
  const path = join(l.root, "config", "config.json");
  writeFileSync(path, '{"retry":{"maxRetrie":3},"theme":{"dark":"x"},"chat":{"model":"m1"}}');
  const out = l.run(["config", "get", "chat.model"]);
  assert.equal(out.status, 0, out.stderr);
  assert.equal(out.stdout, "m1\n");
  assert.equal(out.stderr.match(/Unknown setting/gu).length, 1, out.stderr);
  assert.match(out.stderr, /retry\.maxRetrie \(did you mean retry\.maxRetries\?\)/u);
  // It can be read and taken out, and then nothing is said.
  assert.equal(l.run(["config", "get", "retry.maxRetrie"]).stdout, "3\n");
  assert.equal(l.run(["config", "reset", "retry.maxRetrie"]).status, 0);
  assert.equal(l.run(["config", "get", "chat.model"]).stderr, "");
});

test("read shows a file as the model would, with lines", (t) => {
  const l = lab(t);
  writeFileSync(join(l.src, "a.txt"), "one\ntwo\nthree\n");
  const out = l.run(["read", "a.txt:2-2"]);
  assert.equal(out.status, 0, out.stderr);
  // One range comes with a line before it and three after, as omp gives it.
  assert.equal(out.stdout, "1\tone\n2\ttwo\n3\tthree\n\n");
  assert.equal(l.run(["read", "a.txt:raw:2-2"]).stdout.trim(), "two");
});

test("grep searches a folder, a file and ignored files when asked", (t) => {
  const l = lab(t);
  execFileSync("git", ["init", "-q"], { cwd: l.src });
  writeFileSync(join(l.src, ".gitignore"), "hid.txt\n");
  writeFileSync(join(l.src, "a.js"), "x\nneedle 1\nneedle 2\n");
  writeFileSync(join(l.src, "b.txt"), "needle 3\n");
  writeFileSync(join(l.src, "hid.txt"), "needle 4\n");
  assert.equal(l.run(["grep", "needle"]).stdout.split("\n").length, 4);
  assert.equal(l.run(["grep", "needle", ".", "-g", "*.js", "-f"]).stdout, "a.js\n");
  assert.equal(l.run(["grep", "needle", "a.js", "-c"]).stdout, "a.js:2\n");
  assert.equal(l.run(["grep", "needle", "-l", "1"]).stdout, "a.js:2:needle 1\n");
  assert.match(l.run(["grep", "needle", "--no-gitignore"]).stdout, /hid\.txt:1:needle 4/);
  assert.equal(
    l.run(["grep", "needle 2", "a.js", "-C", "1"]).stdout,
    "a.js-2-needle 1\na.js:3:needle 2\n",
  );
  assert.equal(l.run(["grep", "nothing"]).status, 1);
});

test("worktree adds through Git, and lists and clears our copies", (t) => {
  const l = lab(t);
  const git = (...a) => execFileSync("git", a, { cwd: l.src, stdio: "pipe" });
  git("init", "-q");
  git("-c", "user.name=a", "-c", "user.email=a@b", "commit", "-q", "--allow-empty", "-m", "x");
  const added = l.run(["worktree", "add", join(l.root, "w"), "-b", "side", "-q"]);
  assert.equal(added.status, 0, added.stderr);
  assert.ok(existsSync(join(l.root, "w", ".git")));
  const stand = join(l.root, "checkout.sh");
  writeFileSync(stand, `#!/bin/sh\necho "$@" >> ${join(l.root, "asked")}\n`);
  chmodSync(stand, 0o755);
  for (const a of [["list"], ["clear", "-n"], ["clear", "--all", "-j"]])
    assert.equal(l.run(["worktree", ...a], { CHECKOUT_BIN: stand }).status, 0);
  assert.equal(
    readFileSync(join(l.root, "asked"), "utf8"),
    "ls\nprune --dry-run\n--json prune --force\n",
  );
});

test("session takes omp's words for our sessions", (t) => {
  const l = lab(t);
  for (const a of [["share", "chat-none"], ["anonymize"], ["play", "x.cast"]])
    assert.doesNotMatch(l.run(a).stderr, /unexpected|unrecognized|Usage/, a[0]);
  const hello = { jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: 1 } };
  const acp = spawnSync(BIN, ["acp"], {
    cwd: l.src,
    encoding: "utf8",
    input: `${JSON.stringify(hello)}\n`,
    env: {
      ...process.env,
      AGENT_CONFIG: join(l.root, "config"),
      AGENT_STATE: join(l.root, "state"),
    },
    timeout: 20_000,
  });
  assert.match(acp.stdout, /"protocolVersion":1/, acp.stderr);
  const out = l.run(["session", "pack", "chat-none"]);
  assert.equal(out.status, 2);
  assert.match(out.stderr, /chat-none/);
});

test("models takes omp's actions and answers in JSON", (t) => {
  const l = lab(t);
  mkdirSync(join(l.root, "config"));
  writeFileSync(join(l.root, "config/config.json"), '{"models":{"quick":"ollama/q1"}}');
  assert.match(l.run(["models", "quick"]).stdout, /^quick = ollama\/q1\n/);
  assert.equal(l.run(["models", "find"]).status, 2);
  assert.match(l.run(["models", "nowhere", "x"]).stderr, /no provider nowhere/);
  assert.equal(l.run(["models", "ollama", "--json"]).stdout, "[]\n");
});

test("mv moves a folder and the chats that belong to it", (t) => {
  const l = lab(t);
  const desk = join(l.root, "state", "chat-1");
  const old = join(l.root, "old");
  mkdirSync(join(old, "in"), { recursive: true });
  mkdirSync(desk, { recursive: true });
  const kept = { root: join(old, "in"), network: "None", engine: "Local", model: "m", url: "" };
  writeFileSync(join(desk, "chat.json"), JSON.stringify(kept));
  const out = l.run(["mv", old, join(l.root, "new")]);
  assert.equal(out.status, 0, out.stderr);
  assert.match(out.stdout, /^1 chats belong/);
  assert.ok(existsSync(join(l.root, "new", "in")));
  assert.equal(
    JSON.parse(readFileSync(join(desk, "chat.json"), "utf8")).root,
    join(l.root, "new", "in"),
  );
  assert.equal(l.run(["mv", join(l.root, "new"), l.src]).status, 2);
  renameSync(join(l.root, "new"), join(l.root, "third"));
  const after = l.run(["mv", join(l.root, "new"), join(l.root, "third"), "--virtual"]);
  assert.match(after.stdout, /^1 chats belong/, after.stderr);
});

test("gc puts cold chats away, strips and marks, and deletes no chat", (t) => {
  const l = lab(t);
  const state = join(l.root, "state");
  const long_ago = new Date(Date.now() - 90 * 86_400_000);
  const chat = (name, more = {}) => {
    const desk = join(state, name);
    mkdirSync(desk, { recursive: true });
    const kept = { root: l.src, network: "None", engine: "Local", model: "m", url: "", ...more };
    writeFileSync(join(desk, "chat.json"), JSON.stringify(kept));
    writeFileSync(
      join(desk, "talk.jsonl"),
      '{"role":"assistant","content":"hi","reasoning_content":"SECRET"}\n',
    );
    for (const f of ["chat.json", "talk.jsonl", "."]) utimesSync(join(desk, f), long_ago, long_ago);
    return desk;
  };
  const cold = chat("chat-cold");
  chat("chat-pinned", { pinned: true });
  const few = ["--retain-newest-global=0", "--retain-newest-per-cwd=0"];
  const dry = l.run(["gc", ...few]);
  assert.equal(dry.status, 0, dry.stderr);
  assert.match(dry.stdout, /archive {2}chat-cold/);
  assert.doesNotMatch(dry.stdout, /chat-pinned/);
  assert.ok(existsSync(cold));
  assert.doesNotMatch(l.run(["gc"]).stdout, /chat-cold/, "the newest are kept");
  const stripped = l.run(["gc", "--strip", "--apply", "--json"]);
  assert.ok(
    JSON.parse(stripped.stdout).actions.some((a) => a.phase === "strip"),
    stripped.stderr,
  );
  assert.doesNotMatch(readFileSync(join(cold, "talk.jsonl"), "utf8"), /SECRET/);
  utimesSync(join(cold, "talk.jsonl"), long_ago, long_ago);
  for (const f of ["chat.json", "."]) utimesSync(join(cold, f), long_ago, long_ago);
  assert.equal(l.run(["gc", "--apply", ...few]).status, 0);
  assert.ok(!existsSync(cold) && existsSync(join(state, "archive/chat-cold/talk.jsonl")));
  l.run(["sessions", "clean", "--days", "1", "--yes"]);
  assert.ok(existsSync(join(state, "archive/chat-cold")), "clean leaves what was put away");
  const shown = l.run(["sessions", "show", "chat-cold"]);
  assert.equal(shown.status, 0, shown.stderr);
  assert.ok(existsSync(cold), "naming it brings it back");
});

test("gc takes its phases and ages from the gc settings", (t) => {
  const l = lab(t);
  const desk = join(l.root, "state/chat-old");
  mkdirSync(desk, { recursive: true });
  writeFileSync(join(desk, "chat.json"), JSON.stringify({ root: l.src }));
  const gc = (settings) => {
    mkdirSync(join(l.root, "config"), { recursive: true });
    writeFileSync(join(l.root, "config/config.json"), JSON.stringify({ gc: settings }));
    return l.run(["gc"]).stdout;
  };
  const all = { retainNewestGlobal: 0, retainNewestPerCwd: 0, coldArchiveAfterDays: 0 };
  assert.match(gc(all), /archive {2}chat-old/);
  assert.doesNotMatch(gc({ ...all, archive: false }), /chat-old/);
  assert.doesNotMatch(gc({ ...all, coldArchiveAfterDays: 5 }), /chat-old/);
  writeFileSync(join(desk, "talk.jsonl"), '{"role":"assistant","content":"a","reasoning":"b"}\n');
  const off = { archive: false };
  assert.doesNotMatch(gc(off), /strip/);
  assert.match(gc({ ...off, strip: true, stripAfterDays: 0 }), /strip {2,}chat-old/);
  assert.doesNotMatch(gc({ ...off, strip: true, stripAfterDays: 5 }), /strip/);
  const tenDays = Date.now() / 1000 - 10 * 86400;
  for (const name of [".try-1", ".try-2"]) {
    mkdirSync(join(l.root, "config", name), { recursive: true });
    utimesSync(join(l.root, "config", name), tenDays, tenDays);
  }
  const stale = (more) =>
    gc({ ...off, stale: true, staleRetainDays: 5, staleRetainNewest: 0, ...more });
  assert.match(stale({}), /\.try-1[^]*\.try-2/);
  assert.doesNotMatch(stale({ staleRetainNewest: 1 }), /\.try-2/);
  assert.doesNotMatch(stale({ staleRetainDays: 20 }), /\.try-/);
});

test("agents lists the kinds and unpacks them where asked", (t) => {
  const l = lab(t);
  assert.ok(l.run(["agents"]).stdout.length > 0);
  const first = JSON.parse(l.run(["agents", "unpack", "--project", "--json"]).stdout);
  assert.equal(first.target, join(l.src, ".agent/agents"));
  assert.ok(first.written.length > 0 && first.skipped.length === 0);
  const again = JSON.parse(l.run(["agents", "unpack", "--project", "--json"]).stdout);
  assert.equal(again.written.length, 0);
  const forced = l.run(["agents", "unpack", "--dir", join(l.root, "k"), "-f"]);
  assert.match(forced.stdout, /^wrote .*\/k\//);
});

test("bash, sh and zsh run with their own arguments and exit codes", (t) => {
  const l = lab(t);
  const out = l.run(["bash", "-c", 'echo "$0 $1"; exit 3', "name", "--flag"]);
  assert.equal(out.stdout, "name --flag\n", out.stderr);
  assert.equal(out.status, 3);
  assert.equal(l.run(["sh", "-c", "echo hi"]).stdout, "hi\n");
});

test("ttsr lists, tests and scans the watched rules", (t) => {
  const l = lab(t);
  execFileSync("git", ["init", "-q"], { cwd: l.src });
  const rule = join(l.root, "r.md");
  writeFileSync(rule, "---\ncondition: unwrap\\(\\)\n---\nDo not unwrap.\n");
  writeFileSync(join(l.src, "a.rs"), "let x = 1;\nlet y = z.unwrap();\n");
  assert.match(l.run(["ttsr", "list", "-r", rule]).stdout, /unwrap.*Do not unwrap/);
  const hit = JSON.parse(l.run(["ttsr", "test", "a.unwrap()", "-r", rule, "--json"]).stdout);
  assert.equal(hit.triggered.length, 1);
  assert.equal(l.run(["ttsr", "test", "fine", "-r", rule]).stdout, "");
  assert.match(l.run(["ttsr", "test", "--file", "a.rs", "-r", rule]).stdout, /^hit/);
  assert.equal(l.run(["ttsr", "scan", "-r", rule]).stdout, "a.rs:2: unwrap\\(\\)\n");
});

test("render prints a session's transcript", (t) => {
  const l = lab(t);
  assert.match(l.run(["render", "chat-none"]).stderr, /chat-none/);
  assert.equal(l.run(["render", "--plain"]).status, 2);
});

test("update --check says how far behind the source is", (t) => {
  const l = lab(t);
  const git = (cwd, ...a) =>
    execFileSync("git", ["-c", "user.name=a", "-c", "user.email=a@b", ...a], {
      cwd,
      stdio: "pipe",
    });
  const from = join(l.root, "from");
  mkdirSync(from);
  git(from, "init", "-q");
  writeFileSync(join(from, "package.blood"), "x");
  git(from, "add", "package.blood");
  git(from, "commit", "-qm", "one");
  git(l.root, "clone", "-q", from, "clone");
  const at = join(l.root, "clone");
  assert.equal(l.run(["update", at, "--check"]).stdout, "up to date\n");
  git(from, "commit", "-qm", "two", "--allow-empty");
  assert.match(l.run(["update", at, "-c"]).stdout, /^1 new commits/);
});

test("omp's short and other names for shell, stats and share", (t) => {
  const l = lab(t);
  mkdirSync(join(l.src, "in"));
  assert.match(l.run(["shell", "-C", "in", "--run", "pwd"]).stdout, /\/in\r?\n$/);
  assert.equal(l.run(["stats", "--summary"]).status, 0);
  assert.match(l.run(["share", "chat-none", "--gist"]).stderr, /chat-none|terminal/);
});

test("clip keeps the file here unless a server is set and someone says yes", async (t) => {
  const l = lab(t);
  const file = join(l.root, "rec");
  writeFileSync(file, "hello from the recording\n");
  assert.match(l.run(["clip", file]).stdout, /rec\nit was not uploaded/);
  const no = l.run(["clip", file, "--server", "https://clips.example"]);
  assert.match(no.stderr, /needs a person/);
  assert.match(l.run(["clip"]).stderr, /nothing is recorded/);
});

test("clip uploads to our relay after yes", async (t) => {
  const l = lab(t);
  const port = 20000 + Math.floor(Math.random() * 20000);
  const relay = spawn(BIN, ["relay", "--bind", `127.0.0.1:${port}`], {
    env: l.env,
    stdio: "ignore",
  });
  t.after(() => relay.kill());
  const url = `http://127.0.0.1:${port}`;
  for (let i = 0; i < 100 && !(await fetch(`${url}/healthz`).catch(() => null)); i++)
    await new Promise((r) => setTimeout(r, 50));
  const file = join(l.root, "rec");
  writeFileSync(file, "hello from the recording\n");
  // Through a pipe of the shell: a Mac's `script` takes no socket, as Node gives.
  const words = [BIN, "clip", file, "--server", url, "-t", "Demo"].join(" ");
  const line =
    process.platform === "darwin" ? `-q /dev/null ${words}` : `-qec '${words}' /dev/null`;
  const out = execFileSync("/bin/sh", ["-c", `(sleep 2; echo yes) | script ${line}`], {
    env: l.env,
    encoding: "utf8",
  });
  const at = out.match(/http:\/\/127\.0\.0\.1:\d+\/clips\/[0-9a-f]{32}/)[0];
  assert.equal(await (await fetch(at)).text(), "Demo\nhello from the recording\n");
  const bare = await fetch(`${url}/clips`, { method: "POST", body: "x" });
  assert.equal(bare.status, 401);
});

test("dry-balance shows how chats spread over a provider's keys", (t) => {
  const l = lab(t);
  const env = { AGENT_API_KEY: "sk-one" };
  const r = l.run(["dry-balance", "stand/m", "--json", "--count", "10"], env);
  assert.equal(r.status, 0, r.stderr);
  assert.doesNotMatch(r.stdout, /sk-one/);
  const got = JSON.parse(r.stdout);
  assert.equal(
    got.accounts.reduce((n, a) => n + a.sessions, 0),
    10,
  );
});

test("dry-balance spreads chats over the stored accounts", (t) => {
  const l = lab(t);
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(
    join(l.root, "config/config.json"),
    JSON.stringify({ providers: { loc: { url: "http://127.0.0.1:9/v1", accounts: ["a", "b"] } } }),
  );
  const env = { HOME: l.root };
  for (const name of ["a", "b"]) {
    const added = spawnSync(BIN, ["key", "add", "loc", name], {
      cwd: l.src,
      env: { ...l.env, ...env },
      input: `sk-${name}\n`,
      encoding: "utf8",
    });
    assert.equal(added.status, 0, added.stderr);
  }
  const got = JSON.parse(l.run(["dry-balance", "loc/m", "--json"], env).stdout);
  assert.deepEqual(
    got.accounts.map((a) => a.account),
    ["a", "b"],
  );
  assert.ok(
    got.accounts.every((a) => a.sessions > 20),
    JSON.stringify(got),
  );
});

test("config lays --config files over what is kept, and makes the XDG folders", (t) => {
  const l = lab(t);
  l.run(["config", "set", "chat.model", "m1"]);
  l.run(["config", "set", "chat.think", "low"]);
  writeFileSync(join(l.src, "over.yml"), "# mine\nchat:\n  model: m2\ntui.maxFps: 9\n");
  const over = ["--config", "over.yml"];
  assert.equal(l.run(["config", "get", "chat.model", ...over]).stdout, "m2\n");
  assert.equal(l.run(["config", "get", "chat.think", ...over]).stdout, "low\n");
  assert.deepEqual(JSON.parse(l.run(["config", "list", "--json", ...over]).stdout), {
    "chat.model": "m2",
    "chat.think": "low",
    "tui.maxFps": 9,
  });
  assert.equal(l.run(["config", "get", "chat.model"]).stdout, "m1\n");
  assert.equal(l.run(["config", "set", "chat.model", "m3", ...over]).status, 2);
  const xdg = join(l.root, "xdg");
  const made = l.run(["config", "init-xdg"], {
    XDG_DATA_HOME: join(xdg, "data"),
    XDG_STATE_HOME: join(xdg, "state"),
    XDG_CACHE_HOME: join(xdg, "cache"),
  });
  assert.equal(made.status, 0, made.stderr);
  for (const kind of ["data", "state", "cache"]) assert.ok(existsSync(join(xdg, kind, "agent")));
});
