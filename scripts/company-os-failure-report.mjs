#!/usr/bin/env node
// Re-reads failed runs that have no failure class and names a shared failure
// mode where the stored record supports one. Read-only: it prints a report and
// changes nothing.
//
//   node scripts/company-os-failure-report.mjs [--database-url <url>] [--json]
//
// Each detector answers yes, no or abstain. It abstains when the field it reads
// was not stored, so a missing record never counts as a "no". Detectors also run
// on classified and successful runs. One that fires on more than 10% of the
// successful runs it can judge is dropped: it sees a symptom runs recover from,
// not a cause.
// Failure modes: docs/company-os/hsm-ii-failures-v1.jsonld.
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
import { parseArgs } from "node:util";
import { databaseUrl, NO_DATABASE_URL, runPsqlReadOnly } from "./lib/company-os-db.mjs";

const READ_ONLY_URL_NAMES = [
  "HSM_COMPANY_OS_READ_ONLY_DATABASE_URL",
  "HSM_COMPANY_OS_DATABASE_URL",
  "DATABASE_URL",
];
const MAX_FIRE_RATE_ON_SUCCESS = 0.1;
const MATCHES = ["exactMatch", "closeMatch", "broadMatch"];

// Returns { modes: Set<id>, sources: { <source>: { <label>: <mode id> } } }.
export function loadFailureModes() {
  const url = new URL("../docs/company-os/hsm-ii-failures-v1.jsonld", import.meta.url);
  const modes = new Set();
  const sources = {};
  for (const node of JSON.parse(readFileSync(url, "utf8"))["@graph"]) {
    if (node["@type"].includes("hsm:FailureMode")) modes.add(node["@id"].replace("failure:", ""));
    if (!node["@type"].includes("hsm:ClassifierLabel")) continue;
    const source = node.inScheme.split("/").at(-1);
    const target = MATCHES.map((match) => node[match]).find(Boolean);
    (sources[source] ??= {})[node.notation] = target.replace("failure:", "");
  }
  return { modes, sources };
}

const summaryDetector = (id, mode, pattern) => ({
  id,
  evidence: "agent_runs.summary",
  detect: (run) => (run.summary ? (pattern.test(run.summary) ? mode : null) : undefined),
});

// detect() returns a failure mode id, null for "no", or undefined to abstain.
// The first detector that names a mode wins, so the most specific come first.
export function detectors(traceLabels) {
  return [
    summaryDetector(
      "credentials-key-missing",
      "harness-interrupted",
      /HSM_COMPANY_CREDENTIALS_KEY is missing\/invalid/,
    ),
    summaryDetector(
      "provider-request-blocked",
      "harness-interrupted",
      /^Company OS provider request was not started because /,
    ),
    summaryDetector(
      "provider-outcome-ambiguous",
      "harness-interrupted",
      /^Company OS provider recovery requires reconciliation/,
    ),
    summaryDetector(
      "provider-gave-no-answer",
      "provider-unavailable",
      /^LLM unavailable for agentic execution|worker LLM unavailable/,
    ),
    {
      id: "tool-step-failed",
      evidence: "agent_run_traces.error_taxonomy",
      detect(run) {
        if (!Array.isArray(run.categories)) return undefined;
        // worker_error only says the run failed, which is already known.
        const known = run.categories.filter(
          (label) => traceLabels[label] && traceLabels[label] !== "undiagnosed",
        );
        if (known.length) return traceLabels[known[0]];
        return run.categories.length ? undefined : null;
      },
    },
  ];
}

export function buildReport(runs, { sources }) {
  const active = detectors(sources.trace2skill);
  const scores = active.map(({ id, evidence }) => ({
    id,
    evidence,
    failed: { yes: 0, no: 0, abstain: 0 },
    succeeded: { yes: 0, no: 0, abstain: 0 },
  }));
  const judged = runs.map((run) => {
    const failed = run.outcome !== "success";
    const answers = active.map((detector) => detector.detect(run));
    answers.forEach((answer, index) => {
      const verdict = answer === undefined ? "abstain" : answer === null ? "no" : "yes";
      scores[index][failed ? "failed" : "succeeded"][verdict] += 1;
    });
    return { run, failed, answers };
  });
  for (const score of scores) {
    const { yes, no } = score.succeeded;
    score.dropped = yes > MAX_FIRE_RATE_ON_SUCCESS * (yes + no);
  }
  const failures = judged.filter(({ failed }) => failed);
  const unclassified = failures.filter(({ run }) => !run.failure_class);
  const proposals = unclassified.flatMap(({ run, answers }) => {
    const hit = answers.findIndex((answer, index) => answer && !scores[index].dropped);
    if (hit < 0) return [];
    const { id, evidence } = active[hit];
    return [
      { trace_id: run.trace_id, run_id: run.run_id, mode: answers[hit], detector: id, evidence },
    ];
  });
  return {
    runs: runs.length,
    failed: failures.length,
    unclassified: unclassified.length,
    undecided: unclassified.length - proposals.length,
    detectors: scores,
    proposals,
  };
}

// agent_run_trace_steps is not granted to this role, so the per-step evidence
// comes from the error_taxonomy the trace writer derived from those steps.
const SQL = `BEGIN;
SET LOCAL ROLE hsm_company_readonly;
SELECT jsonb_build_object(
  'trace_id', t.id, 'run_id', t.run_id, 'outcome', t.outcome, 'failure_class', t.failure_class,
  'categories', t.error_taxonomy->'categories', 'summary', r.summary)
FROM agent_run_traces t
LEFT JOIN agent_runs r ON r.id = t.run_id AND r.company_id = t.company_id
WHERE t.outcome <> 'settlement_pending'
ORDER BY t.created_at, t.id;
COMMIT;`;

function render(report) {
  const found = {};
  for (const { mode, detector } of report.proposals) {
    const key = `${mode} (${detector})`;
    found[key] = (found[key] ?? 0) + 1;
  }
  const lines = [
    `${report.runs} finished runs, ${report.failed} failed, ${report.unclassified} of those without a failure class`,
    "",
    "Failure modes the stored record supports:",
    ...Object.entries(found).map(([key, count]) => `  ${String(count).padStart(4)}  ${key}`),
    `  ${String(report.undecided).padStart(4)}  not enough evidence`,
    "",
    "Detectors (yes / no / abstain)        failed runs        successful runs",
  ];
  for (const { id, failed, succeeded, dropped } of report.detectors) {
    const cell = (c) => `${c.yes} / ${c.no} / ${c.abstain}`;
    lines.push(
      `  ${id.padEnd(34)}${cell(failed).padEnd(19)}${cell(succeeded)}${dropped ? "  dropped" : ""}`,
    );
  }
  return lines.join("\n");
}

function main() {
  const { values } = parseArgs({
    options: { "database-url": { type: "string" }, json: { type: "boolean", default: false } },
  });
  const url = databaseUrl(values["database-url"], READ_ONLY_URL_NAMES);
  if (!url) throw new Error(NO_DATABASE_URL);
  const output = runPsqlReadOnly(url, SQL);
  const runs = output ? output.split("\n").map((line) => JSON.parse(line)) : [];
  const report = buildReport(runs, loadFailureModes());
  console.log(values.json ? JSON.stringify(report, null, 2) : render(report));
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    main();
  } catch (error) {
    console.error(`company-os-failure-report: ${error.message}`);
    process.exit(1);
  }
}
