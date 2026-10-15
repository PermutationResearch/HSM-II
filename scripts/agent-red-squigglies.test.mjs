import test from "node:test";
import assert from "node:assert/strict";
import { chmodSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve } from "node:path";
import { execFileSync, spawnSync } from "node:child_process";

const REPO = resolve(import.meta.dirname, "..");
const SCRIPT = resolve(REPO, "scripts/agent-red-squigglies.sh");
const REQUIRED_TEST_IDS = [
  "first-run-title",
  "create-company",
  "choose-model",
  "model-choice-openrouter",
  "model-choice-ollama",
  "run-proof-demo",
  "success-checklist",
  "trust-summary",
  "latest-proof-output",
];

function withFakeTypecheck(body, run) {
  const dir = mkdtempSync(resolve(tmpdir(), "agent-red-squigglies-tsc-"));
  const fake = resolve(dir, "typecheck");
  writeFileSync(fake, `#!/usr/bin/env bash\n${body}\n`);
  chmodSync(fake, 0o700);
  try {
    return run(fake);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

function runRedSquigglies(evidencePath) {
  return withFakeTypecheck("exit 0", (typecheck) =>
    execFileSync("bash", [SCRIPT], {
      cwd: REPO,
      encoding: "utf8",
      env: {
        ...process.env,
        AGENT_RED_SQUIGGLES_CHANGED_FILES:
          "web/company-console/app/components/workspace/FirstRunOnboarding.tsx\nweb/company-console/scripts/product-surface-contract.test.mjs",
        AGENT_BROWSER_HARNESS_EVIDENCE: evidencePath,
        HSM_RED_SQUIGGLES_CONSOLE_TYPECHECK: typecheck,
      },
    }),
  );
}

function runConsoleTypecheck(changedFiles, typecheckBody) {
  return withFakeTypecheck(typecheckBody, (typecheck) =>
    execFileSync("bash", [SCRIPT], {
      cwd: REPO,
      encoding: "utf8",
      env: {
        ...process.env,
        AGENT_RED_SQUIGGLES_CHANGED_FILES: changedFiles,
        HSM_RED_SQUIGGLES_CONSOLE_TYPECHECK: typecheck,
      },
    }),
  );
}

function runBeadsRedSquigglies(doctorChecks, verifierStatus = 0) {
  const dir = mkdtempSync(resolve(tmpdir(), "agent-red-squigglies-beads-"));
  const fakeBr = resolve(dir, "br");
  const fakeVerifier = resolve(dir, "verify-ranking");
  writeFileSync(
    fakeBr,
    `#!/usr/bin/env bash\nprintf '%s\\n' '${JSON.stringify({ ok: false, checks: doctorChecks })}'\n`,
  );
  chmodSync(fakeBr, 0o700);
  writeFileSync(fakeVerifier, `#!/usr/bin/env bash\nexit ${verifierStatus}\n`);
  chmodSync(fakeVerifier, 0o700);
  try {
    return execFileSync("bash", [SCRIPT], {
      cwd: REPO,
      encoding: "utf8",
      env: {
        ...process.env,
        AGENT_RED_SQUIGGLES_CHANGED_FILES: ".beads/issues.jsonl",
        HSM_RED_SQUIGGLES_BR: fakeBr,
        HSM_BEADS_RANKING_VERIFIER: fakeVerifier,
      },
    });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

function writeEvidence(path, overrides = {}) {
  writeFileSync(
    path,
    `${JSON.stringify(
      {
        passed: true,
        route: "http://127.0.0.1:3050/workspace/start",
        generatedAt: new Date().toISOString(),
        testIds: REQUIRED_TEST_IDS,
        ...overrides,
      },
      null,
      2,
    )}\n`,
  );
}

test("red-squigglies keeps browser harness warning when evidence is missing", () => {
  const output = runRedSquigglies(resolve(tmpdir(), "missing-company-os-first-run-smoke.json"));

  assert.match(output, /Run the browser harness smoke/);
  assert.match(output, /1 warning/);
});

test("red-squigglies accepts fresh first-run browser harness evidence", () => {
  const dir = mkdtempSync(resolve(tmpdir(), "agent-red-squigglies-"));
  const evidence = resolve(dir, "company-os-first-run-smoke.json");

  try {
    writeEvidence(evidence);
    const output = runRedSquigglies(evidence);

    assert.doesNotMatch(output, /Run the browser harness smoke/);
    assert.match(output, /PASS/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("red-squigglies rejects incomplete browser harness evidence", () => {
  const dir = mkdtempSync(resolve(tmpdir(), "agent-red-squigglies-"));
  const evidence = resolve(dir, "company-os-first-run-smoke.json");

  try {
    writeEvidence(evidence, { testIds: REQUIRED_TEST_IDS.filter((id) => id !== "trust-summary") });
    const output = runRedSquigglies(evidence);

    assert.match(output, /Run the browser harness smoke/);
    assert.match(output, /1 warning/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("red-squigglies accepts legacy dependency warnings when live ranking agrees", () => {
  const output = runBeadsRedSquigglies([
    { name: "dep.dead_closed_blocking_edges", status: "warn" },
    { name: "dep.fully_unblocked_open", status: "warn" },
  ]);

  assert.match(output, /PASS/);
});

test("red-squigglies warns when dependency evidence and ranking disagree", () => {
  const output = runBeadsRedSquigglies([
    { name: "dep.dead_closed_blocking_edges", status: "warn" },
    { name: "dep.fully_unblocked_open", status: "warn" },
  ], 1);

  assert.match(output, /verify-beads-ranking-consistency\.mjs/);
  assert.match(output, /1 warning/);
});

test("red-squigglies keeps merge-anchor warnings actionable", () => {
  const output = runBeadsRedSquigglies([
    { name: "base_jsonl.missing_post_flush", status: "warn" },
  ]);

  assert.match(output, /node scripts\/br-governed\.mjs repair --json/);
  assert.match(output, /1 warning/);
});

test("red-squigglies accepts a governed Beads ledger postcondition", () => {
  const output = runBeadsRedSquigglies([
    { name: "dep.dead_closed_blocking_edges", status: "ok" },
    { name: "dep.fully_unblocked_open", status: "ok" },
    { name: "base_jsonl.missing_post_flush", status: "ok" },
  ]);

  assert.match(output, /PASS/);
});

test("NUL byte in a changed text file squiggles (hsm-invariant-grep-ratchets-sqeo)", () => {
  const dir = mkdtempSync(resolve(tmpdir(), "agent-red-squigglies-nul-"));
  const corrupted = resolve(dir, "corrupted.rs");
  writeFileSync(corrupted, Buffer.from("fn main() {\u0000}\n", "binary"));
  try {
    const output = execFileSync("bash", [SCRIPT], {
      cwd: REPO,
      encoding: "utf8",
      env: {
        ...process.env,
        AGENT_RED_SQUIGGLES_CHANGED_FILES: corrupted,
      },
    });
    assert.match(output, /NUL byte \(0x00\)/);
    assert.match(output, /1 warning/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("clean text file does not squiggle for NUL", () => {
  const dir = mkdtempSync(resolve(tmpdir(), "agent-red-squigglies-nul-"));
  const clean = resolve(dir, "clean.rs");
  writeFileSync(clean, "fn main() {}\n");
  try {
    const output = execFileSync("bash", [SCRIPT], {
      cwd: REPO,
      encoding: "utf8",
      env: {
        ...process.env,
        AGENT_RED_SQUIGGLES_CHANGED_FILES: clean,
      },
    });
    assert.match(output, /PASS/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("Console type error squiggles with the tsc diagnostic", () => {
  const output = runConsoleTypecheck(
    "web/company-console/tsconfig.json",
    "echo \"app/lib/hsm-queries.ts(42,7): error TS2531: Object is possibly 'null'.\"; exit 2",
  );

  assert.match(output, /Console typecheck failed/);
  assert.match(output, /error TS2531/, "the tsc diagnostic must reach the agent");
  assert.match(output, /1 warning/);
});

test("clean Console typecheck stays silent", () => {
  const output = runConsoleTypecheck("web/company-console/tsconfig.json", "exit 0");

  assert.match(output, /PASS/);
});

test("Console typecheck does not run for changes tsc never reads", () => {
  const output = runConsoleTypecheck(
    "web/company-console/scripts/product-surface-contract.test.mjs\ndocs/company-os/README.md",
    "echo 'error TS9999: must not run'; exit 2",
  );

  assert.match(output, /PASS/);
});

test("stale eval-scheduler heartbeat squiggles (hsm-scheduled-workflow-health-alarm-1ss)", () => {
  const dir = mkdtempSync(resolve(tmpdir(), "agent-red-squigglies-hb-"));
  const heartbeat = resolve(dir, "heartbeat");
  writeFileSync(heartbeat, String(Math.floor(Date.now() / 1000) - 4 * 86400));
  try {
    const output = execFileSync("bash", [SCRIPT], {
      cwd: REPO,
      encoding: "utf8",
      env: {
        ...process.env,
        AGENT_RED_SQUIGGLES_CHANGED_FILES: "target/hb-fixture-probe.txt",
        HSM_EVAL_SCHEDULER_HEARTBEAT: heartbeat,
      },
    });
    assert.match(output, /eval_scheduler heartbeat is 4 day\(s\) old/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("fresh eval-scheduler heartbeat stays silent", () => {
  const dir = mkdtempSync(resolve(tmpdir(), "agent-red-squigglies-hb-"));
  const heartbeat = resolve(dir, "heartbeat");
  writeFileSync(heartbeat, String(Math.floor(Date.now() / 1000)));
  try {
    const output = execFileSync("bash", [SCRIPT], {
      cwd: REPO,
      encoding: "utf8",
      env: {
        ...process.env,
        AGENT_RED_SQUIGGLES_CHANGED_FILES: "target/hb-fixture-probe.txt",
        HSM_EVAL_SCHEDULER_HEARTBEAT: heartbeat,
      },
    });
    assert.match(output, /PASS/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

// changedFiles "\n" is a non-empty override that lists no files: the clean
// tree a merge leaves behind, without depending on this checkout's git state.
function runWithMigrations(files, { changedFiles = "target/migration-fixture-probe.txt", args = [] } = {}) {
  const dir = mkdtempSync(resolve(tmpdir(), "agent-red-squigglies-migrations-"));
  for (const name of files) writeFileSync(resolve(dir, name), "SELECT 1;\n");
  try {
    return execFileSync("bash", [SCRIPT, ...args], {
      cwd: REPO,
      encoding: "utf8",
      env: {
        ...process.env,
        AGENT_RED_SQUIGGLES_CHANGED_FILES: changedFiles,
        HSM_RED_SQUIGGLES_MIGRATIONS_DIR: dir,
      },
    });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

test("duplicate migration version squiggles even when migrations/ is not in the diff", () => {
  const output = runWithMigrations([
    "20261001100000__human_only_decisions.sql",
    "20261001100000__trigger_delivery_state.sql",
  ]);
  assert.match(output, /duplicate migration version 20261001100000/);
});

function runBeadCitationCheck(noteText, citeBody, strict = false) {
  const dir = mkdtempSync(resolve(tmpdir(), "agent-red-squigglies-cite-"));
  const note = resolve(dir, "lessons.md");
  const fake = resolve(dir, "bead-cite");
  writeFileSync(note, noteText);
  writeFileSync(fake, `#!/usr/bin/env bash\n${citeBody}\n`);
  chmodSync(fake, 0o700);
  try {
    return spawnSync("bash", [SCRIPT, ...(strict ? ["--strict"] : [])], {
      cwd: REPO,
      encoding: "utf8",
      env: { ...process.env, AGENT_RED_SQUIGGLES_CHANGED_FILES: note, HSM_RED_SQUIGGLES_BEAD_CITE: fake },
    });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

test("a stale Bead citation in a changed note is a warning, and fails only under --strict", () => {
  const stale = 'echo "lessons.md:3: stale bead:hsm-x@0123456789ab — now bead:hsm-x@ba9876543210 (open)"; exit 1';
  const note = "- **Source bead:** bead:hsm-x@0123456789ab\n";

  const relaxed = runBeadCitationCheck(note, stale);
  assert.equal(relaxed.status, 0, relaxed.stderr);
  assert.match(relaxed.stdout, /Cited Bead changed since the citation.*stale bead:hsm-x@0123456789ab/);

  const strict = runBeadCitationCheck(note, stale, true);
  assert.equal(strict.status, 1);
});

test("notes without Bead citations never invoke the citation check", () => {
  const result = runBeadCitationCheck("No citations here.\n", "echo invoked; exit 2");
  assert.doesNotMatch(result.stdout, /citation/i);
});

test("distinct migration versions stay silent", () => {
  const output = runWithMigrations([
    "20261001100000__human_only_decisions.sql",
    "20261006010000__trigger_delivery_state.sql",
  ]);
  assert.doesNotMatch(output, /duplicate migration version/);
});

test("duplicate migration version squiggles on a clean tree after a merge", () => {
  const output = runWithMigrations(
    ["20261001100000__human_only_decisions.sql", "20261001100000__trigger_delivery_state.sql"],
    { changedFiles: "\n" },
  );
  assert.match(output, /duplicate migration version 20261001100000/);
  assert.match(output, /1 warning/);
});

test("--strict fails a clean tree that has a duplicate migration version", () => {
  assert.throws(
    () =>
      runWithMigrations(
        ["20261001100000__human_only_decisions.sql", "20261001100000__trigger_delivery_state.sql"],
        { changedFiles: "\n", args: ["--strict"] },
      ),
    (error) => error.status === 1 && /duplicate migration version/.test(error.stdout),
  );
});

test("a clean tree with distinct migration versions still reports no changed files", () => {
  const output = runWithMigrations(
    ["20261001100000__human_only_decisions.sql", "20261006010000__trigger_delivery_state.sql"],
    { changedFiles: "\n" },
  );
  assert.match(output, /no changed files/);
  assert.doesNotMatch(output, /warning/);
});
