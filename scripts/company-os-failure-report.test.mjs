import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import test from "node:test";
import { buildReport, detectors, loadFailureModes } from "./company-os-failure-report.mjs";

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), "utf8");
const all = (text, pattern) => [...text.matchAll(pattern)].map((match) => match[1]);
const between = (text, from, to) => {
  const start = text.indexOf(from);
  const end = text.indexOf(to, start + from.length);
  assert.ok(start >= 0 && end > start, `source moved: could not find ${from}`);
  return text.slice(start, end);
};
// The terminal classifier is moving into its own crate; read it where it lives.
const terminalClassifier = [
  "crates/company-os-run-diagnostics/src/lib.rs",
  "src/company_os/self_improvement.rs",
].find(
  (path) =>
    existsSync(new URL(`../${path}`, import.meta.url)) &&
    read(path).includes("fn classify_failure("),
);
const bridge = read("src/company_os/trace2skill_bridge.rs");
const worker = read("src/personal/enhanced_agent.rs");

// The class names each classifier emits, read from its source.
const emitted = {
  "run-diagnostics": [
    ...all(read(terminalClassifier), /^\s+\("([a-z_]+)", s_/gm),
    ...all(read(terminalClassifier), /unwrap_or\(\("([a-z_]+)"/g),
  ],
  trace2skill: [
    ...all(bridge, /categories\.push\("([a-z_]+)"/g),
    ...all(
      between(bridge, "fn classify_failure_text", "\n}\n"),
      /^\s+(?:return )?"([a-z_]+)"\.into\(\)/gm,
    ),
  ],
  "meta-harness": all(
    between(
      read("scripts/meta-harness/failure_taxonomy.py"),
      "class FailureType",
      "class InterventionType",
    ),
    /^ {4}([A-Z_]+) = /gm,
  ).filter((name) => name !== "PASS"),
  "eval-contract": all(
    between(
      read("docs/company-os/eval-pack-and-scoring-contract.md"),
      "## Failure taxonomy",
      "\n## Governance",
    ),
    /^\| `([a-z_]+)` \|/gm,
  ),
  "agent-loop": all(
    between(worker, "/// Publishes why the worker loop ended", "fn publish_agent_loop_stop"),
    /`([a-z_]+)`/g,
  )
    // Two ordinary endings, and the flag that says a closing answer is still to come.
    .filter((reason) => !["finalize_tool", "plain_answer", "post_loop_finalize"].includes(reason))
    .map((reason) => `agent_loop_${reason}`),
  "native-grader": all(
    between(read("src/company_os/native_api.rs"), "let failure_class = if passed", "};"),
    /Some\("([a-z_]+)"/g,
  ),
};

for (const [source, labels] of Object.entries(emitted)) {
  test(`every ${source} class name is mapped, and no mapping is stale`, () => {
    assert.deepEqual(
      Object.keys(loadFailureModes().sources[source]).sort(),
      [...new Set(labels)].sort(),
    );
  });
}

test("every detector names a mode on the shared list", () => {
  const { modes, sources } = loadFailureModes();
  const samples = [
    { summary: "encrypt checkpoint: HSM_COMPANY_CREDENTIALS_KEY is missing/invalid" },
    { summary: "Company OS provider request was not started because its checkpoint failed" },
    { summary: "Company OS provider recovery requires reconciliation; the outcome is ambiguous" },
    { summary: "LLM unavailable for agentic execution after 1 attempt(s)" },
    { categories: ["missing_file"] },
  ];
  detectors(sources.trace2skill).forEach((detector, index) => {
    assert.ok(modes.has(detector.detect(samples[index])), `${detector.id} missed its own sample`);
  });
});

const run = (fields) => ({
  trace_id: "t",
  run_id: "r",
  outcome: "error",
  failure_class: null,
  categories: null,
  summary: null,
  ...fields,
});

test("a run with no stored evidence stays undecided", () => {
  const report = buildReport([run({}), run({ categories: ["worker_error"] })], loadFailureModes());
  assert.equal(report.undecided, 2);
  assert.deepEqual(report.proposals, []);
});

test("a class already recorded is never proposed again", () => {
  const report = buildReport(
    [run({ failure_class: "tool_runtime", categories: ["timeout"] })],
    loadFailureModes(),
  );
  assert.equal(report.failed, 1);
  assert.equal(report.unclassified, 0);
  assert.deepEqual(report.proposals, []);
});

test("a failed run gets the mode its tool error supports", () => {
  const report = buildReport([run({ categories: ["missing_file"] })], loadFailureModes());
  assert.equal(report.proposals[0].mode, "missing-file-or-script");
});

test("a detector that also fires on successful runs proposes nothing", () => {
  const runs = [
    run({ categories: ["missing_file"] }),
    run({ outcome: "success", categories: ["missing_file"] }),
  ];
  const report = buildReport(runs, loadFailureModes());
  assert.equal(report.detectors.at(-1).dropped, true);
  assert.deepEqual(report.proposals, []);
  assert.equal(report.undecided, 1);
});
