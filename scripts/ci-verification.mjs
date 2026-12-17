import { execFileSync } from "node:child_process";
import { pathToFileURL } from "node:url";

const repository = 1179469760;
const gates = new Map([
  [".github/workflows/full-suite.yml", "Full suite gate"],
  [".github/workflows/ci-cognitive-infra.yml", "Cognitive runtime gate"],
]);
const execution = "Run every test in this suite exactly once";
const phases = new Map([
  ["Start setup clock from the actual job start", "runner-clock"],
  ["Enforce complete setup budget", "setup-budget"],
  ["Prepare frozen dependencies and suite prerequisites", "dependencies"],
  ["Build native suite prerequisites", "build"],
  ["Company Console production build", "build"],
  ["Verify actual build prerequisites", "build"],
  ["Enforce total running budget", "running-budget"],
  [execution, "test"],
]);

function evidence(job) {
  const steps = job.steps ?? [];
  const failed = steps.find((s) => ["failure", "timed_out", "cancelled"].includes(s.conclusion));
  const testsRan = steps.some(
    (s) => s.name === execution && ["success", "failure"].includes(s.conclusion),
  );
  const phase =
    phases.get(failed?.name) ??
    (job.name.startsWith("cognitive build / ") && failed ? "build-or-setup" : "other");
  return {
    id: job.id,
    name: job.name,
    result: job.conclusion,
    phase: failed ? phase : job.conclusion,
    testsRan,
  };
}

// Diagnostic evidence only. The actual GitHub gate remains authoritative.
export function verifyAttempt(run, page) {
  const gate = gates.get(run.path);
  if (
    !gate ||
    run.repository?.id !== repository ||
    run.head_repository?.id !== repository ||
    !Number.isSafeInteger(run.id) ||
    run.id <= 0 ||
    !Number.isSafeInteger(run.run_attempt) ||
    run.run_attempt <= 0 ||
    !/^[0-9a-f]{40}$/.test(run.head_sha) ||
    run.status !== "completed" ||
    !run.conclusion ||
    !Array.isArray(page.jobs) ||
    !page.jobs.length ||
    page.total_count !== page.jobs.length
  )
    throw Error("Incomplete or foreign verification run");
  const seen = new Set();
  const jobs = page.jobs.map((job) => {
    if (
      job.run_id !== run.id ||
      job.run_attempt !== run.run_attempt ||
      job.head_sha !== run.head_sha ||
      !Number.isSafeInteger(job.id) ||
      job.id <= 0 ||
      seen.has(job.id) ||
      job.status !== "completed" ||
      !job.conclusion ||
      typeof job.name !== "string"
    )
      throw Error("Duplicate, incomplete or mismatched job");
    seen.add(job.id);
    return evidence(job);
  });
  const checks = jobs.filter((j) => j.name === gate);
  const passed =
    run.conclusion === "success" &&
    checks.length === 1 &&
    checks[0].result === "success" &&
    jobs.every(
      (j) => j.result === "success" || (j.result === "skipped" && !j.name.startsWith("full / ")),
    );
  return {
    run: run.id,
    attempt: run.run_attempt,
    sha: run.head_sha,
    workflow: run.path,
    event: run.event,
    passed,
    jobs,
  };
}

function read(path) {
  return JSON.parse(
    execFileSync("gh", ["api", "repos/PermutationResearch/HSM-II/actions/runs/" + path], {
      encoding: "utf8",
      maxBuffer: 8_000_000,
      timeout: 30000,
    }),
  );
}

export function collectAttempt(id, attempt) {
  if (!Number.isSafeInteger(id) || id <= 0 || !Number.isSafeInteger(attempt) || attempt <= 0)
    throw Error("Expected positive run and attempt IDs");
  const path = id + "/attempts/" + attempt;
  const run = read(path);
  if (run.id !== id || run.run_attempt !== attempt) throw Error("Unexpected verification attempt");
  const page = read(path + "/jobs?per_page=100");
  for (let n = 2; page.jobs.length < page.total_count; n++) {
    const more = read(path + "/jobs?per_page=100&page=" + n);
    if (more.total_count !== page.total_count || !more.jobs.length)
      throw Error("Incomplete job listing");
    page.jobs.push(...more.jobs);
  }
  return verifyAttempt(run, page);
}
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  if (process.argv.length !== 4)
    throw Error("Usage: node scripts/ci-verification.mjs RUN_ID ATTEMPT");
  const result = collectAttempt(Number(process.argv[2]), Number(process.argv[3]));
  console.log(JSON.stringify(result, null, 2));
  if (!result.passed) process.exitCode = 1;
}
