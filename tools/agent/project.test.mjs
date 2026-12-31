// Uses the built Blood programs with a throwaway home and no provider credentials.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";

const tool = (key, path) => process.env[key] || resolve(import.meta.dirname, path);
const agent = tool("AGENT_BIN", "agent");
const checkout = tool("CHECKOUT_BIN", "../checkout/checkout");
const flywheel = tool("FLYWHEEL_BIN", "../flywheel/flywheel");
const issues = tool("ISSUES_BIN", "../issues/issues");

function fixture(t) {
  const home = realpathSync(mkdtempSync(join(tmpdir(), "project-fixture-")));
  t.after(() => rmSync(home, { recursive: true, force: true }));
  const root = join(home, "two words");
  const env = {
    HOME: home,
    PATH: "/usr/bin:/bin:/usr/sbin:/sbin",
    TMPDIR: home,
    GIT_CONFIG_NOSYSTEM: "1",
    GIT_CONFIG_GLOBAL: "/dev/null",
    CHECKOUT_BIN: checkout,
    FLYWHEEL_BIN: flywheel,
    CODE_AGENT_BIN: agent,
    CHECKOUTS_DIR: join(home, "work"),
    CHECKOUTS_STATE: join(home, "state"),
    AGENT_CONFIG: join(home, "config"),
    AGENT_STATE: join(home, "sessions"),
    AGENT_KEYCHAIN: "/usr/bin/false",
    OMP_BIN: "/usr/bin/false",
    ISSUES_HOME: join(home, "issues"),
  };
  const put = (path, text) => {
    mkdirSync(join(root, path, ".."), { recursive: true });
    writeFileSync(join(root, path), text);
  };
  // Inert test data. None of the project files is an executable.
  put(".omp/extensions/fixture.ts", "fixture extension input");
  put(".omp/tools/fixture.js", "fixture tool input");
  put(".omp/mcp.json", "{}");
  put(
    ".mcp.json",
    JSON.stringify({
      mcpServers: { fixture: { command: "/usr/bin/false", args: ["private-fixture"] } },
    }),
  );
  put("src/test.txt", "original");
  const run = (bin, ...args) =>
    spawnSync(bin, args, { cwd: root, env, encoding: "utf8", timeout: 30000 });
  const ok = (bin, ...args) => {
    const r = run(bin, ...args);
    assert.equal(r.status, 0, String(r.error || r.stderr || r.stdout));
    return r.stdout;
  };
  ok("git", "init", "-q");
  return { home, root, env, run, ok, put };
}

