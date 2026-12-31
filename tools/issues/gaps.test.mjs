// Who can make it act, what it refuses, and the slots, through the built program.
import assert from "node:assert/strict";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { OWNER, at, commented, issue, lab, opened, serve, sorted, until } from "./lab.mjs";

const who = (login, author_association, type = "User") => ({
  author_association,
  user: { login, type },
});

/** Sends a delivery and waits for the end of the work on it. */
async function done(l, s, kind, payload) {
  const { said } = await s.hook(kind, payload);
  assert.match(said, /^taken: /);
  const id = said.slice(7).split("\n")[0];
  const found = () => l.events().find((e) => e.id === id);
  await until(id, () => !/waiting|running/.test(found().state) || found().tries);
  assert.equal(found().tries ?? 0, 0, found().why);
  return found();
}

const schema = (call) => JSON.parse(call[call.indexOf("--schema") + 1]);
const built = (l) => l.agent().filter((a) => a[0] === "issue").length;

test("only the owner or a listed maintainer has a wish built", async (t) => {
  const l = lab(t, { maintainers: ["mai"], reviewers: ["botty"] });
  l.world({ issues: { 7: issue(7, "Add a flag", "please") } });
  const s = await serve(t, l);
  let id = 0;
  const say = async (by, answer) => {
    l.answers(...answer);
    id += 1;
    return done(l, s, "issue_comment", commented(id, 7, "/agent build it", by));
  };
  const change = { do: "change", answer: "" };
  for (const by of [who("co", "COLLABORATOR"), who("mem", "MEMBER")]) {
    const e = await say(by, [change]);
    assert.equal(e.why, "only the owner or a listed maintainer can have it built");
  }
  // A reviewer program is listened to, and builds nothing new.
  const bot = await say(who("botty[bot]", "NONE", "Bot"), [change]);
  assert.equal(bot.why, "only the owner or a listed maintainer can have it built");
  // Sorted again by one who may give orders, but not have it built.
  await say(who("co", "COLLABORATOR"), [{ do: "sort", answer: "" }, sorted("enhancement")]);
  assert.equal(built(l), 0);
  l.answers(change, "ok");
  const e = await done(l, s, "issue_comment", commented(50, 7, "/agent go", who("mai", "NONE")));
  assert.equal(e.state, "done", e.why);
  assert.equal(built(l), 1);
  for (const { env } of l.envs()) assert.equal(env.AGENT_PROJECT_MODE, "isolated");
  // The change that is there now may be steered by the reviewer program.
  l.answers(change);
  const by = who("botty[bot]", "NONE", "Bot");
  const more = await done(l, s, "issue_comment", commented(51, 7, "Rename it.", by));
  assert.equal(more.why, "changed what was asked");
  assert.equal(l.agent().at(-1)[0], "resume");
  assert.equal(l.envs().at(-1).env.AGENT_PROJECT_MODE, "isolated");
});

test("the owner's order builds a wish, and chooses how hard to think", async (t) => {
  const l = lab(t);
  l.world({ issues: { 7: issue(7, "Add a flag", "please") } });
  l.answers({ do: "change", answer: "" }, "ok");
  const s = await serve(t, l);
  await done(l, s, "issue_comment", commented(1, 7, "/agent go\n/thinking hi", OWNER));
  assert.equal(built(l), 1);
  for (const { env } of l.envs()) assert.equal(env.AGENT_PROJECT_MODE, "isolated");
  for (const call of l.agent()) assert.equal(call[call.indexOf("--think") + 1], "high", `${call}`);
  assert.ok(schema(l.agent()[0]).properties.do.enum.includes("change"));
  l.answers({ do: "nothing", answer: "" });
  await done(l, s, "issue_comment", commented(2, 7, "/agent go\n/thinking=Off", OWNER));
  const last = l.agent().at(-1);
  assert.equal(last[last.indexOf("--think") + 1], "low", "the lowest claude knows");
});

/** A pull request with these files added or moved, as GitHub keeps it. */
function pull(l, number, change) {
  l.git("checkout", "-qb", `theirs-${number}`, "main");
  change();
  l.git("add", "-A", ".");
  l.git("commit", "-qm", "theirs");
  const head = l.git("rev-parse", "HEAD");
  l.git("push", "-q", "-f", "origin", `HEAD:refs/pull/${number}/head`);
  l.git("checkout", "-q", "main");
  const at_github = {
    number,
    title: "x",
    body: "",
    state: "OPEN",
    author: { login: "sam" },
    baseRefName: "main",
    headRefOid: head,
  };
  const delivery = (action) => ({
    action,
    repository: { full_name: "o/r" },
    pull_request: {
      number,
      html_url: "u",
      user: { login: "sam", type: "User" },
      author_association: "NONE",
      head: { sha: head },
    },
  });
  return { head, at_github, delivery };
}

