// Where the work happens: a repository below the folder, another shell, and
// separate copies.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { chmodSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { BIN, lab } from "./chat-bench.mjs";

const configure = (l, value) => {
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(join(l.root, "config", "config.json"), JSON.stringify(value));
};

const script = (file, body) => {
  writeFileSync(file, `#!/bin/bash\n${body}\n`);
  chmodSync(file, 0o755);
  return file;
};

/** A stand-in for `checkout` that notes what it is asked and names a copy. */
const checkouts = (l) => {
  // These cases intentionally choose ovnfs.path, below CHECKOUT_BIN in
  // precedence. Other fixtures still use the actual compiled checkout.
  delete l.env.CHECKOUT_BIN;
  const log = join(l.root, "checkout.log");
  const path = script(
    join(l.root, "ovnfs"),
    `echo "$*" >> ${log}\nmkdir -p ${l.root}/copy\necho '{"checkout":{"path":"${l.root}/copy"}}'`,
  );
  return { path, asked: () => readFileSync(log, "utf8") };
};

test("git.childRepoDiscovery: the one repository below a folder is where Git work happens", async (t) => {
  const l = await lab(t, [{ say: "ok" }]);
  rmSync(join(l.src, ".git"), { recursive: true });
  mkdirSync(join(l.src, "app"));
  execFileSync("git", ["init", "-q"], { cwd: join(l.src, "app") });
  await l.pipe("hi\n");
  assert.match(l.asked[0].body.messages[0].content, /The one repository in it is app\//);

  const off = await lab(t, [{ say: "ok" }]);
  rmSync(join(off.src, ".git"), { recursive: true });
  mkdirSync(join(off.src, "app"));
  execFileSync("git", ["init", "-q"], { cwd: join(off.src, "app") });
  configure(off, { git: { childRepoDiscovery: false } });
  await off.pipe("hi\n");
  assert.doesNotMatch(off.asked[0].body.messages[0].content, /The one repository/);
});

test("shellPath: the commands run in the shell named", async (t) => {
  const l = await lab(t, [{ calls: [["bash", { command: "echo body" }]] }, { say: "done" }]);
  const shell = script(join(l.src, "myshell"), 'echo WRAPPED\nexec /bin/bash "$@"');
  configure(l, { shellPath: { shellPath: shell } });
  const ran = await l.pipe("run\n");
  assert.equal(ran.code, 0, ran.err);
  assert.match(l.asked[1].body.messages.at(-1).content, /WRAPPED\nbody/);
});

test("commit.enabled: /commit says it is off and asks no model", async (t) => {
  const l = await lab(t, []);
  configure(l, { commit: { enabled: false } });
  const ran = await l.pipe("/commit\n");
  assert.match(ran.out, /\/commit is off/);
  assert.equal(l.asked.length, 0);
});

test("ovnfs.path and isolation.backend: which program makes a copy, and how", async (t) => {
  for (const [backend, copies] of [
    ["auto", true],
    ["overlayfs", false],
    ["btrfs", true],
    ["projfs", true],
    ["block-clone", true],
  ]) {
    const l = await lab(t, []);
    const fake = checkouts(l);
    configure(l, { ovnfs: { path: fake.path }, isolation: { backend } });
    await l.pipe("/wt mine\n");
    assert.match(fake.asked(), /--name mine/);
    assert.equal(fake.asked().includes("--copy"), copies);
    assert.equal(fake.asked().includes("--backend "), backend === "btrfs");
    assert.equal(fake.asked().includes("--backend btrfs"), backend === "btrfs");
  }
});

test("worktree.cleanSource: what was carried over is stashed in the original", async (t) => {
  const l = await lab(t, []);
  const git = (...words) =>
    execFileSync("git", ["-C", l.src, "-c", "user.email=a@b", "-c", "user.name=a", ...words], {
      encoding: "utf8",
    });
  git("add", "greet.txt");
  git("commit", "-qm", "one");
  writeFileSync(join(l.src, "new.txt"), "mine\n");
  execFileSync("git", ["-C", l.src, "config", "user.email", "a@b"]);
  execFileSync("git", ["-C", l.src, "config", "user.name", "a"]);
  configure(l, { ovnfs: { path: checkouts(l).path }, worktree: { cleanSource: true } });
  await l.pipe("/wt mine\n");
  assert.match(git("stash", "list"), /moved to the worktree/);
  assert.equal(git("status", "--porcelain"), "");
});

test("worktree.onStart and onExit: a chat begins in its own copy, which is removed", async (t) => {
  const l = await lab(t, []);
  const fake = checkouts(l);
  configure(l, {
    ovnfs: { path: fake.path },
    worktree: { onStart: "create", onExit: "remove" },
  });
  const ran = await l.type([["› ", "/exit\r"]]);
  assert.equal(ran.code, 0, ran.out + ran.err);
  assert.match(fake.asked(), /new .*--name wt-/);
  assert.match(fake.asked(), /^rm .*\/copy$/m);
});

test("tools.intentTracing: each call says what it is for, and it is shown", async (t) => {
  const call = ["bash", { command: "echo body", i: "Checking the echo" }];
  const l = await lab(t, [{ calls: [call] }, { say: "done" }]);
  configure(l, { tools: { intentTracing: true } });
  const ran = await l.pipe("run\n");
  assert.equal(ran.code, 0, ran.err);
  const bash = l.asked[0].body.tools.find((x) => x.function.name === "bash").function;
  assert.ok(bash.parameters.properties.i);
  assert.ok(bash.parameters.required.includes("i"));
  assert.match(ran.out, /Checking the echo/);
  assert.match(l.asked[1].body.messages.at(-1).content, /body/);

  const off = await lab(t, [{ say: "ok" }]);
  await off.pipe("run\n");
  assert.doesNotMatch(JSON.stringify(off.asked[0].body.tools), /What this call is for/);
});

test("tools.approvalKeys strict: Enter does not answer; Ctrl-Q gives leave, Esc refuses", async (t) => {
  for (const [key, expected] of [
    ["\u0011", /body/],
    ["\u001b", /did not allow/],
  ]) {
    const l = await lab(t, [{ calls: [["bash", { command: "echo body" }]] }, { say: "done" }]);
    configure(l, { tools: { approvalKeys: "strict", approvalMode: "always-ask" } });
    const ran = await l.type([
      ["› ", "run\r"],
      ["Ctrl+Enter yes", "\r"],
      ["\u001b[J", key],
      ["done", "/exit\r"],
    ]);
    assert.equal(ran.code, 0, ran.out + ran.err);
    assert.match(l.asked[1].body.messages.at(-1).content, expected);
  }
});

test("lsp.lazy off: the project's language server starts before it is asked for", async (t) => {
  for (const lazy of [false, true]) {
    const l = await lab(t, [{ say: "ok" }]);
    const bin = join(l.src, "node_modules", ".bin");
    mkdirSync(bin, { recursive: true });
    script(join(bin, "typescript-language-server"), "touch started\nexit 1");
    writeFileSync(join(l.src, "package.json"), "{}");
    configure(l, { lsp: { lazy } });
    await l.pipe("hi\n");
    assert.equal(existsSync(join(l.src, "started")), !lazy);
  }
});

/** A project with a commit and a change, and `agent commit` run in it. */
const committing = async (l, value) => {
  configure(l, { models: { t: { model: "m", url: l.url } }, ...value });
  const git = (...words) => execFileSync("git", ["-C", l.src, ...words], { encoding: "utf8" });
  git("config", "user.email", "a@b");
  git("config", "user.name", "a");
  writeFileSync(join(l.src, "CHANGELOG.md"), "# Changes\n\n## [Unreleased]\n\n- before\n");
  git("add", ".");
  git("commit", "-qm", "one");
  writeFileSync(join(l.src, "greet.txt"), "goodbye\n".repeat(50));
  const commit = async (...more) => {
    const child = spawn(BIN, ["commit", "--model", "t", ...more], { cwd: l.src, env: l.env });
    child.stdin.end();
    let out = "";
    child.stdout.on("data", (x) => (out += x));
    child.stderr.on("data", (x) => (out += x));
    const [code] = await once(child, "close");
    return { code, out };
  };
  return { git, commit };
};

test("commit.mapReduce and cache: a large change is summed up first, once", async (t) => {
  const l = await lab(t, [{ say: "SUMMARY-ONE" }, { say: "a message" }, { say: "a message" }]);
  const { commit } = await committing(l, { commit: { mapReduceThreshold: 10 } });
  const first = await commit("--dry-run");
  assert.equal(first.code, 0, first.out);
  assert.match(l.asked[0].body.messages[0].content, /this part of a change[^]*greet\.txt/);
  assert.match(l.asked[1].body.messages.at(-1).content, /SUMMARY-ONE/);
  await commit("--dry-run");
  assert.equal(l.asked.length, 3);
  assert.match(l.asked[2].body.messages.at(-1).content, /SUMMARY-ONE/);

  const off = await lab(t, [{ say: "a message" }]);
  const quiet = await committing(off, {
    commit: { mapReduceThreshold: 10, mapReduceEnabled: false },
  });
  await quiet.commit("--dry-run");
  assert.equal(off.asked.length, 1);
});

test("commit.mapReduceThreshold is omp's 5000 tokens when not said", async (t) => {
  const l = await lab(t, [{ say: "SUMMARY-ONE" }, { say: "a message" }]);
  const { commit } = await committing(l, {});
  writeFileSync(join(l.src, "greet.txt"), "goodbye\n".repeat(3000));
  const ran = await commit("--dry-run");
  assert.equal(ran.code, 0, ran.out);
  assert.match(l.asked[0].body.messages[0].content, /this part of a change/);
  assert.equal(l.asked.length, 2);
});

test("commit.cacheEnabled false sums up again", async (t) => {
  const twice = [
    { say: "SUMMARY" },
    { say: "a message" },
    { say: "SUMMARY" },
    { say: "a message" },
  ];
  const l = await lab(t, twice);
  const { commit } = await committing(l, {
    commit: { mapReduceThreshold: 10, cacheEnabled: false },
  });
  await commit("--dry-run");
  await commit("--dry-run");
  assert.equal(l.asked.length, 4);
});

test("commit.mapBatchTokenBudget sizes the parts of a large change", async (t) => {
  const small = await lab(t, [{ say: "one" }, { say: "two" }, { say: "a message" }]);
  const parts = await committing(small, {
    commit: { mapReduceThreshold: 10, mapBatchTokenBudget: 250 },
  });
  writeFileSync(join(small.src, "greet.txt"), "goodbye\n".repeat(100));
  writeFileSync(join(small.src, "CHANGELOG.md"), "# Changes\n" + "line\n".repeat(150));
  const ran = await parts.commit("--dry-run");
  assert.equal(ran.code, 0, ran.out);
  assert.ok(small.asked.filter((x) => /this part/.test(x.body.messages[0].content)).length > 1);
});

test("commit.changelogMaxDiffChars: the changelog line is written from the change", async (t) => {
  const l = await lab(t, [
    { calls: [["bash", { command: "git commit -qam two" }]] },
    { say: "committed" },
    { say: "- The greeting says goodbye" },
  ]);
  const { git, commit } = await committing(l, { commit: { changelogMaxDiffChars: 60 } });
  const ran = await commit();
  assert.equal(ran.code, 0, ran.out);
  assert.match(git("show", "HEAD:CHANGELOG.md"), /- The greeting says goodbye\n- before/);
  const asked = l.asked[2].body.messages[0].content;
  assert.match(asked, /diff --git/);
  assert.ok(asked.length < 260, asked);
});

test("/commit takes only the lines this chat wrote, and adds its line to the changelog", async (t) => {
  const l = await lab(t, [
    {
      calls: [
        ["edit", { path: "lines.txt", old_string: "two", new_string: "TWO" }],
        ["write", { path: "made.txt", content: "new\n" }],
      ],
    },
    { say: "changed" },
    { calls: [["bash", { command: "git commit -qm mine" }]] },
    { say: "committed" },
  ]);
  const git = (...words) => execFileSync("git", ["-C", l.src, ...words], { encoding: "utf8" });
  git("config", "user.email", "a@b");
  git("config", "user.name", "a");
  const before = "one\ntwo\nthree\nfour\nfive\nsix\n";
  writeFileSync(join(l.src, "lines.txt"), before);
  writeFileSync(join(l.src, "CHANGELOG.md"), "# Changes\n\n## [Unreleased]\n\n- old\n");
  git("add", ".");
  git("commit", "-qm", "base");
  // Someone else's work, not committed: a line of the same file, and a file.
  writeFileSync(join(l.src, "lines.txt"), before.replace("six", "SIX"));
  writeFileSync(join(l.src, "theirs.txt"), "theirs\n");
  const ran = await l.pipe("change\n/commit\n");
  assert.equal(ran.code, 0, ran.err);
  assert.equal(git("show", "HEAD:lines.txt"), before.replace("two", "TWO"));
  assert.equal(git("show", "HEAD:made.txt"), "new\n");
  assert.match(git("status", "--porcelain"), /^ M lines\.txt\n\?\? theirs\.txt\n$/);
  assert.match(git("show", "HEAD:CHANGELOG.md"), /## \[Unreleased\]\n\n- mine\n- old/);
});

test("/commit says when this chat wrote nothing, and leaves what is staged alone", async (t) => {
  const l = await lab(t, []);
  writeFileSync(join(l.src, "greet.txt"), "changed by hand\n");
  const ran = await l.pipe("/commit\n");
  assert.match(ran.out, /nothing this chat wrote/);
  execFileSync("git", ["-C", l.src, "add", "greet.txt"]);
  assert.match((await l.pipe("/commit\n")).out, /staged already/);
  assert.equal(l.asked.length, 0);
});

test("worktree.base: a copy of /wt goes there", async (t) => {
  const l = await lab(t, []);
  const fake = checkouts(l);
  configure(l, { ovnfs: { path: fake.path }, worktree: { base: "~/trees" } });
  await l.pipe("/wt mine\n");
  assert.match(fake.asked(), /^--mount \S+\/trees --json new \S+ --name mine --copy/m);
});
