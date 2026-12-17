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

import { readFileSync } from "node:fs";

const fixtureIndex = process.argv.indexOf("--fixture");
const fixture =
  fixtureIndex > 0 ? JSON.parse(readFileSync(process.argv[fixtureIndex + 1], "utf8")) : null;

async function latestRuns(workflow) {
  if (fixture) return fixture[workflow] ?? { workflow_runs: [] };
  const repo = process.env.GITHUB_REPOSITORY;
  if (!repo) throw new Error("GITHUB_REPOSITORY is not set");
  const url = `${process.env.GITHUB_API_URL ?? "https://api.github.com"}/repos/${repo}/actions/workflows/${workflow}/runs?event=schedule&per_page=10`;
  const response = await fetch(url, {
    headers: {
      accept: "application/vnd.github+json",
      authorization: `Bearer ${process.env.GITHUB_TOKEN}`,
      "x-github-api-version": "2022-11-28",
    },
  });
  if (response.status === 404) return { workflow_runs: [], missing: true };
  if (!response.ok) throw new Error(`Actions API ${response.status} for ${workflow}`);
  return response.json();
}

const failures = [];
const now = fixture?.now ? Date.parse(fixture.now) : Date.now();

for (const { workflow, period_hours, slack_hours } of MONITORED) {
  const data = await latestRuns(workflow);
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
  const age = now - Date.parse(newest.run_started_at ?? newest.created_at);
  if (age > deadlineMs) {
    failures.push(
      `${workflow}: newest run started ${(age / 3600000).toFixed(1)}h ago, over the ` +
        `${period_hours}h period + ${slack_hours}h slack — the schedule has stopped firing`,
    );
  }
  const completed = runs.find((run) => run.status === "completed");
  if (completed && completed.conclusion !== "success") {
    failures.push(
      `${workflow}: newest completed run concluded '${completed.conclusion}' (run ${completed.id})`,
    );
  }
}

if (failures.length > 0) {
  console.error(`scheduled-workflow health failures (${failures.length}):`);
  for (const failure of failures) console.error(`  ${failure}`);
  console.error("Silence from a cron is indistinguishable from health without this check.");
  process.exit(1);
}
console.log(
  `OK: ${MONITORED.length} scheduled workflows are live and their latest completed runs succeeded`,
);
