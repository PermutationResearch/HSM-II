import { verifyAttempt } from "./ci-verification.mjs";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync, mkdirSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { pathToFileURL } from "node:url";

const prepare = "scripts/ci-prepare-suite.mjs";
const inventory = "scripts/ci-suite-inventory.mjs";
const budget = "scripts/ci-budget.mjs";
const browser = "scripts/ci-ensure-chromium.mjs";
const prefetch = "scripts/ci-npm-with-chromium.mjs";
const stages = new Map([
  ["Prepare frozen dependencies and suite prerequisites", [prepare, inventory, browser, prefetch]],
  ["Enforce complete setup budget", [prepare, browser, prefetch, budget]],
  ["Build native suite prerequisites", [prepare]],
  ["Verify actual build prerequisites", [prepare]],
  ["Run every test in this suite exactly once", [inventory, budget]],
  ["Enforce total running budget", [budget]],
]);
const allowed = new Set([...stages.values()].flat());
const revision = (value) => typeof value === "string" && /^[0-9a-f]{40}$/.test(value);
const workflow = ".github/workflows/full-suite.yml";

// Only fixed step names and suite identifiers cross the evidence boundary.
export function observe(run, page, repoId) {
  if (
    !Number.isSafeInteger(repoId) ||
    repoId <= 0 ||
    run.head_repository?.id !== repoId ||
    run.event !== "push" ||
    run.head_branch !== "main" ||
    run.path !== workflow ||
    !revision(run.head_sha) ||
    !Number.isSafeInteger(run.id) ||
    !Number.isSafeInteger(run.run_attempt) ||
    page.total_count !== page.jobs.length
  )
    throw Error("Incomplete or foreign suite evidence");
  const outcomes = {};
  const measurements = {};
  for (const job of page.jobs) {
    if (job.head_sha !== run.head_sha) throw Error("Job revision mismatch");
    if (!/^full \/ [a-zA-Z0-9_./:-]{1,150}$/.test(job.name) || job.status !== "completed") continue;
    for (const step of job.steps) {
      if (!stages.has(step.name) || !["failure", "success"].includes(step.conclusion)) continue;
      if (job.conclusion !== step.conclusion) continue;
      const key = job.name + " | " + step.name;
      if (Object.hasOwn(outcomes, key)) throw Error("Duplicate suite step");
      outcomes[key] = step.conclusion;
      const duration = Date.parse(step.completed_at) - Date.parse(step.started_at);
      const environment =
        job.labels?.find((label) =>
          /^(ubuntu|macos|windows)-(latest|[0-9]+(?:\.[0-9]+)?)$/.test(label),
        ) ?? null;
      measurements[key] = {
        environment,
        durationMs: Number.isFinite(duration) && duration >= 0 ? duration : null,
      };
    }
  }
  return { run: run.id, attempt: run.run_attempt, sha: run.head_sha, outcomes, measurements };
}
function approved(change) {
  if (!change.author) return false;
  const opinions = new Map();
  for (const r of change.reviews) {
    if (
      r.user?.type !== "User" ||
      !r.user.login ||
      r.user.login.toLowerCase() === change.author.toLowerCase() ||
      !["OWNER", "MEMBER", "COLLABORATOR"].includes(r.author_association) ||
      r.state === "COMMENTED"
    )
      continue;
    opinions.set(r.user.login.toLowerCase(), r);
  }
  const latest = [...opinions.values()];
  return (
    revision(change.head) &&
    latest.some((r) => r.state === "APPROVED" && r.commit_id === change.head) &&
    !latest.some((r) => r.state === "CHANGES_REQUESTED")
  );
}
export function assess(observations, changes) {
  const runs = [...new Map(observations.map((r) => [r.run + ":" + r.attempt, r])).values()];
  const lessons = new Map();
  for (const [i, run] of runs.entries()) {
    const prev = runs[i - 1];
    for (const [key, result] of Object.entries(run.outcomes)) {
      const failed = result === "failure";
      if (!failed && !lessons.has(key)) continue;
      const files = stages.get(key.split(" | ")[1]);
      const lesson = lessons.get(key) ?? {
        key,
        attempts: [],
        dependencies: files,
        action: "investigate",
        confidence: 0,
        confirmations: 0,
        recurrences: 0,
        retired: false,
      };
      lessons.set(key, lesson);
      const sample = run.measurements?.[key] ?? {};
      lesson.latest = { sha: run.sha, run: run.run, attempt: run.attempt, result, ...sample };
      const change = changes.find((c) => c.before === prev?.sha && c.after === run.sha);
      const dependencies = change?.files.filter((file) => files.includes(file)) ?? [];
      if (prev?.outcomes[key] === "failure" && dependencies.length) {
        lesson.dependencies = dependencies;
        const before = prev.measurements?.[key];
        const comparable = sample.environment && sample.environment === before?.environment;
        const durationChangeMs =
          comparable && Number.isFinite(sample.durationMs) && Number.isFinite(before.durationMs)
            ? sample.durationMs - before.durationMs
            : null;
        lesson.attempts.push({
          before: prev.sha,
          after: run.sha,
          pr: change.pr,
          run: run.run,
          attempt: run.attempt,
          outcome: failed ? "failed" : "verified",
          approved: approved(change),
          environment: sample.environment ?? null,
          durationChangeMs,
          environmentChanged: (before?.environment ?? null) !== (sample.environment ?? null),
        });
      }
      const last = lesson.attempts.at(-1);
      const eligible = last?.approved && last.outcome === "verified" && !last.environmentChanged;
      const sameEnvironment = (sample.environment ?? null) === (last?.environment ?? null);
      if (last?.run === run.run && last.attempt === run.attempt && last.outcome === "verified") {
        lesson.confirmations = eligible ? 1 : 0;
        lesson.recurrences = 0;
        lesson.retired = false;
        lesson.confidence = eligible ? 1 : 0;
        lesson.action = eligible ? "retain" : "review";
      } else if (lesson.retired) {
        lesson.action = "investigate";
      } else if (failed) {
        if (last) lesson.recurrences++;
        lesson.confidence /= 2;
        lesson.retired = lesson.recurrences >= 3;
        if (lesson.retired) lesson.confidence = 0;
        lesson.action =
          eligible && sameEnvironment && lesson.recurrences === 1 ? "replay" : "investigate";
      } else {
        if (eligible && sameEnvironment) {
          lesson.confirmations++;
          // A lone green rerun cannot erase a regression.
          if (lesson.confirmations > 2) lesson.confidence = Math.min(1, lesson.confidence + 0.125);
        }
        lesson.action = "observe";
      }
    }
  }
  return [...lessons.values()];
}
const clean = { PATH: process.env.PATH, LANG: "C", LC_ALL: "C" };
const git = (cwd, args, input) =>
  execFileSync("git", args, {
    cwd,
    input,
    encoding: "utf8",
    env: clean,
    stdio: ["pipe", "pipe", "pipe"],
  });
