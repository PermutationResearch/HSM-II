import test from "node:test";
import assert from "node:assert/strict";
import { taskContext, postCorrection, replyStatus, taskRuns } from "./company-os-omp-task.mjs";

const company = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
const task = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const run = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
const models = ["a", "b", "pin"].map((id) => ({ id, readiness: { status: "ready" } }));
const row = (model, fields = {}) => ({
  model,
  wins: 3,
  failures: 0,
  last_failed: false,
  mean_ms: 20,
  mean_usd: 1,
  ...fields,
});
function context(history, pin, extra = {}) {
  const client = {
    get: async (path) => {
      assert.equal(path, `/api/company/companies/${company}/tasks/${task}?omp_advice=true`);
      return {
        omp_advice: {
          schema: "company_os.omp_task_advice.v1",
          company_id: company,
          task_id: task,
          history,
          ...extra,
        },
      };
    },
  };
  return taskContext(client, company, task, models, pin);
}
test("pins always win and unavailable models cannot be selected from history", async () => {
  assert.equal((await context([row("a")], "pin")).model, "pin");
  assert.equal((await context([row("unknown")])).model, undefined);
});
test("positive history needs repetition and yields to corrections or recent failures", async () => {
  assert.equal((await context([row("a", { wins: 1 })])).model, undefined);
  assert.equal(
    (await context([row("a", { wins: 10, failures: 1, last_failed: true }), row("b")])).model,
    "b",
  );
  assert.equal((await context([row("a", { failures: 2 }), row("b")])).model, "b");
});
test("comparable outcomes favor speed then known lower spend, preserving zero", async () => {
  assert.equal((await context([row("a", { mean_ms: 40 }), row("b")])).model, "b");
  assert.equal(
    (await context([row("a", { mean_usd: null }), row("b", { mean_usd: 0 })])).model,
    "b",
  );
});
test("guidance requires admitted skill receipts and is suspended on recent failure", async () => {
  const extra = {
    guidance: "approved only",
    skills: [{ id: "x", version: 1, contentSha256: "abc" }],
    coaching: "reviewed correction",
  };
  assert.match((await context([row("a")], "a", extra)).context, /approved only/);
  assert.doesNotMatch((await context([], "a", { ...extra, skills: [] })).context, /approved only/);
  const failed = await context([row("a", { last_failed: true, failures: 1 })], "a", extra);
  assert.doesNotMatch(failed.context, /approved only/);
  assert.match(failed.context, /reviewed correction/);
});
test("mismatched company or task fails closed", async () => {
  await assert.rejects(context([], undefined, { company_id: task }), /identity/);
  await assert.rejects(context([], undefined, { task_id: company }), /identity/);
});
test("a correction can only target the chosen company's task and governed run", async () => {
  const posted = [];
  const record = {
    company_id: company,
    id: run,
    task_id: task,
    external_system: "zeron-desktop",
    meta: { provider: "omp" },
  };
  const client = { get: async () => ({ run: record }), post: async (...args) => posted.push(args) };
  await postCorrection(client, company, task, run, "correction", "use net");
  record.task_id = company;
  await assert.rejects(postCorrection(client, company, task, run, "blocker", "wrong"), /identity/);
  assert.deepEqual(posted, [
    [
      `/api/company/companies/${company}/agent-runs/${run}/feedback`,
      { kind: "correction", body: "use net" },
    ],
  ]);
});

test("a completed transcript with an error is a failed reply", () => {
  assert.equal(
    replyStatus({ status: "complete", parts: [{ kind: "text" }, { kind: "error" }] }),
    "error",
  );
  assert.equal(replyStatus({ status: "streaming", parts: [] }), undefined);
  assert.equal(replyStatus({ status: "complete", parts: [{ kind: "text" }] }), "complete");
});
test("only matching OMP runs are listed for human feedback", async () => {
  const record = {
    id: run,
    company_id: company,
    task_id: task,
    external_system: "zeron-desktop",
    meta: { provider: "omp" },
  };
  const client = {
    get: async () => ({
      runs: [
        record,
        { ...record, task_id: company },
        { ...record, company_id: task },
        { ...record, meta: { provider: "pi" } },
      ],
    }),
  };
  assert.deepEqual(
    (await taskRuns(client, company, task)).map((r) => r.id),
    [run],
  );
});

test("cold starts stay with the subscription and avoid corrected models", async () => {
  const ids = ["other/model", "openai-codex/offline", "openai-codex/failed", "openai-codex/ready"];
  const catalog = ids.map((id, i) => ({
    id,
    readiness: { status: i === 1 ? "offline" : "ready" },
  }));
  const history = [row(ids[2], { failures: 1, last_failed: true })];
  const client = {
    get: async () => ({
      omp_advice: {
        schema: "company_os.omp_task_advice.v1",
        company_id: company,
        task_id: task,
        history,
      },
    }),
  };
  const choice = await taskContext(client, company, task, catalog);
  assert.equal(choice.model, ids[3]);
  assert.equal(choice.evidence, undefined);
  assert.equal((await taskContext(client, company, task, catalog.slice(0, 3))).model, undefined);
  const pinned = await taskContext(client, company, task, catalog, ids[2]);
  assert.equal(pinned.model, ids[2]);
  assert.equal(pinned.investigate, true);
});