const file = (l, path, text) => {
  mkdirSync(join(l.src, path, ".."), { recursive: true });
  writeFileSync(join(l.src, path), text);
};

test("a pull request that changes the bot's rules is not read, at any time", async (t) => {
  const l = lab(t);
  const s = await serve(t, l);
  const a = pull(l, 9, () => file(l, ".issues.json", "{}\n"));
  l.world({ pulls: { 9: a.at_github } });
  const e = await done(l, s, "pull_request", a.delivery("ready_for_review"));
  assert.match(e.why, /^refused: it changes what steers this bot: \.issues\.json$/);
  assert.deepEqual([l.agent(), l.sent()], [[], []], "no model, and nothing posted");
  const [d] = l.drafts();
  assert.equal(d.kind, "refusal");
  assert.equal(l.post(d.id, "yes").status, 0);
  assert.deepEqual(l.sent()[0].a.slice(1), [
    "repos/o/r/issues/9/reactions",
    "--method",
    "POST",
    "-f",
    "content=-1",
  ]);

  // New commits that move a rule file away, and ones that leave all as it was.
  file(l, ".agent/RULES.md", "be careful\n");
  l.git("add", ".");
  l.git("commit", "-qm", "rules");
  l.git("push", "-q", "origin", "main");
  const moved = pull(l, 10, () => l.git("mv", ".agent/RULES.md", "notes.md"));
  l.world({ pulls: { 10: moved.at_github } });
  const m = await done(l, s, "pull_request", moved.delivery("synchronize"));
  assert.match(m.why, /refused: .*\.agent\/RULES\.md/);
  const clean = pull(l, 11, () => file(l, "more", "x\n"));
  l.world({ pulls: { 11: clean.at_github } });
  const c = await done(l, s, "pull_request", clean.delivery("synchronize"));
  assert.equal(c.why, "its rules are as they were");
  assert.deepEqual(l.agent(), []);
});

test("a reopened issue is sorted again", async (t) => {
  const l = lab(t);
  l.world({ issues: { 7: issue(7, "x", "y") } });
  l.answers(sorted("invalid", { answer: "No." }), sorted("invalid", { answer: "Still no." }));
  const s = await serve(t, l);
  await done(l, s, "issues", opened(7));
  const again = { ...opened(7), action: "reopened" };
  again.issue.updated_at = at();
  await done(l, s, "issues", again);
  assert.equal(l.agent().length, 2);
  assert.deepEqual(
    l.drafts().map((d) => d.body),
    ["Still no."],
  );
});

test("a light slot that needs a native build hands the work on", async (t) => {
  const l = lab(t, {
    shared_caches: [{ name: "target", path: "~/.issues-test-cache", env: "T", per_slot: true }],
  });
  l.world({ issues: { 7: issue(7, "x", "y") } });
  l.answers("native", sorted("invalid"), sorted("invalid", { answer: "No." }));
  l.ok("do", "o/r#7");
  l.ok("run");
  const [e] = l.events();
  assert.match(l.ok("log", e.id), /moves on: it needs a native build/);
  assert.deepEqual([e.state, e.heavy], ["done", true]);
  assert.deepEqual(
    l.drafts().map((d) => d.body),
    ["No."],
  );
  const given = l.envs().map((c) => JSON.parse(c.env.AGENT_SHOP_ENV));
  assert.deepEqual(
    given.map((g) => Boolean(g.RUSTC_WRAPPER)),
    [true, false],
  );
  for (const g of given) assert.match(g.T, /issues-test-cache\/slot-0$/);
});

test("a wrong setting is told at once", async (t) => {
  const l = lab(t);
  for (const [set, why] of [
    [{ think: "banana" }, /`think` is off, minimal/],
    [{ budget: -1 }, /`budget` is more than 0/],
    [{ minutes: 0 }, /`minutes` and `release_minutes` are at least 1/],
    [{ engine: "nothing" }, /`engine` is claude, codex/],
    [{ network: "some" }, /`network` is none, local or all/],
  ]) {
    l.config((c, r) =>
      Object.assign(
        r,
        { think: "", budget: 2, minutes: 1, engine: "claude", network: "none" },
        set,
      ),
    );
    for (const command of [["ls"], ["drafts"], ["run"]]) {
      const r = l.run(...command);
      assert.notEqual(r.status, 0, `${command} ${why}`);
      assert.match(r.stderr, why);
    }
  }
  l.config((c, r) => {
    r.network = "none";
    c.parallel = 0;
  });
  const s = await serve(t, l);
  assert.match((await s.hook("issues", opened(1))).said, /`parallel` is 0, so nothing starts/);
  assert.match(l.run("setup").stdout, /raise `parallel`/);
});

