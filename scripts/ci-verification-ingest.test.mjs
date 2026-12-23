import test from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { createServer } from "node:http";
import { admit } from "./ci-verification-ingest.mjs";
import { completedObservation } from "./ci-repair-learning.mjs";
test("a complete failed main attempt admits only matching job evidence", () => {
  const repo = { id: 1179469760 };
  const run = {
    id: 12,
    run_attempt: 1,
    head_sha: "a".repeat(40),
    event: "push",
    head_branch: "main",
    path: ".github/workflows/full-suite.yml",
    status: "completed",
    conclusion: "failure",
    repository: repo,
    head_repository: repo,
  };
  const job = {
    id: 23,
    run_id: 12,
    run_attempt: 1,
    head_sha: run.head_sha,
    name: "full / node:scripts",
    steps: [{ name: "Enforce total running budget", conclusion: "failure" }],
    status: "completed",
    conclusion: "failure",
  };
  const page = {
    total_count: 2,
    jobs: [job, { ...job, id: 24, name: "Full suite gate", steps: [] }],
  };
  assert.deepEqual(Object.values(completedObservation(run, page).outcomes), ["failure"]);
  assert.throws(() => completedObservation({ ...run, event: "pull_request" }, page));
  assert.throws(() => completedObservation({ ...run, run_attempt: 2 }, page));
  assert.throws(() => completedObservation(run, { total_count: 1, jobs: [job] }));
});
test("persistent receipts prevent repeated admission, including after an ambiguous reply", async (t) => {
  const root = mkdtempSync(join(tmpdir(), "admission-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const seen = [];
  const server = createServer(async (req, res) => {
    let raw = "";
    for await (const b of req) raw += b;
    seen.push(JSON.parse(raw).source);
    res.writeHead(seen.length === 1 ? 202 : 500);
    res.end(JSON.stringify({ candidate_id: "candidate" }));
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  t.after(() => new Promise((resolve) => server.close(resolve)));
  const env = {
    HSM_CI_JOURNAL: root,
    HSM_COMPANY_ID: "tenant",
    HSM_CI_MEMORY_TOKEN: "fixture",
    HSM_COMPANY_API_BASE: "http://127.0.0.1:" + server.address().port,
  };
  const lesson = { key: "other", attempts: [], latest: { run: 1, attempt: 1, result: "failure" } };
  await assert.rejects(admit([lesson], { ...env, GITHUB_ACTIONS: "true" }));
  for (let i = 0; i < 2; i++)
    assert.deepEqual(await admit([lesson], env), [{ state: "pending", id: "candidate" }]);
  const retry = { ...lesson, latest: { run: 1, attempt: 2, result: "failure" } };
  await assert.rejects(admit([retry], env), /HTTP 500/);
  await assert.rejects(admit([retry], env), /Reconcile/);
  assert.deepEqual(seen, ["ci-repair", "ci-repair"]);
});
