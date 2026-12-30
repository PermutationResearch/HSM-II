// omp's words for a few commands and flags.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, PTY, lab } from "./chat-bench.mjs";

const run = (l, ...words) =>
  spawnSync(BIN, words, { env: l.env, cwd: l.src, encoding: "utf8", input: "" });

/** How often the working line was drawn while one answer took two seconds. */
async function frames(t, ...flags) {
  const slow = () => new Promise((done) => setTimeout(done, 2000));
  const l = await lab(t, [{ say: "DONE-NOW", meanwhile: slow }]);
  const keys = JSON.stringify([
    ["/help", "hi\r"],
    ["DONE-NOW", "/quit\r"],
  ]);
  const words = ["chat", l.src, "--model", "m", "--url", l.url, ...flags];
  const child = spawn("python3", ["-c", PTY, keys, BIN, ...words], {
    env: { ...l.env, TERM: "xterm-256color" },
  });
  t.after(() => child.kill());
  let out = "";
  child.stdout.setEncoding("utf8").on("data", (d) => (out += d));
  await new Promise((done) => child.on("close", done));
  assert.match(out, /DONE-NOW/);
  return out.split("\r\u001b[2K").length - 1;
}

test("--spinner-interval and --max-fps set how often the working line is drawn", async (t) => {
  const usual = await frames(t);
  const still = await frames(t, "--spinner-interval", "0");
  const slow = await frames(t, "--max-fps", "2");
  assert.ok(usual > 12, `usual ${usual}`);
  assert.ok(still < usual / 3, `still ${still} of ${usual}`);
  assert.ok(slow < usual / 2, `slow ${slow} of ${usual}`);
});

