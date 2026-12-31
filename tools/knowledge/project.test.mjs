import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { projectPages } from "./project.mjs";

const installed = process.env.KNOWLEDGE_BIN_DIR;
const real = { skip: !installed && "Set KNOWLEDGE_BIN_DIR to a trusted Blood bin directory" };

function fixture(t) {
  const home = realpathSync.native(mkdtempSync(join(tmpdir(), "knowledge-")));
  const root = join(home, "local project");
  const binDir = installed || join(home, "bin");
  const env = {
    HOME: home,
    PATH: "/usr/bin:/bin:/usr/sbin:/sbin",
    GIT_CONFIG_NOSYSTEM: "1",
    GIT_CONFIG_GLOBAL: "/dev/null",
    CHECKOUTS_DIR: join(home, "work"),
    CHECKOUTS_STATE: join(home, "state"),
    ISSUES_HOME: join(home, "issues"),
    BEADS_DIR: join(home, "different-project"),
    OMP_BIN: "/usr/bin/false",
    AGENT_KEYCHAIN: "/usr/bin/false",
  };
  const before = process.env;
  process.env = env;
  t.after(() => {
    process.env = before;
    rmSync(home, { recursive: true, force: true });
  });
  mkdirSync(root);
  if (!installed) mkdirSync(binDir);
  const run = (tool, ...args) =>
    execFileSync(tool === "git" ? tool : join(binDir, tool), args, {
      cwd: root,
      env: { ...env, BEADS_DIR: join(root, ".beads") },
      encoding: "utf8",
      timeout: 30_000,
    }).trim();
  run("git", "init", "-q");
  const view = (options) => projectPages({ root, binDir, ...options });
  return { root, home, env, run, view };
}

test("ledger and workspace selection fail closed before invoking a tool", (t) => {
  const { root, view } = fixture(t);
  assert.deepEqual(projectPages({ root }), { roots: [root], pages: [] });
  for (const id of ["../a", "-h", "a..b", "a.html", "a.md", "a#b", "a\nb", "a/b", "UP", ""]) {
    assert.throws(() => view({ issueIds: [id] }), /Invalid Flywheel ID/);
  }
  assert.throws(() => view({ issueIds: ["a", "a"] }), /distinct/);
  assert.throws(() => view({ checkout: "../work" }), /Invalid checkout name/);
  assert.throws(() => view({ watch: "../other" }), /Invalid watched repository/);
  const ledger = join(root, ".beads");
  mkdirSync(ledger);
  writeFileSync(join(ledger, "issues.jsonl"), "");
  symlinkSync("/dev/null", join(ledger, "policy.yaml"));
  assert.throws(() => view({ issueIds: ["fx-123"] }), /Invalid Flywheel ledger/);
});

test(
  "Flywheel publishes selected IDs from the source ledger without exposing other data",
  real,
  (t) => {
    const { root, run, view } = fixture(t);
    run("flywheel", "init", "--prefix", "fx");
    const first = run(
      "flywheel",
      "create",
      "Review [link](hidden)",
      "--notes",
      "private notes",
      "--silent",
    );
    const second = run("flywheel", "create", "Patch fixtures", "--silent");
    const privateTitle = run("flywheel", "create", "Check /tmp/internal-note", "--silent");
    const pasted = run("flywheel", "create", "Investigate API_KEY=synthetic", "--silent");
    run("flywheel", "create", "unselected issue", "--silent");
    const ledger = join(root, ".beads");
    const snapshot = () =>
      readdirSync(ledger)
        .sort()
        .map((file) => [file, readFileSync(join(ledger, file))]);
    const before = snapshot();
    const { pages } = view({ issueIds: [second, first] });
    assert.deepEqual(
      pages.map((p) => p.route),
      ["/flywheel/" + second, "/flywheel/" + first],
    );
    assert.match(pages[0].markdown, /Patch fixtures/);
    assert.match(pages[0].markdown, /Status open\n- Priority P2/);
    assert.match(pages[1].markdown, /Review/);
    assert.doesNotMatch(
      JSON.stringify(pages),
      /private notes|unselected issue|\[link\]\(hidden\)|\/tmp\//,
    );
    const hidden = view({ issueIds: [privateTitle, pasted] }).pages;
    assert.doesNotMatch(JSON.stringify(hidden), /internal-note|synthetic/);
    for (const p of hidden) assert.match(p.markdown, /Title withheld/);
    assert.throws(() => view({ issueIds: [first.slice(3)] }));
    assert.deepEqual(snapshot(), before);
  },
);

test("OVNFS and RoboOMP authorize only a matching checkout and watched clone", real, (t) => {
  const { root, home, run, view, env } = fixture(t);
  // Inert, reviewed local launch inputs. No provider or live agent.
  for (const dir of ["extensions", "tools"]) {
    mkdirSync(join(root, ".omp", dir), { recursive: true });
    writeFileSync(join(root, ".omp", dir, "sample.js"), "// inert");
  }
  writeFileSync(
    join(root, ".mcp.json"),
    JSON.stringify({ mcpServers: { inert: { command: "/usr/bin/false" } } }),
  );
  run("git", "add", "--", ".omp", ".mcp.json");
  run(
    "git",
    "-c",
    "user.name=Fixture",
    "-c",
    "user.email=test@example.invalid",
    "commit",
    "-qm",
    "fixture",
  );
  const checkout = "sample",
    watch = "fixture/repo";
  const copy = JSON.parse(
    run("checkout", "--json", "new", root, "--copy", "--name", checkout, "--rev", "HEAD"),
  ).checkout.path;
  run("issues", "watch", watch, "--dir", root, "--check", "private-check");
  const record = join(env.CHECKOUTS_STATE, checkout, "record.json");
  const config = join(env.ISSUES_HOME, "config.json");
  const before = [readFileSync(record), readFileSync(config)];
  const { pages, roots } = view({ checkout, watch });
  assert.deepEqual(roots, [root, copy]);
  assert.deepEqual(
    pages.map((p) => p.route),
    ["/checkout", "/roboomp"],
  );
  assert.match(pages[0].markdown, /sample/);
  assert.match(pages[1].markdown, /fixture\/repo/);
  assert.doesNotMatch(
    JSON.stringify(pages),
    /\/tmp\/|private-check|\/usr\/bin|\.mcp\.json|\.omp\//,
  );
  for (const page of pages) {
    assert.match(page.markdown, /Review before running code/);
    assert.match(page.markdown, /OMP tools/);
    assert.match(page.markdown, /OMP extensions/);
    assert.match(page.markdown, /MCP configuration/);
  }
  assert.deepEqual([readFileSync(record), readFileSync(config)], before);
  const other = join(home, "unrelated");
  mkdirSync(join(other, ".git"), { recursive: true });
  assert.throws(() => view({ root: other, checkout }), /does not belong/);
  assert.throws(() => view({ root: other, watch }), /does not match/);
  assert.equal(existsSync(join(home, ".omp")), false);
});
