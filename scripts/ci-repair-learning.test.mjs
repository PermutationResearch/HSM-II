import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, writeFileSync, readFileSync, mkdirSync, rmSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { execFileSync } from "node:child_process";
import { assess, observe, replay, submit } from "./ci-repair-learning.mjs";
const step = "Prepare frozen dependencies and suite prerequisites";
const name = "full / package:web/company-console";
function result(id, conclusion) {
  const sha = String(id).repeat(40);
  return observe(
    {
      id,
      head_sha: sha,
      head_branch: "main",
      event: "push",
      run_attempt: 1,
      path: ".github/workflows/full-suite.yml",
      head_repository: { id: 7 },
    },
    {
      total_count: 1,
      jobs: [
        {
          name,
          head_sha: sha,
          conclusion,
          status: "completed",
          steps: [{ name: step, conclusion }],
        },
      ],
    },
    7,
  );
}
const fail = result(1, "failure"),
  pass = result(2, "success"),
  again = result(3, "failure");
const change = {
  before: fail.sha,
  after: pass.sha,
  files: ["scripts/ci-prepare-suite.mjs"],
  pr: 22,
  author: "author",
  head: "a".repeat(40),
};
const review = {
  user: { login: "reviewer", type: "User" },
  state: "APPROVED",
  commit_id: change.head,
  author_association: "MEMBER",
};
function learn(runs, reviews = [review]) {
  return assess(runs, [{ ...change, reviews }]);
}
test("only an exact reviewed repair can be replayed on recurrence", () => {
  const [record] = learn([fail, pass, again]);
  assert.equal(record.action, "replay");
  assert.equal(record.attempts[0].outcome, "verified");
  assert.deepEqual(record.dependencies, change.files);
  for (const reviews of [
    [],
    [{ ...review, user: { login: "author", type: "User" } }],
    [{ ...review, commit_id: fail.sha }],
    [review, { ...review, state: "CHANGES_REQUESTED" }],
  ]) {
    assert.equal(learn([fail, pass, again], reviews)[0].action, "investigate");
  }
  assert.equal(
    assess([fail, pass, again], [{ ...change, before: pass.sha, reviews: [review] }])[0].action,
    "investigate",
  );
});
test("negative feedback reduces confidence, duplicate evidence is inert and repeats escalate", () => {
  const prior = learn([fail, pass])[0];
  const once = learn([fail, pass, again])[0];
  assert.ok(once.confidence < prior.confidence);
  assert.deepEqual(learn([fail, pass, again, again]), [once]);
  assert.equal(learn([fail, pass, again, result(4, "failure")])[0].action, "investigate");
  assert.equal(learn([fail, result(2, "cancelled")])[0].attempts.length, 0);
});
test("reject foreign sources, partial evidence and unexpected job names", () => {
  const run = {
    id: 1,
    head_sha: fail.sha,
    head_branch: "main",
    event: "push",
    run_attempt: 1,
    path: ".github/workflows/full-suite.yml",
    head_repository: { id: 7 },
  };
  const page = {
    total_count: 1,
    jobs: [
      {
        head_sha: fail.sha,
        name: "full / $(untrusted)",
        conclusion: "failure",
        status: "completed",
        steps: [{ name: step, conclusion: "failure" }],
      },
    ],
  };
  assert.throws(() => observe({ ...run, event: "pull_request" }, page, 7));
  assert.throws(() => observe(run, page, 8));
  assert.throws(() => observe(run, { ...page, total_count: 2 }, 7));
  assert.deepEqual(assess([observe(run, page, 7)], []), []);
});
test("an isolated replay must turn a failing Node test green without modifying the checkout", (t) => {
  const root = mkdtempSync(join(tmpdir(), "ci-replay-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const git = (...args) =>
    execFileSync("git", args, {
      cwd: root,
      encoding: "utf8",
      env: Object.fromEntries(
        Object.entries(process.env).filter(([key]) => !key.startsWith("GIT_")),
      ),
    }).trim();
  git("init", "-q");
  mkdirSync(join(root, "scripts"));
  const impl = join(root, change.files[0]);
  writeFileSync(join(root, "scripts/ci-npm-with-chromium.mjs"), "export default 1;");
  const commit = (code) => {
    writeFileSync(impl, code);
    git("add", ".");
    git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.org", "commit", "-qm", "test");
    return git("rev-parse", "HEAD");
  };
  writeFileSync(
    join(root, "scripts/ci-prepare-suite.test.mjs"),
    'import test from "node:test";import assert from "node:assert/strict";import x from "./ci-prepare-suite.mjs";import expected from "./ci-npm-with-chromium.mjs";test("ready",()=>assert.equal(x,expected));',
  );
  const before = commit("export default 0;");
  const after = commit("export default 1;");
  const current = commit("export default 0;");
  const [lesson] = learn([fail, pass, again]);
  const attempt = { ...lesson.attempts[0], before, after };
  const report = replay(root, current, { ...lesson, attempts: [attempt] });
  assert.equal(report.action, "propose", JSON.stringify(report));
  assert.equal(readFileSync(impl, "utf8"), "export default 0;");
  assert.equal(git("status", "--porcelain"), "");
  const failed = replay(root, after, { ...lesson, attempts: [attempt] });
  assert.equal(failed.action, "investigate");
  assert.ok(failed.confidence < lesson.confidence);
});
test("the local Company OS admission endpoint distinguishes quarantine from storage", async (t) => {
  const { createServer } = await import("node:http");
  const server = createServer(async (req, res) => {
    let raw = "";
    for await (const part of req) raw += part;
    const ok =
      req.url === "/api/company/companies/tenant/memory" &&
      req.headers.authorization === "Bearer fixture" &&
      JSON.parse(raw).scope === "shared";
    res.writeHead(ok ? 202 : 400);
    res.end(JSON.stringify({ candidate_id: "pending" }));
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  t.after(() => new Promise((resolve) => server.close(resolve)));
  const settings = {
    HSM_COMPANY_ID: "tenant",
    HSM_COMPANY_API_BASE: "http://127.0.0.1:" + server.address().port,
    HSM_CI_MEMORY_TOKEN: "fixture",
  };
  assert.deepEqual(await submit(learn([fail, pass])[0], settings), {
    state: "pending",
    id: "pending",
  });
  await assert.rejects(submit({}, { ...settings, HSM_COMPANY_API_BASE: "https://example.org" }));
});

test("recovery without a new patch does not replay a stale failure", () => {
  const [report] = learn([fail, pass, again, result(4, "success")]);
  assert.equal(report.action, "observe");
  assert.equal(report.confidence, 0.5);
});
test("verified observations track matching environments and keep timing distinct from savings", () => {
  const epoch = new Date("2026-12-01T00:00:00Z").getTime();
  function observed(n, result, duration, env = "ubuntu-latest") {
    const sha = String(n).repeat(40);
    return observe(
      {
        id: n,
        run_attempt: 1,
        head_repository: { id: 7 },
        head_sha: sha,
        event: "push",
        head_branch: "main",
        path: ".github/workflows/full-suite.yml",
      },
      {
        total_count: 1,
        jobs: [
          {
            name,
            labels: [env, "private-runner-name"],
            head_sha: sha,
            status: "completed",
            conclusion: result,
            steps: [
              {
                name: step,
                conclusion: result,
                started_at: new Date(epoch).toISOString(),
                completed_at: new Date(epoch + duration).toISOString(),
              },
            ],
          },
        ],
      },
      7,
    );
  }
  const broken = observed(1, "failure", 5000),
    green = observed(2, "success", 3000);
  const [entry] = learn([broken, green, observed(3, "success", 2000)]);
  assert.equal(entry.attempts[0].durationChangeMs, -2000);
  assert.equal(entry.confirmations, 2);
  assert.equal(entry.attempts[0].environment, "ubuntu-latest");
  assert.ok(!JSON.stringify(entry).includes("private-runner-name"));
  assert.equal(
    learn([broken, green, observed(3, "failure", 100, "macos-latest")])[0].action,
    "investigate",
  );
  assert.equal(learn([broken, green], [])[0].confidence, 0);
});
test("a repeated regression retires replay even after an unrelated green run", () => {
  const [entry] = learn([
    fail,
    pass,
    again,
    result(4, "success"),
    result(5, "failure"),
    result(6, "failure"),
    result(7, "success"),
  ]);
  assert.equal(entry.action, "investigate");
  assert.equal(entry.retired, true);
  assert.equal(entry.confidence, 0);
  assert.equal(entry.recurrences, 3);
});