test("--alias writes a shortcut for a profile into the shell's start file", async (t) => {
  const l = await lab(t);
  l.env.HOME = join(l.root, "home");
  l.env.SHELL = "/bin/zsh";
  mkdirSync(l.env.HOME);
  writeFileSync(join(l.env.HOME, ".zshrc"), "# mine\n");
  const r = run(l, "--alias", "work", "--profile=deep");
  assert.equal(r.status, 0, r.stderr);
  const rc = readFileSync(join(l.env.HOME, ".zshrc"), "utf8");
  assert.match(rc, /^# mine\n/);
  assert.match(rc, /\nalias work='"[^"]*agent" chat --profile=deep'\n/);
  assert.notEqual(run(l, "--alias", "work", "--profile", "deep").status, 0);
  assert.notEqual(run(l, "--alias", "a b", "--profile", "deep").status, 0);
  assert.notEqual(run(l, "--alias", "other").status, 0);
});

test("anonymize -o writes into the folder named", async (t) => {
  const l = await lab(t, [{ say: "ok" }]);
  await l.pipe("hi\n");
  const out = join(l.root, "shared");
  const r = run(l, "anonymize", "-o", out);
  assert.equal(r.status, 0, r.stderr);
  const [file] = readdirSync(out);
  assert.match(file, /\.json$/);
  assert.ok(existsSync(join(out, file)));
});

test("update --canary and --stable choose the channel and keep it", async (t) => {
  const l = await lab(t);
  const empty = join(l.root, "empty");
  mkdirSync(empty);
  const config = () =>
    JSON.parse(readFileSync(join(l.env.AGENT_CONFIG, "config.json"), "utf8")).update.channel;
  run(l, "update", empty, "--canary", "-c");
  assert.equal(config(), "canary");
  run(l, "update", empty, "--stable", "-c");
  assert.equal(config(), "stable");
});

test("ps takes omp's short flags", async (t) => {
  const l = await lab(t);
  for (const words of [
    ["ps", "-a", "-j"],
    ["ps", "list", "-j"],
  ]) {
    const r = run(l, ...words);
    assert.equal(r.status, 0, r.stderr);
  }
  const r = run(l, "ps", "logs", "nothing", "-f", "-n", "5");
  assert.doesNotMatch(r.stderr, /unexpected|Usage/);
});

test("--plan-yolo plans with the files locked and hands the plan to another model", async (t) => {
  const l = await lab(t, [{ say: "the plan" }, { say: "done" }]);
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  writeFileSync(
    join(l.env.AGENT_CONFIG, "config.json"),
    JSON.stringify({ providers: { stand: { url: l.url } } }),
  );
  const words = ["-p", "add the flag", "--plan-yolo", "--plan-yolo-into", "stand/fast"];
  const child = spawn(BIN, ["chat", l.src, "--model", "stand/big", ...words], { env: l.env });
  child.stdin.end();
  let out = "";
  for (const x of [child.stdout, child.stderr]) x.setEncoding("utf8").on("data", (d) => (out += d));
  await new Promise((done) => child.on("close", done));
  assert.deepEqual(
    l.asked.map((x) => x.body.model),
    ["big", "fast"],
    out,
  );
  assert.match(l.asked[1].body.messages.at(-1).content, /Go ahead with the plan/);
});

test("--output-schema-mode: strict ends with 4, permissive takes what does not fit", async (t) => {
  const wrong = { say: '{"n":"two"}' };
  const l = await lab(t, [wrong, wrong, wrong, wrong, wrong, wrong]);
  const schema = JSON.stringify({ type: "object", properties: { n: { type: "number" } } });
  const ask = async (...more) => {
    const words = ["ask", "how many?", "--engine", "local", "--model", "m", "--url", l.url];
    words.push("--output-schema", schema);
    const child = spawn(BIN, [...words, ...more], { cwd: l.src, env: l.env });
    child.stdin.end();
    let out = "";
    let err = "";
    child.stdout.setEncoding("utf8").on("data", (d) => (out += d));
    child.stderr.setEncoding("utf8").on("data", (d) => (err += d));
    const code = await new Promise((done) => child.on("close", done));
    return { code, out, err };
  };
  const strict = await ask();
  assert.equal(strict.code, 4, strict.err);
  const taken = await ask("--output-schema-mode", "permissive");
  assert.equal(taken.code, 0, taken.err);
  assert.equal(taken.out.trim(), '{"n":"two"}');
  assert.match(taken.err, /does not fit the schema/);
});

test("--wait-async waits for a job in a piped run; shell --no-snapshot reads no start file", async (t) => {
  const steps = [
    { calls: [["bash", { command: "sleep 1; echo built", background: true }]] },
    { say: "started" },
    { say: "it is built" },
  ];
  const l = await lab(t, steps);
  await new Promise((done) => {
    const words = [
      "chat",
      l.src,
      "--model",
      "m",
      "--url",
      l.url,
      "--wait-async",
      "--approve",
      "never",
    ];
    const child = spawn(BIN, words, { env: l.env });
    child.stdin.end("go\n");
    child.on("close", done);
  });
  assert.equal(l.asked.length, 3);
  // Inside the folder, which the shell may read.
  l.env.HOME = l.src;
  writeFileSync(join(l.env.HOME, ".bashrc"), "echo FROM-BASHRC\n");
  const shell = (...more) => {
    const keys = JSON.stringify([["$ ", "exit\r"]]);
    const words = ["-c", PTY, keys, BIN, "shell", l.src, ...more];
    return spawnSync("python3", words, { env: l.env, encoding: "utf8" }).stdout;
  };
  assert.match(shell(), /FROM-BASHRC/);
  assert.doesNotMatch(shell("--no-snapshot"), /FROM-BASHRC/);
  const r = run(l, "stream", "--help");
  assert.match(r.stdout, /no-tui/);
});

test("plugin list --json, and -l for the project's own", async (t) => {
  const l = await lab(t);
  const from = join(l.root, "mine");
  mkdirSync(join(from, "commands"), { recursive: true });
  writeFileSync(join(from, "commands", "hello.md"), "say hello\n");
  writeFileSync(join(from, "package.json"), '{"name":"mine","version":"1.0.0"}');
  const added = run(l, "plugin", "link", from, "-l", "--dir", l.src);
  assert.equal(added.status, 0, added.stderr);
  const r = run(l, "plugin", "list", "--json", "--dir", l.src);
  assert.equal(r.status, 0, r.stderr);
  const [one] = JSON.parse(r.stdout);
  assert.equal(one.name, "mine");
  assert.equal(one.project, true);
});

test("usage --history and usage clients read what this computer recorded", async (t) => {
  const l = await lab(t, [{ say: "ok" }]);
  await l.pipe("hi\n");
  const rows = run(l, "usage", "--history", "--json");
  assert.equal(rows.status, 0, rows.stderr);
  assert.deepEqual(JSON.parse(rows.stdout), []);
  const clients = run(l, "usage", "clients");
  assert.equal(clients.status, 0, clients.stderr);
  JSON.parse(clients.stdout);
});

test("worktree add takes -C, -b, -B and -d", async (t) => {
  const l = await lab(t);
  const git = (...words) =>
    spawnSync("git", ["-C", l.src, ...words], { env: l.env, encoding: "utf8" }).stdout.trim();
  git("init", "-q");
  git("-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "one");
  const add = (name, ...more) => {
    const r = run(l, "worktree", "add", join(l.root, name), "-C", l.src, ...more);
    assert.equal(r.status, 0, r.stderr);
    return git("worktree", "list");
  };
  assert.match(add("a", "-b", "fresh"), /a +\S+ \[fresh\]/);
  assert.match(add("b", "-B", "fresh2"), /b +\S+ \[fresh2\]/);
  assert.match(add("c", "-d"), /c +\S+ \(detached HEAD\)/);
});