export function replay(root, current, lesson) {
  const attempt = lesson.attempts.at(-1);
  if (
    lesson.action !== "replay" ||
    lesson.retired !== false ||
    lesson.confidence !== 0.5 ||
    lesson.recurrences !== 1 ||
    lesson.latest?.result !== "failure" ||
    attempt?.environmentChanged ||
    (lesson.latest?.environment ?? null) !== (attempt?.environment ?? null) ||
    !attempt?.approved ||
    attempt.outcome !== "verified" ||
    ![current, attempt.before, attempt.after].every(revision) ||
    !lesson.dependencies.length ||
    !lesson.dependencies.every((f) => stages.get(lesson.key.split(" | ")[1])?.includes(f))
  )
    throw Error("Replay lacks authorization");
  const dir = mkdtempSync(join(tmpdir(), "ci-repair-"));
  const blocked = (reason) => ({
    ...lesson,
    action: "investigate",
    confidence: lesson.confidence / 2,
    reason,
  });
  try {
    const tests = [
      ...new Set(
        lesson.dependencies.map((f) =>
          (f === browser || f === prefetch ? prepare : f).replace(".mjs", ".test.mjs"),
        ),
      ),
    ];
    mkdirSync(join(dir, "scripts"));
    const files = git(root, [
      "ls-tree",
      "-r",
      "--name-only",
      current,
      "--",
      ...allowed,
      ...tests,
      "scripts/console-orphan-tests.mjs",
      "scripts/ci-test-report.py",
    ])
      .trim()
      .split("\n");
    for (const file of files)
      writeFileSync(join(dir, file), git(root, ["show", current + ":" + file]));
    const run = () =>
      spawnSync(process.execPath, ["--test", "--test-reporter=tap", ...tests], {
        cwd: dir,
        env: { ...clean, HOME: dir },
        encoding: "utf8",
        timeout: 30000,
      });
    const red = run();
    if (
      red.status !== 1 ||
      red.signal ||
      !/^# fail [1-9]/m.test(red.stdout) ||
      !/^# cancelled 0$/m.test(red.stdout) ||
      !/^# skipped 0$/m.test(red.stdout) ||
      !/^# todo 0$/m.test(red.stdout)
    )
      return blocked("no failing baseline");
    const patch = git(root, [
      "diff",
      "--no-ext-diff",
      attempt.before,
      attempt.after,
      "--",
      ...lesson.dependencies,
    ]);
    if (!patch.trim()) return blocked("no matching patch");
    git(dir, ["apply", "--whitespace=error", "-"], patch);
    const green = run();
    if (
      green.status !== 0 ||
      !/^# cancelled 0$/m.test(green.stdout) ||
      !/^# fail 0$/m.test(green.stdout) ||
      !/^# pass [1-9]/m.test(green.stdout) ||
      !/^# skipped 0$/m.test(green.stdout) ||
      !/^# todo 0$/m.test(green.stdout)
    )
      return blocked("regression check failed");
    return { ...lesson, action: "propose", tests };
  } catch {
    return blocked("could not reproduce the reviewed diff");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

export async function submit(lesson, env) {
  const { HSM_COMPANY_API_BASE: base, HSM_COMPANY_ID: id, HSM_CI_MEMORY_TOKEN: token } = env;
  const url = new URL(base);
  if (
    !["127.0.0.1", "[::1]"].includes(url.hostname) ||
    !["http:", "https:"].includes(url.protocol) ||
    !token?.trim() ||
    !id ||
    !/^[a-zA-Z0-9_-]+$/.test(id)
  )
    throw Error("Local Company OS admission requires explicit tenant and CI credentials");
  const response = await fetch(new URL("/api/company/companies/" + id + "/memory", url), {
    method: "POST",
    redirect: "error",
    signal: AbortSignal.timeout(15000),
    headers: { authorization: "Bearer " + token, "content-type": "application/json" },
    body: JSON.stringify({
      scope: "shared",
      title: "CI verification evidence for " + lesson.key,
      body: JSON.stringify(lesson),
      source: "ci-repair",
      tags: ["ci", "repair-evidence"],
    }),
  });
  if (!response.ok) throw Error("Company OS admission HTTP " + response.status);
  const body = await response.json();
  if (response.status === 202 && body.candidate_id)
    return { state: "pending", id: body.candidate_id };
  if (response.status !== 202 && body.entry?.id) return { state: "stored", id: body.entry.id };
  throw Error("Missing Company OS receipt");
}

export function read(path) {
  for (let tries = 0; ; tries++) {
    try {
      return JSON.parse(
        execFileSync("gh", ["api", "repos/PermutationResearch/HSM-II" + path], {
          encoding: "utf8",
          maxBuffer: 8000000,
          timeout: 30000,
          stdio: ["ignore", "pipe", "pipe"],
        }),
      );
    } catch (error) {
      if (tries >= 2 || !/HTTP 50[234]/.test(error.stderr ?? "")) throw error;
      console.error("Transient GitHub read error, retrying request", tries + 1);
      Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 1000 * (tries + 1));
    }
  }
}

function changeBetween(root, before, after) {
  const parents = git(root, ["rev-list", "--parents", "-1", after]).trim().split(" ");
  if (parents[1] !== before) return;
  const files = git(root, ["diff", "--name-only", before, after, "--", ...allowed])
    .trim()
    .split("\n")
    .filter((file) => allowed.has(file));
  if (!files.length) return;
  const change = { before, after, files, reviews: [] };
  const pulls = read("/commits/" + after + "/pulls").filter(
    (p) => p.merged_at && p.merge_commit_sha === after && p.base.ref === "main",
  );
  if (pulls.length !== 1) return change;
  const [pr] = pulls;
  change.pr = pr.number;
  // Only a merge with a matching independently reviewed second parent is replayable.
  if (
    parents.length !== 3 ||
    pr.head.sha !== parents[2] ||
    git(root, ["diff", "--name-only", parents[2], after, "--", ...files]).trim()
  )
    return change;
  const reviews = read("/pulls/" + pr.number + "/reviews?per_page=100");
  if (reviews.length === 100) return change;
  return { ...change, head: pr.head.sha, author: pr.user.login, reviews };
}

export function completedObservation(run, page) {
  const report = verifyAttempt(run, page);
  if (
    !["failure", "success"].includes(run.conclusion) ||
    report.jobs.filter(
      (j) => j.name === "Full suite gate" && ["failure", "success"].includes(j.result),
    ).length !== 1 ||
    (run.conclusion === "success" && !report.passed)
  )
    throw Error("Missing or inconsistent completed gate");
  return observe(run, page, run.repository.id);
}
export function collect(root, runId, expectedAttempt) {
  const repoId = read("").id;
  const run = read("/actions/runs/" + runId);
  if (
    run.id !== Number(runId) ||
    (expectedAttempt !== undefined && run.run_attempt !== expectedAttempt)
  )
    throw Error("Run changed during collection");
  const earlier = read("/actions/workflows/full-suite.yml/runs?event=push&branch=main&per_page=20")
    .workflow_runs.filter(
      (r) =>
        r.run_number < run.run_number &&
        r.status === "completed" &&
        ["success", "failure"].includes(r.conclusion),
    )
    .sort((a, b) => b.run_number - a.run_number)
    .slice(0, 7)
    .reverse();
  const history = [...earlier, run].map((r) => {
    const page = read(
      "/actions/runs/" + r.id + "/attempts/" + r.run_attempt + "/jobs?per_page=100",
    );
    // The workflow's own diagnostic artifact runs before its gate has finished.
    // Only the local importer requires completed, version-bound evidence.
    return expectedAttempt === undefined ? observe(r, page, repoId) : completedObservation(r, page);
  });
  if (!Object.keys(history.at(-1).outcomes).length) throw Error("No completed suite evidence");
  const changes = history
    .slice(1)
    .map((r, i) => changeBetween(root, history[i].sha, r.sha))
    .filter(Boolean);
  return assess(history, changes)
    .filter((l) => l.latest.run === run.id)
    .map((l) => (l.action === "replay" ? replay(root, run.head_sha, l) : l));
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [id, mode, ...rest] = process.argv.slice(2);
  if (!/^\d+$/.test(id ?? "") || (mode && mode !== "--submit") || rest.length)
    throw Error("Usage: node scripts/ci-repair-learning.mjs RUN_ID [--submit]");
  const reports = collect(process.cwd(), id);
  if (mode === "--submit") {
    if (process.env.GITHUB_ACTIONS) throw Error("Company submission is local only");
    for (const lesson of reports)
      if (lesson.attempts.length) lesson.receipt = await submit(lesson, process.env);
  }
  console.log(JSON.stringify(reports, null, 2));
}
