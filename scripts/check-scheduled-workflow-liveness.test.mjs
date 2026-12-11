// node --test scripts/check-scheduled-workflow-liveness.test.mjs
//
// The liveness alarm's own coverage (bead hsm-scheduled-workflow-health-alarm-1ss
// done-when arm 3: a liveness check that silently dies is the same bug).

import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, writeFileSync, rmSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";

const script = new URL("./check-scheduled-workflow-liveness.mjs", import.meta.url).pathname;
const NOW = "2026-08-04T12:00:00Z";

function run(fixture) {
  const dir = mkdtempSync(join(tmpdir(), "wf-liveness-"));
  const path = join(dir, "fixture.json");
  writeFileSync(path, JSON.stringify({ now: NOW, ...fixture }));
  try {
    const stdout = execFileSync("node", [script, "--fixture", path], { encoding: "utf8" });
    return { code: 0, output: stdout };
  } catch (error) {
    return { code: error.status, output: `${error.stdout}${error.stderr}` };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

const healthyRun = (hoursAgo, conclusion = "success") => ({
  id: 1,
  status: "completed",
  conclusion,
  run_started_at: new Date(Date.parse(NOW) - hoursAgo * 3600 * 1000).toISOString(),
});

test("successful runs inside the weekly period pass", () => {
  const { code, output } = run({
    "ci-cognitive-infra.yml": { workflow_runs: [healthyRun(185)] },
    "meta-harness.yml": { workflow_runs: [healthyRun(8)] },
  });
  assert.equal(code, 0);
  assert.match(output, /OK: 2 scheduled workflows/);
});

test("a weekly cron that stopped firing fails a day after its missed run", () => {
  const { code, output } = run({
    "ci-cognitive-infra.yml": { workflow_runs: [healthyRun(200)] },
    "meta-harness.yml": { workflow_runs: [healthyRun(2)] },
  });
  assert.equal(code, 1);
  assert.match(output, /ci-cognitive-infra\.yml: newest run started 200\.0h ago/);
  assert.match(output, /stopped firing/);
});

test("a cron that fires and fails still fails the alarm", () => {
  const { code, output } = run({
    "ci-cognitive-infra.yml": { workflow_runs: [healthyRun(3, "failure")] },
    "meta-harness.yml": { workflow_runs: [healthyRun(2)] },
  });
  assert.equal(code, 1);
  assert.match(output, /concluded 'failure'/);
});

test("a workflow with no runs at all fails as never-fired", () => {
  const { code, output } = run({
    "ci-cognitive-infra.yml": { workflow_runs: [] },
    "meta-harness.yml": { workflow_runs: [healthyRun(2)] },
  });
  assert.equal(code, 1);
  assert.match(output, /never fired/);
});

test("an in-progress newest run counts for liveness while health reads the last completed", () => {
  const { code } = run({
    "ci-cognitive-infra.yml": {
      workflow_runs: [
        { id: 3, status: "in_progress", conclusion: null, run_started_at: NOW },
        healthyRun(20),
      ],
    },
    "meta-harness.yml": { workflow_runs: [healthyRun(2)] },
  });
  assert.equal(code, 0);
});
