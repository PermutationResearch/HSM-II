/**
 * A finished chat turn's outcome lives in Company OS (the agent run row and
 * the task note), not in the agent. These tests pin that a failed write is
 * reported as a failure instead of being assumed to have landed.
 *
 * Run: node --disable-warning=ExperimentalWarning --experimental-strip-types \
 *        --import ./scripts/register-tsconfig-paths.mjs --test scripts/agent-run-finalization.test.mjs
 */
import assert from "node:assert/strict";
import test from "node:test";

import { persistAgentRunFinalization, postTaskNote } from "../app/lib/agent-run-finalization.ts";

const UPSTREAM = "http://company-os.test";
const COMPANY_ID = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const RUN_ID = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
const TASK_ID = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";

function scriptedFetch(answers) {
  const calls = [];
  const fetchImpl = async (url, init) => {
    calls.push({ url, init });
    const next = answers[Math.min(calls.length - 1, answers.length - 1)];
    if (next instanceof Error) throw next;
    return new Response(null, { status: next });
  };
  return { calls, fetchImpl };
}

test("a run finalization that fails once is retried and lands", async () => {
  const { calls, fetchImpl } = scriptedFetch([503, 200]);
  const result = await persistAgentRunFinalization({
    upstream: UPSTREAM,
    companyId: COMPANY_ID,
    runId: RUN_ID,
    body: { status: "success", summary: "Invoice 42 marked paid." },
    fetchImpl,
  });
  assert.deepEqual(result, { ok: true });
  assert.equal(calls.length, 2, "one retry after the 503");
  assert.equal(calls[1].url, `${UPSTREAM}/api/company/companies/${COMPANY_ID}/agent-runs/${RUN_ID}`);
  assert.equal(calls[1].init.method, "PATCH");
  assert.equal(JSON.parse(calls[1].init.body).summary, "Invoice 42 marked paid.");
});

test("a run finalization Company OS keeps refusing is reported, not assumed", async () => {
  const { calls, fetchImpl } = scriptedFetch([500, 500]);
  const result = await persistAgentRunFinalization({
    upstream: UPSTREAM,
    companyId: COMPANY_ID,
    runId: RUN_ID,
    body: { status: "success", summary: "done" },
    fetchImpl,
  });
  assert.deepEqual(result, { ok: false, detail: "HTTP 500" });
  assert.equal(calls.length, 2, "bounded: one retry, then give up");
});

test("an unreachable Company OS is a failed finalization", async () => {
  const { fetchImpl } = scriptedFetch([new Error("connect ECONNREFUSED"), new Error("connect ECONNREFUSED")]);
  const result = await persistAgentRunFinalization({
    upstream: UPSTREAM,
    companyId: COMPANY_ID,
    runId: RUN_ID,
    body: {},
    fetchImpl,
  });
  assert.deepEqual(result, { ok: false, detail: "connect ECONNREFUSED" });
});

test("a task note answered with an error status is a failure", async () => {
  const { calls, fetchImpl } = scriptedFetch([422]);
  const result = await postTaskNote({
    upstream: UPSTREAM,
    taskId: TASK_ID,
    text: "Worker result: invoice 42 paid.",
    actor: "Finance",
    fetchImpl,
  });
  assert.deepEqual(result, { ok: false, detail: "HTTP 422" });
  assert.equal(calls[0].url, `${UPSTREAM}/api/company/tasks/${TASK_ID}/stigmergic-note`);
  assert.deepEqual(JSON.parse(calls[0].init.body), {
    text: "Worker result: invoice 42 paid.",
    actor: "Finance",
  });
});
