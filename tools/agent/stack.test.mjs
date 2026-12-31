// How the parts of the stack hold together: runs and chats on issues of the
// Flywheel ledger, and what is left when a model stops early. Build this,
// ../checkout and ../flywheel first.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  writeFileSync,
} from "node:fs";
import { join, resolve } from "node:path";
import test from "node:test";
import { BIN, fixtureGit, lab } from "./chat-bench.mjs";

const tool = (key, path) => process.env[key] || resolve(import.meta.dirname, path);
const CHECKOUT = tool("CHECKOUT_BIN", "../checkout/checkout");
const FLYWHEEL = tool("FLYWHEEL_BIN", "../flywheel/flywheel");

/** A lab whose project has a ledger with a bug and an issue that waits for it. */
async function ledger(t, steps) {
  const l = await lab(t, steps);
  Object.assign(l.env, {
    CHECKOUT_BIN: CHECKOUT,
    FLYWHEEL_BIN: FLYWHEEL,
    CHECKOUTS_DIR: join(l.root, "work"),
    CHECKOUTS_STATE: join(l.root, "checkouts"),
  });
  l.fly = (...words) => {
    const r = spawnSync(FLYWHEEL, words, { cwd: l.src, env: l.env, encoding: "utf8" });
    assert.equal(r.status, 0, r.stderr);
    return r.stdout.trim();
  };
  l.fly("init", "--prefix", "fx");
  l.bug = l.fly(
    "create",
    "Greet politely",
    "-t",
    "bug",
    "-d",
    "It says hello only.",
    "--acceptance",
    "It says goodbye.",
    "--silent",
  );
  l.later = l.fly("create", "Greet twice", "--deps", l.bug, "--silent");
  l.issue = (id = l.bug) => JSON.parse(l.fly("show", id, "--json"))[0];
  fixtureGit(l.src, "add", "greet.txt", ".beads/issues.jsonl", ".beads/config.yaml");
  fixtureGit(l.src, "commit", "-qm", "one");
  l.run = async (...words) => {
    const child = spawn(BIN, [...words, "--engine", "local", "--model", "m", "--url", l.url], {
      cwd: l.src,
      env: l.env,
      stdio: ["ignore", "pipe", "pipe"],
    });
    let out = "";
    let err = "";
    child.stdout.setEncoding("utf8").on("data", (x) => (out += x));
    child.stderr.setEncoding("utf8").on("data", (x) => (err += x));
    const [code] = await once(child, "close");
    return { code, out, err, name: /checkout rm (\S+)/.exec(err)?.[1] };
  };
  l.state = () => readdirSync(join(l.root, "state")).filter((n) => /^(chat|agent)-/.test(n));
  return l;
}
const CHECK = ["--check", "grep -q goodbye greet.txt"];
const EDIT = { calls: [["edit", { path: "greet.txt", old: "hello", new: "goodbye" }]] };

test("a run takes an issue, does what it says, and notes on it what came of it", async (t) => {
  const seen = {};
  const l = await ledger(t, [
    { ...EDIT, meanwhile: () => Object.assign(seen, l.issue()) },
    { say: "Done." },
  ]);
  const r = await l.run("run", "--issue", l.bug, ...CHECK);
  assert.equal(r.code, 0, r.err);
  const asked = l.asked[0].body.messages[1].content;
  assert.match(asked, /Greet politely[^]*It says hello only\.[^]*Done when:\n\nIt says goodbye\./);
  // Taken while it works, so that nobody else starts on it.
  assert.equal(seen.status, "in_progress");
  assert.equal(seen.assignee, r.name);
  const after = l.issue();
  assert.equal(after.status, "in_progress", "a person closes it, once the change is applied");
  assert.match(
    after.comments.at(-1).text,
    new RegExp(`${r.name} passed its check: grep -q goodbye`),
  );
  assert.match(r.err, new RegExp(`flywheel close ${l.bug} --reason`));
  assert.match(r.err, /note: +checkout is not on your PATH; it is \//);
  // The ledger is not part of the change.
  assert.doesNotMatch(r.out, /\.beads/);
  assert.equal(spawnSync(CHECKOUT, ["apply", r.name], { env: l.env, cwd: l.src }).status, 0);
  assert.equal(l.issue().comments.length, 1);
});

test("an issue that waits, is closed or is somebody else's starts no run", async (t) => {
  const l = await ledger(t, []);
  const waits = await l.run("run", "--issue", l.later, ...CHECK);
  assert.notEqual(waits.code, 0);
  assert.match(waits.err, /cannot claim blocked issue/);
  l.fly("--actor", "pat", "update", l.bug, "--claim");
  assert.match((await l.run("run", "--issue", l.bug, ...CHECK)).err, /already assigned to pat/);
  l.fly("close", l.bug, "--reason", "x");
  assert.match((await l.run("run", "--issue", l.bug, ...CHECK)).err, /is closed/);
  assert.match((await l.run("run", "--issue", "fx-none", ...CHECK)).err, /not found/i);
  assert.match((await l.run("run", ...CHECK)).err, /give a task or an --issue/);
  assert.equal(l.asked.length, 0);
  assert.ok(!existsSync(join(l.root, "work")), "no checkout is left behind");
});

test("a run that could not begin gives its issue back; one that failed keeps it for a resume", async (t) => {
  const l = await ledger(t, [{ say: "I give up." }, { say: "Still." }, EDIT, { say: "Now." }]);
  const bad = await l.run("run", "--issue", l.bug, "--prepare", "false", ...CHECK);
  assert.match(bad.err, /preparing failed/);
  assert.equal(l.issue().status, "open");
  const r = await l.run("run", "--issue", l.bug, ...CHECK);
  assert.equal(r.code, 1);
  assert.equal(l.issue().assignee, r.name);
  assert.match(l.issue().comments.at(-1).text, /stopped before it was done/);
  assert.match(r.err, /to give it back: flywheel update/);
  const again = await l.run("resume", r.name);
  assert.equal(again.code, 0, again.err);
  assert.match(l.issue().comments.at(-1).text, /passed its check/);
});

test("an engine installed in a folder of its own finds flywheel in ~/.local/bin", async (t) => {
  const l = await ledger(t, []);
  const engine = join(l.root, "engine");
  mkdirSync(engine);
  mkdirSync(join(l.root, ".local/bin"), { recursive: true });
  copyFileSync(BIN, join(engine, "code-agent"));
  copyFileSync(FLYWHEEL, join(l.root, ".local/bin/flywheel"));
  const env = { ...l.env, HOME: l.root };
  delete env.FLYWHEEL_BIN;
  const r = spawnSync(join(engine, "code-agent"), ["project", "--dir", l.src, "--next"], {
    env,
    encoding: "utf8",
  });
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /Greet politely/);
});

