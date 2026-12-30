// News of a newer program, what an update brought, the worktrees' chats and
// the skills the model is not told of.
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { chmodSync, copyFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab } from "./chat-bench.mjs";

const git = (cwd, ...words) =>
  execFileSync(
    "git",
    ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "init.defaultBranch=main", ...words],
    {
      cwd,
      encoding: "utf8",
    },
  );
const settings = (l, value) => {
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  writeFileSync(join(l.env.AGENT_CONFIG, "config.json"), JSON.stringify(value));
};

/** A source folder one commit behind the one it came from, with the program in it. */
function source(root) {
  const up = join(root, "up");
  mkdirSync(up);
  git(up, "init", "-q");
  writeFileSync(join(up, "package.blood"), "x\n");
  writeFileSync(join(up, ".gitignore"), "agent\n");
  git(up, "add", "package.blood", ".gitignore");
  git(up, "commit", "-qm", "first");
  git(root, "clone", "-q", up, "src-of-us");
  const at = join(root, "src-of-us");
  writeFileSync(join(up, "more"), "1\n");
  git(up, "add", "more");
  git(up, "commit", "-qm", "NEWTHING arrives", "-m", "BODYWORDS here");
  const me = join(at, "agent");
  copyFileSync(BIN, me);
  chmodSync(me, 0o755);
  mkdirSync(join(root, "bin"));
  // Stands in for the compiler: the new program is the old one.
  writeFileSync(join(root, "bin/blood"), `#!/bin/sh\ncp "${BIN}" "$3"\n`, { mode: 0o755 });
  return { at, me };
}

test("startup.checkUpdate says that there is something newer", async (t) => {
  const l = await lab(t, [{ say: "ok" }]);
  const { at, me } = source(l.root);
  const chat = () =>
    spawnSync(me, ["chat", l.src, "--model", "m", "--url", l.url], {
      env: l.env,
      input: "/quit\n",
      encoding: "utf8",
    });
  assert.ok(!chat().stdout.includes("new commits"));
  settings(l, { startup: { checkUpdate: true } });
  const r = chat();
  assert.match(r.stdout, /1 new commits of this program/, r.stdout + r.stderr);
  assert.equal(git(at, "log", "--oneline").trim().split("\n").length, 1);
});

test("agent update shows what came, as startup.changelogMode says", async (t) => {
  for (const [mode, subject, body] of [
    [undefined, true, false],
    ["full", true, true],
    ["expanded", true, true],
    ["hidden", false, false],
  ]) {
    const l = await lab(t, []);
    const { me } = source(l.root);
    settings(l, { startup: { changelogMode: mode } });
    const env = { ...l.env, PATH: `${join(l.root, "bin")}:${l.env.PATH}` };
    const r = spawnSync(me, ["update"], { env, encoding: "utf8" });
    assert.equal(r.status, 0, r.stderr);
    assert.equal(r.stdout.includes("NEWTHING"), subject, r.stdout);
    assert.equal(r.stdout.includes("BODYWORDS"), body, r.stdout);
  }
});

test("session.worktreeScope repo lists the chats of the other worktrees too", async (t) => {
  const l = await lab(t, [{ say: "fine" }]);
  git(l.src, "add", "greet.txt");
  git(l.src, "commit", "-qm", "first");
  const other = join(l.root, "other");
  git(l.src, "worktree", "add", "-q", other);
  const chat = async (dir, input) => {
    const child = spawn(BIN, ["chat", dir, "--model", "m", "--url", l.url], { env: l.env });
    child.stdin.end(input);
    return (await child.stdout.setEncoding("utf8").toArray()).join("");
  };
  await chat(other, "OTHERQUESTION\n");
  assert.match(await chat(other, "/chats\n"), /OTHERQUESTION/);
  const there = () => chat(l.src, "/chats\n");
  assert.ok((await there()).includes("OTHERQUESTION"), "the default scope is the repository");
  settings(l, { session: { worktreeScope: "directory" } });
  assert.ok(!(await there()).includes("OTHERQUESTION"));
  settings(l, { session: { worktreeScope: "repo" } });
  assert.match(await there(), /OTHERQUESTION/);
});

