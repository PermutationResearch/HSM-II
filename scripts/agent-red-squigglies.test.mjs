import test from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve } from "node:path";
import { execFileSync } from "node:child_process";

const REPO = resolve(import.meta.dirname, "..");
const SCRIPT = resolve(REPO, "scripts/agent-red-squigglies.sh");
const REQUIRED_TEST_IDS = [
  "first-run-title",
  "create-company",
  "choose-model",
  "model-choice-openrouter",
  "model-choice-ollama",
  "model-choice-ui-only",
  "run-proof-demo",
  "success-checklist",
  "trust-summary",
  "latest-proof-output",
];

function runRedSquigglies(evidencePath) {
  return execFileSync("bash", [SCRIPT], {
    cwd: REPO,
    encoding: "utf8",
    env: {
      ...process.env,
      AGENT_RED_SQUIGGLES_CHANGED_FILES:
        "web/company-console/app/components/workspace/FirstRunOnboarding.tsx\nweb/company-console/scripts/product-surface-contract.test.mjs",
      AGENT_BROWSER_HARNESS_EVIDENCE: evidencePath,
    },
  });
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
