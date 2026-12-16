import test from "node:test";
import assert from "node:assert/strict";
import { taskContext, postCorrection, replyStatus, taskRuns } from "./company-os-omp-task.mjs";
import { runTerminal } from "./company-os-terminal.mjs";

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
test("a completed outer reply cannot hide an errored tool result", () => {
  const tool = { kind: "tool", resolved: true, isError: true };
  const parts = [tool, { kind: "text", text: "Done" }];
  assert.equal(replyStatus({ status: "complete", parts }), "error");
});

test("a completed reply needs a result for every tool, even beside a successful one", () => {
  const success = { kind: "tool", resolved: true, isError: false };
  const pending = { kind: "tool", resolved: false, isError: false };
  const parts = [success, pending];
  assert.equal(replyStatus({ status: "streaming", parts }), undefined);
  assert.equal(replyStatus({ status: "aborted", parts }), "aborted");
  assert.equal(replyStatus({ status: "complete", parts: [success] }), "complete");
  assert.equal(replyStatus({ status: "complete", parts }), "error");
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

const governedRun = {
  id: run,
  company_id: company,
  task_id: task,
  external_system: "zeron-desktop",
  meta: { provider: "omp" },
};

test("run discovery finds older OMP calls behind a full page of other harnesses", async () => {
  const records = [
    ...Array.from({ length: 20 }, (_, n) => ({
      ...governedRun,
      id: String(n).padStart(8, "0") + run.slice(8),
      meta: { provider: "pi" },
    })),
    { ...governedRun, company_id: task },
    { ...governedRun, task_id: company },
    governedRun,
  ];
  const client = {
    async get(path) {
      const query = new URL(path, "http://fixture").searchParams;
      assert.equal(query.get("task_id"), task);
      const offset = Number(query.get("offset"));
      return { runs: records.slice(offset, offset + Number(query.get("limit"))) };
    },
  };
  assert.deepEqual(
    (await taskRuns(client, company, task)).map((r) => r.id),
    [run],
  );
});

test("run discovery rejects a server that repeats the same page", async () => {
  let pages = 0;
  const client = {
    async get(path) {
      assert.ok(++pages <= 2, "pagination must stop on a repeated page");
      const size = Number(new URL(path, "http://fixture").searchParams.get("limit"));
      return { runs: Array(size).fill({ ...governedRun, meta: { provider: "pi" } }) };
    },
  };
  await assert.rejects(taskRuns(client, company, task), /no progress/);
});

function terminalFixture({ pin, alternate = true, nextCompany = company, dropStream } = {}) {
  const chats = [];
  const requests = [];
  const lines = ["First", `/feedback ${run} correction invalid`, "Again", "/exit"];
  let corrected = false;
  const client = {
    defaultCompanyId: company,
    async get(path) {
      if (path.endsWith("/agent-runs/" + run)) return { run: governedRun };
      const history = [row("a", corrected ? { failures: 1, last_failed: true } : {})];
      if (alternate) history.push(row("b", { wins: 2 }));
      return {
        omp_advice: {
          schema: "company_os.omp_task_advice.v1",
          company_id: company,
          task_id: task,
          history,
        },
      };
    },
    async post(path, feedback) {
      assert.ok(path.endsWith("/agent-runs/" + run + "/feedback"));
      assert.equal(feedback.kind, "correction");
      corrected = true;
    },
  };
  const options = {
    model: pin,
    task,
    input: { question: async () => lines.shift(), close() {} },
    auth: { access: async () => ({ companyId: company, scopes: ["company_os:tasks"] }) },
    resolveCliClient: async () => client,
    persistActiveCompanyBinding: async () => {},
    async open() {
      let watch;
      let close;
      let fail;
      return {
        async call(method, params, onItem) {
          switch (method) {
            case "EngineInfo":
              return { deviceId: "test" };
            case "ReadCompanyIdentity":
              return { companyId: corrected ? nextCompany : company, displayName: "Example" };
            case "ListModels":
              return models;
            case "Mutate":
              assert.equal(params.op, "createChat");
              chats.push(params);
              return;
            case "WatchDocMessages":
              watch = onItem;
              return new Promise((resolve, reject) => {
                close = resolve;
                fail = reject;
              });
            case "QueueCommand": {
              const { request, messageId } = params.command;
              requests.push({ ...request, chatId: params.chatId });
              if (dropStream) {
                if (dropStream === "before acknowledgement") {
                  throw new Error("Zeron engine disconnected.");
                }
                if (dropStream === "disconnect") fail(new Error("Zeron engine disconnected."));
                else close();
                return;
              }
              watch({ reset: [{ id: messageId, role: "assistant", status: "complete" }] });
              return;
            }
            default:
              assert.fail("Unexpected RPC " + method);
          }
        },
        close() {
          close?.();
        },
      };
    },
  };
  return { runSession: () => runTerminal(options), requests, chats };
}

test("same-session correction switches automatic routing with a fresh governed chat", async () => {
  const { runSession, requests, chats } = terminalFixture();
  await runSession();
  assert.deepEqual(
    requests.map((r) => r.model),
    ["a", "b"],
  );
  assert.equal(chats.length, 2);
  assert.notEqual(chats[0].chatId, chats[1].chatId);
  for (const [i, request] of requests.entries()) {
    assert.equal(request.chatId, chats[i].chatId);
    assert.equal(request.model, chats[i].config.model);
    assert.equal(request.modelOptions.company_os_task_id, task);
    assert.equal(request.resume, null);
    assert.equal(request.autoApprove, false);
  }
});

test("an explicit pin stays in the same chat with a correction warning", async () => {
  const { runSession, requests, chats } = terminalFixture({ pin: "a" });
  await runSession();
  assert.equal(chats.length, 1);
  assert.deepEqual(
    requests.map((r) => r.model),
    ["a", "a"],
  );
  assert.match(requests[1].prompt, /Investigate before repeating/);
});

test("automatic routing stops when the corrected model has no eligible replacement", async () => {
  const { runSession, requests } = terminalFixture({ alternate: false });
  await assert.rejects(runSession(), /No eligible OMP default/);
  assert.equal(requests.length, 1);
});

test("rerouting refuses a new desktop connection bound to another company", async () => {
  const { runSession, requests, chats } = terminalFixture({ nextCompany: task });
  await assert.rejects(runSession(), /company/i);
  assert.equal(requests.length, 1);
  assert.equal(chats.length, 1);
});

for (const dropStream of ["disconnect", "end", "before acknowledgement"]) {
  test(`lost transcript (${dropStream}) stops promptly without replaying work`, async () => {
    const { runSession, requests, chats } = terminalFixture({ dropStream });
    await assert.rejects(runSession(), (error) => {
      assert.match(error.message, /transcript|acknowledge/i);
      assert.ok(error.message.includes(chats[0].chatId));
      return true;
    });
    assert.equal(requests.length, 1);
  });
}