test("a chat lists what is ready, starts on an issue, and closes it on the person's word", async (t) => {
  const l = await ledger(t, [{ say: "Looking." }]);
  const r = await l.pipe(
    `/flywheel\n/flywheel ${l.bug} be quick\n/flywheel close ${l.bug}\n/flywheel close ${l.bug} it says goodbye now\n`,
  );
  assert.equal(r.code, 0, r.err);
  assert.match(r.out, /Greet politely/);
  assert.match(l.asked[0].body.messages.at(-1).content, /It says goodbye\.[^]*be quick/);
  assert.match(r.out, /say how it is known to be done/);
  assert.equal(l.issue().status, "closed");
  assert.equal(l.issue().close_reason, "it says goodbye now");
  assert.match(l.issue().assignee, /^chat-/);
});

test("an answer that was cut off is not taken for a finished one", async (t) => {
  const l = await lab(t, [{ say: "The first half", end: "length" }, { say: "ok" }]);
  const r = await l.pipe("a\nb\n");
  assert.match(r.out, /cut off: it reached the most it may write/);
  // What there is of it stays in the talk.
  assert.deepEqual(
    l.asked[1].body.messages.slice(1).map((m) => m.content),
    ["a", "The first half", "b"],
  );
});

test("a run whose answer was cut off says so", async (t) => {
  const l = await ledger(t, [{ say: "I would", end: "length" }]);
  const r = await l.run("run", "Greet", ...CHECK);
  assert.equal(r.code, 1);
  assert.match(r.err, /agent stopped: the answer was cut off/);
});

test("a run keeps what was said when the model's server fails, and goes on from there", async (t) => {
  const l = await ledger(t, [EDIT, { status: 400, body: "no such thing" }, { say: "Fine." }]);
  const r = await l.run("run", "Greet", "--check", "false");
  assert.match(r.err, /agent stopped: [^]*no such thing/);
  await l.run("resume", r.name);
  const roles = l.asked[2].body.messages.map((m) => m.role);
  assert.deepEqual(roles, ["system", "user", "assistant", "tool", "user"]);
});

test("a chat in a terminal outlives its budget", async (t) => {
  const l = await lab(t, []);
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(
    join(l.root, "config/config.json"),
    JSON.stringify({ providers: { shop: { url: l.url, price: [10_000, 0, 0] } } }),
  );
  const r = await l.type(
    [
      ["› ", "a\r"],
      ["7 out", "b\r"],
      ["is spent", "\u0015/context\r"],
      ["tokens", "\u0015/quit\r"],
    ],
    "--model",
    "shop/m",
    "--budget",
    "0.3",
  );
  assert.equal(r.code, 0, r.err + r.out);
  assert.equal(l.asked.length, 1);
  assert.match(r.out, /--resume chat-/);
});

test("/vibe and back leaves the tools as they were given", async (t) => {
  const l = await lab(t, []);
  await l.pipe("a\n/vibe b\n/vibe\nc\n", "--tools", "read,bash,edit");
  const names = (k) => (l.asked[k].body.tools ?? []).map((x) => x.function.name).sort();
  assert.deepEqual(names(0), ["bash", "edit", "read"]);
  assert.ok(!names(1).includes("bash") && !names(1).includes("edit"), names(1).join());
  assert.deepEqual(names(2), names(0));
});

test("a talk too long to be summed up at once is summed up in a shorter form", async (t) => {
  const refused = { status: 400, body: '{"error":{"code":"context_length_exceeded"}}' };
  const l = await lab(t, [
    { say: "ONE" },
    { say: "TWO" },
    refused,
    refused,
    { say: "THE-SUMMARY" },
    { say: "Going on." },
  ]);
  const r = await l.pipe(`${"old ".repeat(3_000)}\n${"new ".repeat(3_000)}\n/compact\ngo on\n`);
  assert.equal(r.code, 0, r.err + r.out);
  const sizes = l.asked.slice(2, 5).map((a) => JSON.stringify(a.body.messages).length);
  assert.ok(sizes[1] < sizes[0] && sizes[2] < sizes[1], sizes.join());
  assert.match(JSON.stringify(l.asked[5].body.messages), /THE-SUMMARY[^]*go on/);
});

test("/compact right after a summary that failed for another reason is not tried over and over", async (t) => {
  const l = await lab(t, [{ say: "ONE" }, { status: 400, body: "no such thing" }]);
  await l.pipe("a\n/compact\n");
  assert.equal(l.asked.length, 2);
});