test("skills.manualSkills and hide: true keep a skill out of what the model is told", async (t) => {
  const l = await lab(t, [{ say: "a" }, { say: "b" }]);
  for (const [name, head] of [
    ["shown-one", ""],
    ["manual-one", ""],
    ["hidden-one", "hide: true\n"],
  ]) {
    const at = join(l.src, ".claude/skills", name);
    mkdirSync(at, { recursive: true });
    writeFileSync(
      join(at, "SKILL.md"),
      `---\nname: ${name}\ndescription: does ${name}\n${head}---\nbody\n`,
    );
  }
  const told = () => JSON.stringify(l.asked.at(-1).body.messages[0]);
  await l.pipe("go\n");
  assert.match(told(), /shown-one[^]*/);
  assert.match(told(), /manual-one/);
  assert.ok(!told().includes("does hidden-one"), told());
  settings(l, { skills: { manualSkills: ["manual-*"] } });
  await l.pipe("go\n");
  assert.ok(!told().includes("does manual-one"), told());
  assert.match(told(), /does shown-one/);
});

const until = async (what) => {
  for (let k = 0; k < 400 && !what(); k++) await new Promise((r) => setTimeout(r, 25));
  assert.ok(what());
};

test("update.channel takes the newest release, or the newest pre-release", async (t) => {
  for (const [channel, subject] of [
    ["stable", "RELEASED"],
    ["prerelease", "CANDIDATE"],
    [undefined, "UNTAGGED"],
  ]) {
    const l = await lab(t, []);
    const { at, me } = source(l.root);
    const up = join(l.root, "up");
    for (const [word, tag] of [["RELEASED", "v1.2.0"], ["CANDIDATE", "v1.3.0-rc1"], ["UNTAGGED"]]) {
      writeFileSync(join(up, word), "1\n");
      git(up, "add", word);
      git(up, "commit", "-qm", word);
      if (tag) git(up, "tag", tag);
    }
    settings(l, { update: { channel } });
    const env = { ...l.env, PATH: `${join(l.root, "bin")}:${l.env.PATH}` };
    const r = spawnSync(me, ["update"], { env, encoding: "utf8" });
    assert.equal(r.status, 0, r.stderr);
    assert.equal(git(at, "log", "-1", "--format=%s").trim(), subject);
  }
});

test("update.auto builds what is newer by itself when a chat opens", async (t) => {
  const l = await lab(t, []);
  const { at, me } = source(l.root);
  settings(l, { update: { auto: true } });
  const env = { ...l.env, PATH: `${join(l.root, "bin")}:${l.env.PATH}` };
  const r = spawnSync(me, ["chat", l.src, "--model", "m", "--url", l.url], {
    env,
    input: "/quit\n",
    encoding: "utf8",
  });
  assert.match(r.stdout, /installing 1 new commits/, r.stderr);
  await until(() => git(at, "log", "--oneline").trim().split("\n").length === 2);
});

test("marketplace.autoUpdate off leaves the lists as they are; notify gets them anew", async (t) => {
  const l = await lab(t, []);
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  const own = join(l.root, "own");
  mkdirSync(join(own, ".claude-plugin"), { recursive: true });
  writeFileSync(
    join(own, ".claude-plugin/marketplace.json"),
    JSON.stringify({ name: "shop", owner: { name: "A" }, plugins: [] }),
  );
  assert.equal(
    spawnSync(BIN, ["pack", "market", "add", own], { env: l.env, cwd: l.src }).status,
    0,
  );
  const lists = join(l.env.AGENT_CONFIG, "markets.json");
  const age = () => JSON.parse(readFileSync(lists, "utf8")).shop.at;
  const make_old = () => {
    const all = JSON.parse(readFileSync(lists, "utf8"));
    all.shop.at = 1;
    writeFileSync(lists, JSON.stringify(all));
  };
  // The news is for a person, so it takes a terminal.
  const chat = () => l.type([["/help", "/quit\r"]]);
  make_old();
  settings(l, { marketplace: { autoUpdate: "off" } });
  await chat();
  await new Promise((r) => setTimeout(r, 1500));
  assert.equal(age(), 1);
  settings(l, {});
  await chat();
  await until(() => age() > 1);
});
