import test from "node:test";
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve } from "node:path";

const REPO = resolve(import.meta.dirname, "..");
const WRAPPER = resolve(REPO, "scripts/br-governed.mjs");

function run(command, args, cwd, options = {}) {
  return spawnSync(command, args, {
    cwd,
    encoding: "utf8",
    maxBuffer: 16 * 1024 * 1024,
    ...options,
  });
}

function br(cwd, args) {
  const result = run("br", args, cwd);
  assert.equal(result.status, 0, result.stderr || result.stdout);
  return result.stdout.trim();
}

function createWorkspace() {
  const cwd = mkdtempSync(resolve(tmpdir(), "br-governed-"));
  br(cwd, ["init", "--prefix", "guard"]);
  return cwd;
}

function createIssue(cwd, title) {
  return br(cwd, ["create", title, "--silent"]);
}

function dependencies(cwd, issue) {
  return JSON.parse(br(cwd, ["dep", "list", issue, "--json"]));
}

function wrapper(cwd, args) {
  return run(process.execPath, [WRAPPER, ...args], cwd, {
    env: { ...process.env, HSM_REAL_BR: execFileSync("command", ["-v", "br"], { encoding: "utf8", shell: true }).trim() },
  });
}

test("repair preserves satisfied dependency history and creates the merge anchor", () => {
  const cwd = createWorkspace();
  try {
    const dependent = createIssue(cwd, "dependent");
    const blocker = createIssue(cwd, "blocker");
    br(cwd, ["dep", "add", dependent, blocker, "--type", "blocks"]);
    br(cwd, ["close", blocker, "--reason", "done"]);

    const result = wrapper(cwd, ["repair", "--json"]);

    assert.equal(result.status, 0, result.stderr || result.stdout);
    assert.equal(dependencies(cwd, dependent).length, 1);
    assert.equal(
      readFileSync(resolve(cwd, ".beads/beads.base.jsonl"), "utf8"),
      readFileSync(resolve(cwd, ".beads/issues.jsonl"), "utf8"),
    );
    const payload = JSON.parse(result.stdout);
    assert.equal(payload.preserved_satisfied_blockers, 1);
    assert.equal(payload.anchor_updated, true);
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
});

test("dependency add rejects a closed blocking target", () => {
  const cwd = createWorkspace();
  try {
    const dependent = createIssue(cwd, "dependent");
    const blocker = createIssue(cwd, "closed blocker");
    br(cwd, ["close", blocker, "--reason", "done"]);

    const result = wrapper(cwd, ["dep", "add", dependent, blocker, "--type", "blocks", "--json"]);

    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /closed blocking target/i);
    assert.deepEqual(dependencies(cwd, dependent), []);
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
});

test("global option values cannot bypass closed-target rejection", () => {
  const cwd = createWorkspace();
  try {
    const dependent = createIssue(cwd, "dependent");
    const blocker = createIssue(cwd, "closed blocker");
    br(cwd, ["close", blocker, "--reason", "done"]);

    const result = wrapper(cwd, [
      "--actor", "close", "dep", "add", dependent, blocker, "--type", "blocks", "--json",
    ]);

    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /closed blocking target/i);
    assert.deepEqual(dependencies(cwd, dependent), []);
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
});

test("close preserves incoming prerequisite history and ready ranking", () => {
  const cwd = createWorkspace();
  try {
    const dependent = createIssue(cwd, "dependent");
    const blocker = createIssue(cwd, "blocker");
    br(cwd, ["dep", "add", dependent, blocker, "--type", "blocks"]);

    const result = wrapper(cwd, ["close", blocker, "--reason", "done", "--json"]);

    assert.equal(result.status, 0, result.stderr || result.stdout);
    assert.equal(dependencies(cwd, dependent).length, 1);
    const ready = JSON.parse(br(cwd, ["ready", "--json"]));
    assert.deepEqual(ready.map((issue) => issue.id), [dependent]);
    assert.equal(
      readFileSync(resolve(cwd, ".beads/beads.base.jsonl"), "utf8"),
      readFileSync(resolve(cwd, ".beads/issues.jsonl"), "utf8"),
    );
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
});

test("read-only commands do not mutate dependency history", () => {
  const cwd = createWorkspace();
  try {
    const dependent = createIssue(cwd, "dependent");
    const blocker = createIssue(cwd, "blocker");
    br(cwd, ["dep", "add", dependent, blocker, "--type", "blocks"]);
    br(cwd, ["close", blocker, "--reason", "done"]);

    const result = wrapper(cwd, ["ready", "--json"]);

    assert.equal(result.status, 0, result.stderr || result.stdout);
    assert.equal(dependencies(cwd, dependent).length, 1);
    assert.throws(() => readFileSync(resolve(cwd, ".beads/beads.base.jsonl")));
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
});

test("repository agent policy routes Beads mutations through the wrapper", () => {
  const policy = readFileSync(resolve(REPO, "AGENTS.md"), "utf8");
  assert.match(policy, /node scripts\/br-governed\.mjs/);
  assert.match(policy, /raw `br`.*read-only/i);
});
