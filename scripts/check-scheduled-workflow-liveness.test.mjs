// node --test scripts/check-scheduled-workflow-liveness.test.mjs
//
// The liveness alarm's own coverage (bead hsm-scheduled-workflow-health-alarm-1ss
// done-when arm 3: a liveness check that silently dies is the same bug).

import { test } from "node:test";
import assert from "node:assert/strict";
import { execFile, execFileSync } from "node:child_process";
import { createServer } from "node:http";
import { promisify } from "node:util";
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

test("cancelled PRs cannot mask the actual cron result", async () => {
  const server = createServer((req, response) => {
    const query = new URL(req.url, "http://localhost").searchParams;
    const now = new Date().toISOString();
    const cron = { ...healthyRun(0), event: "schedule", run_started_at: now };
    const pr = { ...cron, event: "pull_request", conclusion: "cancelled" };
    response.end(
      JSON.stringify({
        workflow_runs: query.get("event") === "schedule" ? [cron] : [pr, cron],
      }),
    );
  });
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  try {
    const { stdout } = await promisify(execFile)(process.execPath, [script], {
      env: {
        GITHUB_API_URL: `http://127.0.0.1:${server.address().port}`,
        GITHUB_TOKEN: "fixture",
        GITHUB_REPOSITORY: "test/repo",
      },
    });
    assert.match(stdout, /OK: 2 scheduled workflows/);
  } finally {
    await new Promise((resolve) => server.close(resolve));
  }
});

test("fresh successful runs pass", () => {
  const { code, output } = run({
    "ci-cognitive-infra.yml": { workflow_runs: [healthyRun(5)] },
    "meta-harness.yml": { workflow_runs: [healthyRun(8)] },
  });
  assert.equal(code, 0);
  assert.match(output, /OK: 2 scheduled workflows/);
});

test("a cron that stopped firing fails within two periods", () => {
  const { code, output } = run({
    "ci-cognitive-infra.yml": { workflow_runs: [healthyRun(40)] },
    "meta-harness.yml": { workflow_runs: [healthyRun(2)] },
  });
  assert.equal(code, 1);
  assert.match(output, /ci-cognitive-infra\.yml: newest run started 40\.0h ago/);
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

test("invalid timestamps and missing completed runs fail closed", () => {
  for (const change of [{ run_started_at: "bad" }, { status: "queued", conclusion: null }]) {
    assert.equal(
      run({
        "ci-cognitive-infra.yml": { workflow_runs: [{ ...healthyRun(2), ...change }] },
        "meta-harness.yml": { workflow_runs: [healthyRun(3)] },
      }).code,
      1,
    );
  }
});

test("only a verified same-head PR repair can address a fresh failed cognitive schedule", async (t) => {
  const head = "a".repeat(40);
  let sha = head;
  let result = "success";
  let broken = "lib-tests";
  let failingJob = "lib-tests";
  let state = "queued";
  let empty = true;
  const server = createServer((req, res) => {
    const { pathname, searchParams } = new URL(req.url, "http://localhost");
    if (pathname.endsWith("/1/jobs")) {
      res.end(
        JSON.stringify({
          jobs: [broken, "provider-credentials (openai)"].map((name) => ({
            name,
            conclusion: "failure",
          })),
        }),
      );
    } else if (pathname.endsWith("/2/jobs")) {
      if (empty) {
        state = "completed";
        empty = false;
        res.end(JSON.stringify({ jobs: [] }));
        return;
      }
      const jobs = [
        "provider-plan",
        "Cognitive runtime gate",
        "Live provider evaluations",
        "Offline correctness",
        "lib-tests",
      ].map((name) => ({
        name,
        status: "completed",
        conclusion: name === failingJob ? result : "success",
      }));
      res.end(JSON.stringify({ jobs }));
    } else if (searchParams.get("event") === "pull_request") {
      res.end(
        JSON.stringify({
          workflow_runs: [
            {
              id: 2,
              head_sha: sha,
              status: state,
              event: "pull_request",
              head_repository: { full_name: "test/repo" },
            },
          ],
        }),
      );
    } else {
      const conclusion = pathname.includes("ci-cognitive") ? "failure" : "success";
      res.end(
        JSON.stringify({
          workflow_runs: [
            {
              ...healthyRun(1, conclusion),
              run_started_at: new Date(Date.now() - 3600000).toISOString(),
            },
          ],
        }),
      );
    }
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  t.after(() => server.close());
  const check = (event = "pull_request", repair = head) =>
    promisify(execFile)(process.execPath, [script], {
      env: {
        GITHUB_API_URL: `http://127.0.0.1:${server.address().port}`,
        GITHUB_TOKEN: "fixture",
        GITHUB_REPOSITORY: "test/repo",
        GITHUB_EVENT_NAME: event,
        COGNITIVE_REPAIR_HEAD: repair,
      },
    });
  const queued = await check();
  assert.match(queued.stdout, /Waiting for Cognitive runtime gate/);
  assert.match(queued.stdout, /Main still needs a successful schedule/);
  empty = true;
  await assert.rejects(check(), /PR repair run 2 .* lacks results for Cognitive runtime gate/);
  await assert.rejects(check("schedule"), /concluded 'failure'/);
  await assert.rejects(check("pull_request", ""), /concluded 'failure'/);
  sha = "b".repeat(40);
  await assert.rejects(check(), /concluded 'failure'/);
  sha = head;
  for (result of ["failure", "skipped", "cancelled"])
    await assert.rejects(check(), /concluded 'failure'/);
  failingJob = "Live provider evaluations";
  result = "failure";
  await assert.rejects(check(), /PR repair run 2 .*Live provider evaluations concluded 'failure'/);
  result = "success";
  broken = "nightly-lbug";
  await assert.rejects(check(), /concluded 'failure'/);
});
