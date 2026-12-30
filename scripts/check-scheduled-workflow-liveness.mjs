#!/usr/bin/env node
// Alarm when a scheduled workflow fails OR stops running
// (bead hsm-scheduled-workflow-health-alarm-1ss).
//
// The second half is the point: a cron that stopped firing produces no red X
// anywhere — it produces NOTHING, which looks identical to healthy on every
// dashboard. This check turns silence into a visible failure within ~2 periods.
//
// For each monitored scheduled workflow it asserts, via the Actions API:
//   1. LIVENESS  — the newest run (any conclusion) started within
//      period + slack. A cron that stopped firing trips this.
//   2. HEALTH    — the newest COMPLETED run concluded 'success'. A cron that
//      fires and fails trips this (the easy case must not regress).
// A workflow with no runs at all fails liveness: "never fired" and "stopped
// firing" are the same silence.
//
// Tests inject `--fixture <json>` (same shape as the API responses) so both
// failure directions are provable without the network.

const MONITORED = [
  // period_hours: the cron's own cadence; slack_hours: how late a run may be
  // before silence is alarming. Daily crons alarm within two periods.
  { workflow: "ci-cognitive-infra.yml", period_hours: 24, slack_hours: 12 },
  { workflow: "meta-harness.yml", period_hours: 24, slack_hours: 12 },
];

import { appendFileSync, readFileSync } from "node:fs";
import { setTimeout as delay } from "node:timers/promises";

const fixtureIndex = process.argv.indexOf("--fixture");
const fixture =
  fixtureIndex > 0 ? JSON.parse(readFileSync(process.argv[fixtureIndex + 1], "utf8")) : null;

async function actions(path) {
  const repo = process.env.GITHUB_REPOSITORY;
  if (!repo) throw new Error("GITHUB_REPOSITORY is not set");
  const url = `${process.env.GITHUB_API_URL ?? "https://api.github.com"}/repos/${repo}/actions/${path}`;
  const response = await fetch(url, {
    headers: {
      accept: "application/vnd.github+json",
      authorization: `Bearer ${process.env.GITHUB_TOKEN}`,
      "x-github-api-version": "2022-11-28",
    },
  });
  if (response.status === 404) return { missing: true };
  if (!response.ok) throw new Error(`Actions API ${response.status} for ${path}`);
  return response.json();
}