test("project checks parent inputs without launching chat or disclosing config", (t) => {
  const { root, env, ok } = fixture(t);
  symlinkSync("/dev/null", join(root, ".cursor"));
  const report = ok(agent, "project", "--dir", "src");
  for (const path of [".omp/extensions", ".omp/tools", ".mcp.json", ".omp/mcp.json"])
    assert.ok(report.includes(path), report);
  assert.match(report, /\.cursor\/mcp.json" \(link\)/);
  assert.doesNotMatch(report, /private-fixture|\/usr\/bin\/false/);
  assert.equal(existsSync(env.AGENT_STATE), false);
  assert.equal(existsSync(env.AGENT_CONFIG), false);
});

function snapshot(dir) {
  return readdirSync(dir)
    .sort()
    .map((name) => [name, readFileSync(join(dir, name))]);
}

test("Blood Terminal, Issues and an OVNFS copy agree on Flywheel without changing the ledger", (t) => {
  const { root, env, ok, run, put } = fixture(t);
  ok(flywheel, "init", "--prefix", "fx");
  ok(flywheel, "create", "Keep the worker isolated", "--silent");
  const ledger = join(root, ".beads");
  const before = snapshot(ledger);
  ok("git", "add", "--", "src/test.txt", ".omp", ".mcp.json");
  ok(
    "git",
    "-c",
    "user.name=Fixture",
    "-c",
    "user.email=test@example.invalid",
    "commit",
    "-qm",
    "fixture",
  );
  const shell = readFileSync(new URL("../term/bt_agents.blood", import.meta.url), "utf8");
  const command = shell.match(/^bt-project\(\) .*$/m)[0];
  const local = ok("/bin/bash", "--noprofile", "--norc", "-c", command + "\nbt-project --next");
  assert.match(local, /Keep the worker isolated/);
  if (existsSync("/bin/zsh")) {
    const zsh = ok("/bin/zsh", "-f", "-c", command + "\nbt-project --next");
    assert.equal(zsh, local);
  }
  ok(issues, "watch", "fixture/project", "--dir", root);
  const watched = ok(issues, "project", "fixture/project", "--next");
  assert.match(watched, /Isolated job/);
  assert.match(watched, /Keep the worker isolated/);
  assert.doesNotMatch(watched, /private-fixture/);
  const copy = JSON.parse(
    ok(checkout, "--json", "new", root, "--copy", "--name", "isolated", "--rev", "HEAD"),
  ).checkout.path;
  writeFileSync(join(copy, "src/test.txt"), "copy");
  assert.equal(readFileSync(join(root, "src/test.txt"), "utf8"), "original");
  assert.match(ok(checkout, "diff", "isolated", "--patch"), /\+copy/);
  const attached = ok(agent, "project", "--dir", copy, "--next");
  assert.match(attached, /Checkout source/);
  assert.match(attached, /Keep the worker isolated/);
  // A fork made below the copy root should still identify the original project.
  const fork = JSON.parse(
    ok(checkout, "--json", "new", join(copy, "src"), "--copy", "--name", "fork"),
  ).checkout.path;
  const nested = ok(agent, "project", "--dir", join(fork, "src"), "--next");
  assert.ok(nested.includes("Checkout source  " + JSON.stringify(root)), nested);
  assert.ok(nested.includes(join(fork, ".omp/tools")), nested);
  assert.match(nested, /Keep the worker isolated/);
  assert.doesNotMatch(nested, /private-fixture/);
  // A different repository with the same basename must never inherit this ledger.
  const other = join(root, "isolated");
  mkdirSync(join(other, ".git"), { recursive: true });
  const detached = run(agent, "project", "--dir", other, "--next");
  assert.notEqual(detached.status, 0);
  assert.match(detached.stderr, /no regular project ledger/);
  // Point at a genuinely different ledger so ignoring the override cannot pass.
  put("isolated/.beads/issues.jsonl", "");
  env.BEADS_DIR = join(other, ".beads");
  ok(flywheel, "create", "Explicitly selected task", "--silent");
  const pinned = snapshot(env.BEADS_DIR);
  const explicit = ok(agent, "project", "--dir", copy, "--next");
  assert.match(explicit, /Explicitly selected task/);
  assert.doesNotMatch(explicit, /Keep the worker isolated/);
  assert.deepEqual(snapshot(env.BEADS_DIR), pinned);
  assert.deepEqual(snapshot(ledger), before);
  assert.equal(existsSync(env.AGENT_STATE), false);
});

test("a linked ledger is refused before Flywheel is called", (t) => {
  const { root, env, run, put } = fixture(t);
  put("elsewhere/issues.jsonl", "private-fixture");
  symlinkSync("elsewhere", join(root, ".beads"));
  env.FLYWHEEL_BIN = "/usr/bin/false";
  const result = run(agent, "project", "--next");
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /expected a local ledger directory/);
  assert.doesNotMatch(result.stderr, /private-fixture/);
});

test("a real ledger directory cannot redirect its policy to a linked file", (t) => {
  const { root, env, run, put } = fixture(t);
  put(".beads/issues.jsonl", "");
  put("elsewhere/policy.yaml", "private-fixture");
  symlinkSync("../elsewhere/policy.yaml", join(root, ".beads/policy.yaml"));
  env.FLYWHEEL_BIN = "/usr/bin/false";
  const result = run(agent, "project", "--next");
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /refusing linked or special ledger input policy\.yaml/);
  assert.doesNotMatch(result.stderr, /private-fixture/);
});