test("the checks, the queue page and the watch for news", async (t) => {
  const l = lab(t);
  l.config((c) => (c.parallel = 0));
  const s = await serve(t, l);
  assert.equal((await fetch(`${s.base}/health`)).status, 200);
  const checks = await s.api("/api/setup", {});
  assert.equal(checks.status, 200);
  assert.match(JSON.stringify(checks.body), /parallel/);
  assert.equal((await s.api("/api/setup", {}, { "x-key": "no" })).status, 401);
  for (const n of [1, 2]) await s.hook("issues", opened(n));
  const one = l.events().find((e) => e.number === 2);
  assert.equal((await s.api("/api/first", { id: one.id })).body.said, "it is next");
  assert.equal(l.events().find((e) => e.id === one.id).first, true);
  assert.equal((await s.api("/api/stop", { id: one.id })).status, 200);
  assert.equal((await s.api("/api/retry", { id: one.id })).body.said, "it is tried again");
  assert.equal(l.events().find((e) => e.id === one.id).state, "waiting");

  const w = lab(t);
  w.config((c) => {
    c.parallel = 0;
    c.look_minutes = 1;
  });
  // Watched since this time, so that a look asks what is new.
  mkdirSync(join(w.root, "home/index"), { recursive: true });
  writeFileSync(join(w.root, "home/index/o__r.seen"), at(-600));
  await serve(t, w);
  await until("a look by itself", () =>
    w.gh().some(({ a }) => a[0] === "api" && a[1].startsWith("repos/o/r/issues")),
  );
});

test("the rules of the owner and the network go to the run", (t) => {
  const l = lab(t, { rules: "Never touch the logo.", network: "all" });
  l.world({ issues: { 7: issue(7, "add.sh subtracts", "it does") } });
  l.answers(sorted("bug"), "ok");
  l.ok("do", "o/r#7");
  l.ok("run");
  const [ask, work] = l.agent();
  assert.match(ask[1], /The rules of this project for it:\n\nNever touch the logo\./);
  assert.equal(work[work.indexOf("--network") + 1], "all");
  assert.ok(readFileSync(join(l.root, "home/config.json"), "utf8").includes("logo"));
});

test("project execution inputs are refused before making a review checkout", async (t) => {
  const l = lab(t);
  const s = await serve(t, l);
  const paths = [
    ".omp/extensions/a.js",
    ".omp/tools/b.js",
    ".mcp.json",
    ".o2/ovnfs.yml",
    ".codex/config.toml",
    "dap.yaml",
  ];
  const a = pull(l, 41, () => {
    for (const path of paths) file(l, path, "{}\n");
  });
  l.world({ pulls: { 41: a.at_github } });
  const e = await done(l, s, "pull_request", a.delivery("ready_for_review"));
  assert.match(e.why, /^refused:/);
  for (const path of paths) assert.ok(e.why.includes(path), e.why);
  assert.deepEqual([l.agent(), l.sent()], [[], []]);
});

test("project inspection uses the watched clone without passing forge or provider credentials", (t) => {
  const l = lab(t);
  const inspect = join(l.bin, "fixture-inspector");
  writeFileSync(
    inspect,
    `#!${process.execPath}
const env = process.env;
console.log(JSON.stringify({
  args: process.argv.slice(2),
  mode: env.AGENT_PROJECT_MODE,
  cwd: process.cwd(),
  checkout: env.CHECKOUT_BIN,
  leaked: ["GH_TOKEN", "ISSUES_PROXY_KEY", "AGENT_API_KEY"].filter(k => k in env),
}));
`,
    { mode: 0o755 },
  );
  // Use the Terminal fallback first, then check that an operator override wins.
  Object.assign(l.env, {
    AGENT_BIN: "",
    CODE_AGENT_BIN: inspect,
    AGENT_PROJECT_MODE: "interactive",
    GH_TOKEN: "fixture",
    ISSUES_PROXY_KEY: "fixture",
    AGENT_API_KEY: "fixture",
  });
  const result = JSON.parse(l.ok("project", "o/r", "--next"));
  assert.equal(result.mode, "isolated");
  assert.deepEqual(result.args, ["project", "--dir", l.src, "--next"]);
  assert.notEqual(result.cwd, l.src);
  assert.equal(result.checkout, l.env.CHECKOUT_BIN);
  assert.deepEqual(result.leaked, []);
  l.env.AGENT_BIN = inspect;
  l.env.CODE_AGENT_BIN = "/usr/bin/false";
  assert.deepEqual(JSON.parse(l.ok("project", "o/r")).args, ["project", "--dir", l.src]);
  assert.notEqual(l.run("project", "other/repository").status, 0);
  assert.deepEqual([l.gh(), l.events(), l.drafts()], [[], [], []]);
});