// A fresh failed schedule remains an incident. On a PR that changes the
// cognitive workflow, require the corresponding jobs on the exact head.
// Scheduled-only failures cannot be demonstrated by a pull_request run.
async function verifyRepair(workflow, completed, incident) {
  const head = process.env.COGNITIVE_REPAIR_HEAD;
  if (
    fixture ||
    workflow !== "ci-cognitive-infra.yml" ||
    process.env.GITHUB_EVENT_NAME !== "pull_request" ||
    !/^[a-f0-9]{40}$/.test(head ?? "") ||
    completed.conclusion !== "failure"
  )
    return false;

  const { jobs } = await actions(`runs/${completed.id}/jobs?per_page=100`);
  if (!jobs?.length || jobs.length >= 100) return false;
  const required = new Set([
    "Cognitive runtime gate",
    "Offline correctness",
    "Live provider evaluations",
  ]);
  for (const job of jobs) {
    if (["success", "skipped"].includes(job.conclusion)) continue;
    if (job.name === "nightly-lbug") return false;
    // The provider matrix is dynamic. The plan and the live aggregate
    // require credentials and actual inference for every selected provider.
    if (job.name.startsWith("provider-credentials (")) required.add("provider-plan");
    else required.add(job.name);
  }
  console.log(`::warning::${incident}. Checking repair at ${head}.`);
  const until = Date.now() + 90 * 60_000;
  let pollInterval = 1_000;
  do {
    const data = await actions(
      `workflows/${workflow}/runs?event=pull_request&head_sha=${head}&per_page=10`,
    );
    const run = data.workflow_runs?.find(
      (r) =>
        r.head_sha === head &&
        r.event === "pull_request" &&
        r.head_repository?.full_name === process.env.GITHUB_REPOSITORY,
    );
    if (!run) return false;
    const candidate = await actions(`runs/${run.id}/jobs?per_page=100`);
    // Actions lists the queued run before it creates its first jobs.
    // An empty list is pending until completion, never evidence of success.
    if (!Array.isArray(candidate.jobs) || candidate.jobs.length >= 100) return false;
    const pending = [];
    for (const name of required) {
      const matches = candidate.jobs.filter((job) => job.name === name);
      const failed = matches.find(
        (job) => job.status === "completed" && job.conclusion !== "success",
      );
      if (failed) {
        console.error(
          `PR repair run ${run.id} at ${head}: ${name} concluded '${failed.conclusion}'`,
        );
        return false;
      }
      if (!matches.length || matches.some((job) => job.status !== "completed")) pending.push(name);
    }
    if (!pending.length) {
      const evidence = `${incident}. Repair checks passed in PR run ${run.id} at ${head}: ${[...required].join(", ")}. Main still needs a successful schedule.`;
      console.log(evidence);
      if (process.env.GITHUB_STEP_SUMMARY)
        appendFileSync(process.env.GITHUB_STEP_SUMMARY, evidence + "\n");
      return true;
    }
    if (run.status === "completed") {
      console.error(`PR repair run ${run.id} at ${head} lacks results for ${pending.join(", ")}`);
      return false;
    }
    console.log(`Waiting for ${pending.join(", ")} on ${head}`);
    await delay(pollInterval);
    pollInterval = Math.min(60_000, pollInterval * 2);
  } while (Date.now() < until);
  return false;
}

const failures = [];
let repairs = 0;

for (const { workflow, period_hours, slack_hours } of MONITORED) {
  const data = fixture
    ? (fixture[workflow] ?? { workflow_runs: [] })
    : await actions(`workflows/${workflow}/runs?event=schedule&per_page=10`);
  const runs = data.workflow_runs ?? [];
  const deadlineMs = (period_hours + slack_hours) * 3600 * 1000;
  if (data.missing) {
    failures.push(`${workflow}: workflow file is not registered with Actions`);
    continue;
  }
  if (runs.length === 0) {
    failures.push(`${workflow}: no runs at all — the schedule has never fired`);
    continue;
  }
  const newest = runs[0];
  const now = fixture?.now ? Date.parse(fixture.now) : Date.now();
  const age = now - Date.parse(newest.run_started_at ?? newest.created_at);
  if (!Number.isFinite(age) || age < 0) {
    failures.push(`${workflow}: invalid start time`);
    continue;
  }
  if (age > deadlineMs) {
    failures.push(
      `${workflow}: newest run started ${(age / 3600000).toFixed(1)}h ago, over the ` +
        `${period_hours}h period + ${slack_hours}h slack — the schedule has stopped firing`,
    );
  }
  const completed = runs.find((run) => run.status === "completed");
  if (!completed) {
    failures.push(`${workflow}: no completed scheduled run`);
  } else if (completed.conclusion !== "success") {
    const incident = `${workflow}: newest completed run concluded '${completed.conclusion}' (run ${completed.id})`;
    if (age <= deadlineMs && (await verifyRepair(workflow, completed, incident))) repairs++;
    else failures.push(incident);
  }
}

if (failures.length > 0) {
  console.error(`scheduled-workflow health failures (${failures.length}):`);
  for (const failure of failures) console.error(`  ${failure}`);
  console.error("Silence from a cron is indistinguishable from health without this check.");
  process.exit(1);
}
console.log(
  repairs
    ? `Verified ${repairs} PR repair(s). Scheduled failures remain open on main.`
    : `OK: ${MONITORED.length} scheduled workflows are live and their latest completed runs succeeded`,
);
