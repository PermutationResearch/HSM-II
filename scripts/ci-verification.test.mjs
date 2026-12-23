import test from "node:test";
import assert from "node:assert/strict";
import { verifyAttempt } from "./ci-verification.mjs";
const sha = "a".repeat(40);
const run = {
  id: 4,
  run_attempt: 2,
  head_sha: sha,
  path: ".github/workflows/full-suite.yml",
  repository: { id: 1179469760 },
  head_repository: { id: 1179469760 },
  event: "pull_request",
  status: "completed",
  conclusion: "failure",
};
const step = (name, conclusion = "success") => ({ name, conclusion });
const job = {
  run_id: 4,
  run_attempt: 2,
  head_sha: sha,
  id: 5,
  status: "completed",
  name: "full / node:scripts",
  conclusion: "failure",
  steps: [
    step("Enforce complete setup budget", "failure"),
    step("Run every test in this suite exactly once", "skipped"),
  ],
};
const report = (...jobs) => verifyAttempt(run, { total_count: jobs.length, jobs });
test("reports setup failures independently from test execution and never promotes PR evidence", () => {
  const entry = report(job);
  assert.equal(entry.passed, false);
  assert.equal(entry.jobs[0].phase, "setup-budget");
  assert.equal(entry.jobs[0].testsRan, false);
  assert.equal(
    report({ ...job, steps: [step("Run every test in this suite exactly once", "failure")] })
      .jobs[0].phase,
    "test",
  );
});
test("requires a complete single revision and attempt", () => {
  for (const invalid of [
    { run_id: 3 },
    { head_sha: "b".repeat(40) },
    { run_attempt: 1 },
    { status: "queued" },
  ])
    assert.throws(() => report({ ...job, ...invalid }));
  assert.throws(() => report(job, job));
  assert.throws(() => verifyAttempt(run, { total_count: 2, jobs: [job] }));
  assert.throws(() => report());
});
test("a green job cannot stand in for the workflow gate", () => {
  const green = {
    ...job,
    conclusion: "success",
    steps: [step("Run every test in this suite exactly once")],
  };
  const success = { ...run, conclusion: "success" };
  assert.equal(verifyAttempt(success, { total_count: 1, jobs: [green] }).passed, false);
  const jobs = [green, { ...green, id: 6, name: "Full suite gate" }];
  assert.equal(verifyAttempt(success, { total_count: 2, jobs }).passed, true);
  assert.equal(verifyAttempt(success, { total_count: 2, jobs: [job, jobs[1]] }).passed, false);
});
