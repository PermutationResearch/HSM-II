import test from "node:test";
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve } from "node:path";

import { issueFromShow, revisionFingerprint } from "./lib/bead-fingerprint.mjs";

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

test("dependency add rejects a cycle before mutating the ledger", () => {
  const cwd = createWorkspace();
  try {
    const first = createIssue(cwd, "first");
    const second = createIssue(cwd, "second");
    const third = createIssue(cwd, "third");
    br(cwd, ["dep", "add", first, second, "--type", "blocks"]);
    br(cwd, ["dep", "add", second, third, "--type", "blocks"]);

    const result = wrapper(cwd, ["dep", "add", third, first, "--type", "blocks", "--json"]);

    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /would create dependency cycle/i);
    assert.deepEqual(dependencies(cwd, third), []);
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
});

test("cycle validation fails closed when JSONL diverges from the database", () => {
  const cwd = createWorkspace();
  try {
    const first = createIssue(cwd, "first");
    const second = createIssue(cwd, "second");
    const third = createIssue(cwd, "third");
    br(cwd, ["dep", "add", first, second, "--type", "blocks"]);
    br(cwd, ["dep", "add", second, third, "--type", "blocks"]);
    const jsonlPath = resolve(cwd, ".beads/issues.jsonl");
    const stale = readFileSync(jsonlPath, "utf8")
      .split(/\r?\n/)
      .filter(Boolean)
      .map((line) => {
        const issue = JSON.parse(line);
        delete issue.dependencies;
        return JSON.stringify(issue);
      })
      .join("\n");
    writeFileSync(jsonlPath, `${stale}\n`);

    const result = wrapper(cwd, ["dep", "add", third, first, "--type", "blocks", "--json"]);

    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /dependency snapshot is divergent/i);
    assert.equal(dependencies(cwd, first).length, 1);
    assert.equal(dependencies(cwd, second).length, 1);
    assert.deepEqual(dependencies(cwd, third), []);
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
});

test("governed mutation lock serializes validation with dependency writes", () => {
  const cwd = createWorkspace();
  try {
    const dependent = createIssue(cwd, "dependent");
    const blocker = createIssue(cwd, "blocker");
    const lockPath = resolve(cwd, ".beads/br-governed.lock");
    mkdirSync(lockPath, { mode: 0o700 });
    writeFileSync(
      resolve(lockPath, "owner.json"),
      `${JSON.stringify({ pid: process.pid, token: "test-owner" })}\n`,
      { mode: 0o600 },
    );

    const result = wrapper(cwd, ["dep", "add", dependent, blocker, "--type", "blocks", "--json"]);

    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /another governed mutation/i);
    assert.deepEqual(dependencies(cwd, dependent), []);
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
});

test("governed mutations reject explicit database selection", () => {
  const cwd = createWorkspace();
  try {
    const dependent = createIssue(cwd, "dependent");
    const blocker = createIssue(cwd, "blocker");

    const result = wrapper(cwd, [
      "--db", resolve(cwd, ".beads/beads.db"),
      "dep", "add", dependent, blocker, "--type", "blocks", "--json",
    ]);

    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /explicit workspace selection is not supported/i);
    assert.deepEqual(dependencies(cwd, dependent), []);
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
});

test("governed mutations reject JSONL-only mode", () => {
  const cwd = createWorkspace();
  try {
    const dependent = createIssue(cwd, "dependent");
    const blocker = createIssue(cwd, "blocker");

    const result = wrapper(cwd, [
      "--no-db", "dep", "add", dependent, blocker, "--type", "blocks", "--json",
    ]);

    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /explicit workspace selection is not supported/i);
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

function showIssue(cwd, id) {
  return issueFromShow(JSON.parse(br(cwd, ["show", id, "--json"])));
}

test("--if-revision applies a write when the Bead still has the read revision", () => {
  const cwd = createWorkspace();
  try {
    const issue = createIssue(cwd, "guarded");
    const revision = revisionFingerprint(showIssue(cwd, issue));

    const result = wrapper(cwd, ["update", issue, "--claim", "--actor", "exec", "--if-revision", revision, "--json"]);

    assert.equal(result.status, 0, result.stderr || result.stdout);
    const after = showIssue(cwd, issue);
    assert.equal(after.status, "in_progress");
    assert.equal(after.assignee, "exec");
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
});

test("--if-revision refuses a write after a concurrent edit and reports the conflict", () => {
  const cwd = createWorkspace();
  try {
    const issue = createIssue(cwd, "guarded");
    const revision = revisionFingerprint(showIssue(cwd, issue));
    br(cwd, ["comments", "add", issue, "landed first"]);

    const result = wrapper(cwd, ["update", issue, "--claim", "--actor", "exec", "--if-revision", revision, "--json"]);

    assert.equal(result.status, 5, result.stderr || result.stdout);
    const conflict = JSON.parse(result.stderr.split("\n").find((line) => line.includes("revision_conflict")));
    assert.equal(conflict.bead_id, issue);
    assert.equal(conflict.expected, revision);
    assert.equal(conflict.actual, revisionFingerprint(showIssue(cwd, issue)));
    assert.equal(showIssue(cwd, issue).status, "open", "the refused claim must not land");
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
});

test("--if-revision on a missing Bead is a conflict, not a wrapper error", () => {
  const cwd = createWorkspace();
  try {
    const result = wrapper(cwd, ["close", "guard-missing", "--reason", "x", "--if-revision", "0".repeat(64), "--json"]);

    assert.equal(result.status, 5, result.stderr || result.stdout);
    assert.match(result.stderr, /"actual":null/);
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
});

test("revision guard flags are validated and never reach br", () => {
  const cwd = createWorkspace();
  try {
    const issue = createIssue(cwd, "guarded");
    const revision = revisionFingerprint(showIssue(cwd, issue));

    const both = wrapper(cwd, ["update", issue, "--claim", "--if-revision", revision, "--unconditional"]);
    assert.equal(both.status, 4);
    assert.match(both.stderr, /mutually exclusive/);

    const malformed = wrapper(cwd, ["update", issue, "--claim", "--if-revision", "abc"]);
    assert.equal(malformed.status, 4);
    assert.match(malformed.stderr, /SHA-256/);

    const onRead = wrapper(cwd, ["show", issue, "--if-revision", revision]);
    assert.equal(onRead.status, 4);
    assert.match(onRead.stderr, /only to governed mutations/);

    const misplaced = wrapper(cwd, ["update", "--claim", issue, "--if-revision", revision]);
    assert.equal(misplaced.status, 4);
    assert.match(misplaced.stderr, /immediately after/);

    const explicit = wrapper(cwd, ["update", issue, "--claim", "--actor", "exec", "--unconditional", "--json"]);
    assert.equal(explicit.status, 0, explicit.stderr || explicit.stdout);
    assert.equal(showIssue(cwd, issue).status, "in_progress");
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
});

test("repository agent policy routes Beads mutations through the wrapper", () => {
  const policy = readFileSync(resolve(REPO, "AGENTS.md"), "utf8");
  assert.match(policy, /node scripts\/br-governed\.mjs/);
  assert.match(policy, /raw `br`.*read-only/i);
});
