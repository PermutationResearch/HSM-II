import test from "node:test";
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve } from "node:path";

const CITE = resolve(import.meta.dirname, "bead-cite.mjs");
const GATES = resolve(import.meta.dirname, "beads-verification-gates.mjs");
const REAL_BR = execFileSync("command", ["-v", "br"], { encoding: "utf8", shell: true }).trim();

function ledger() {
  const cwd = mkdtempSync(resolve(tmpdir(), "bead-cite-"));
  const br = (args) => {
    const result = spawnSync(REAL_BR, args, { cwd, encoding: "utf8" });
    assert.equal(result.status, 0, result.stderr || result.stdout);
    return result.stdout.trim();
  };
  br(["init", "--prefix", "cite"]);
  const cite = (args) => spawnSync(process.execPath, [CITE, ...args, "--ledger", cwd], { encoding: "utf8" });
  const note = (text) => {
    const file = resolve(cwd, "lessons.md");
    writeFileSync(file, text);
    return file;
  };
  return { cwd, br, cite, note, cleanup: () => rmSync(cwd, { recursive: true, force: true }) };
}

test("a fresh citation checks as current", () => {
  const l = ledger();
  try {
    const id = l.br(["create", "source of a lesson", "--silent"]);
    const cited = l.cite(["cite", id]);
    assert.equal(cited.status, 0, cited.stderr);
    const token = cited.stdout.trim();
    assert.match(token, new RegExp(`^bead:${id}@[0-9a-f]{12}$`));

    const checked = l.cite(["check", l.note(`- **Source bead:** ${token}\n`), "--json"]);

    assert.equal(checked.status, 0, checked.stdout + checked.stderr);
    assert.equal(JSON.parse(checked.stdout).citations, 1);
  } finally {
    l.cleanup();
  }
});

test("rewording the Bead makes its citation stale; comments and reassignment do not", () => {
  const l = ledger();
  try {
    const id = l.br(["create", "source of a lesson", "--silent"]);
    const token = l.cite(["cite", id]).stdout.trim();
    const file = l.note(`Lesson body.\n\n- **Source bead:** ${token}\n`);

    l.br(["comments", "add", id, "progress note"]);
    l.br(["update", id, "--assignee", "someone-else"]);
    assert.equal(l.cite(["check", file]).status, 0, "comment and assignee churn must not invalidate a citation");

    l.br(["update", id, "--acceptance-criteria", "a different bar"]);
    const checked = l.cite(["check", file, "--json"]);

    assert.equal(checked.status, 1);
    const [flagged] = JSON.parse(checked.stdout).flagged;
    assert.equal(flagged.state, "stale");
    assert.equal(flagged.line, 3);
    assert.notEqual(flagged.current_token, token);
  } finally {
    l.cleanup();
  }
});

test("a citation of a Bead the ledger lacks is missing, while an unreadable ledger is an error", () => {
  const l = ledger();
  const empty = mkdtempSync(resolve(tmpdir(), "bead-cite-no-ledger-"));
  try {
    const file = l.note("- **Source bead:** bead:cite-zzz@0123456789ab\n");

    const missing = l.cite(["check", file, "--json"]);
    assert.equal(missing.status, 1);
    assert.equal(JSON.parse(missing.stdout).flagged[0].state, "missing");

    const unreadable = spawnSync(process.execPath, [CITE, "check", file, "--ledger", empty], { encoding: "utf8" });
    assert.equal(unreadable.status, 2, unreadable.stdout + unreadable.stderr);
  } finally {
    l.cleanup();
    rmSync(empty, { recursive: true, force: true });
  }
});

test("e-mail addresses and bare id@hex text are not citations", () => {
  const l = ledger();
  try {
    const file = l.note("ops@deadbeef1234.com and cite-abc@0123456789ab are prose.\n");
    const checked = l.cite(["check", file, "--json"]);
    assert.equal(checked.status, 0);
    assert.equal(JSON.parse(checked.stdout).citations, 0);
  } finally {
    l.cleanup();
  }
});

test("a recorded gate verdict names the Bead version it judged", () => {
  const l = ledger();
  try {
    writeFileSync(
      resolve(l.cwd, ".beads/policy.yaml"),
      'workflow:\n  gates:\n    "open -> closed":\n      require_if:\n        - label: verified\n          gate: suite\n',
    );
    const id = l.br(["create", "gated work", "--silent"]);
    l.br(["label", "add", id, "verified"]);
    const token = l.cite(["cite", id]).stdout.trim();

    const recorded = spawnSync(process.execPath, [
      GATES, "record", id, "--gate", "suite", "--status", "pass", "--provider", "test", "--evidence", "suite.log",
    ], { encoding: "utf8", env: { ...process.env, HSM_BEAD_LEDGER_DIR: l.cwd } });

    assert.equal(recorded.status, 0, recorded.stdout + recorded.stderr);
    assert.match(l.br(["gate", "list", id, "--robot"]), new RegExp(`${token} \\| evidence: suite\\.log`));
  } finally {
    l.cleanup();
  }
});
