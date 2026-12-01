/**
 * A chat turn's run is created by the Console before Company OS is asked to
 * execute the task. When that start is refused, the run must be closed with
 * the reason; left `running`, every later admission for the task refuses with
 * `running_execution`.
 *
 * Run: node --disable-warning=ExperimentalWarning --experimental-strip-types \
 *        --import ./scripts/register-tsconfig-paths.mjs --test scripts/worker-execute-start.test.mjs
 */
import assert from "node:assert/strict";
import test from "node:test";

import { startWorkerExecute } from "../app/lib/worker-execute-start.ts";

const UPSTREAM = "http://company-os.test";
const COMPANY_ID = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const RUN_ID = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
const TASK_ID = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
const RUN_URL = `${UPSTREAM}/api/company/companies/${COMPANY_ID}/agent-runs/${RUN_ID}`;

function scriptedFetch(answers) {
  const calls = [];
  const fetchImpl = async (url, init) => {
    calls.push({ url, init });
    const [status, body] = answers[Math.min(calls.length - 1, answers.length - 1)];
    return new Response(body ?? null, { status });
  };
  return { calls, fetchImpl };
}

function start(fetchImpl) {
  return startWorkerExecute({
    upstream: UPSTREAM,
    companyId: COMPANY_ID,
    taskId: TASK_ID,
    runId: RUN_ID,
    payload: { actor: "operator" },
    fetchImpl,
  });
}

test("a refused worker start closes the turn's run as an error with the reason", async () => {
  const refusal = JSON.stringify({
    error: "worker_environment_lease_unavailable",
    message: "browser provider is not configured",
  });
  const { calls, fetchImpl } = scriptedFetch([[424, refusal], [200]]);
  const result = await start(fetchImpl);

  assert.equal(result.ok, false);
  assert.equal(result.httpStatus, 424);
  assert.match(result.error, /browser provider is not configured/);
  assert.deepEqual(result.runSettled, { ok: true });

  const settle = calls.find((call) => call.url === RUN_URL);
  assert.ok(settle, "the run is PATCHed after the refused start");
  assert.equal(settle.init.method, "PATCH");
  const body = JSON.parse(settle.init.body);
  assert.equal(body.status, "error", "the run is terminal, not left running");
  assert.equal(body.expected_status, "running", "only a still-running run is closed");
  assert.equal(body.finished_at, true);
  assert.match(body.summary, /HTTP 424/);
  assert.match(body.summary, /browser provider is not configured/);
  assert.equal(body.meta.worker_start_failed, true);
});

test("a run Company OS will not close is reported, not assumed closed", async () => {
  const { fetchImpl } = scriptedFetch([[500, "failed to persist worker dispatch receipt"], [500], [500]]);
  const result = await start(fetchImpl);
  assert.equal(result.ok, false);
  assert.equal(result.httpStatus, 500);
  assert.deepEqual(result.runSettled, { ok: false, detail: "HTTP 500" });
});

test("an accepted worker start leaves the run alone", async () => {
  const { calls, fetchImpl } = scriptedFetch([[202, JSON.stringify({ run_id: RUN_ID })]]);
  const result = await start(fetchImpl);
  assert.equal(result.ok, true);
  assert.equal(calls.length, 1, "no run PATCH on success");
  assert.equal(calls[0].url, `${UPSTREAM}/api/company/tasks/${TASK_ID}/execute-worker`);
});
