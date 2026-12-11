import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { join, matchesGlob } from "node:path";
import test from "node:test";

const directory =
  process.env.HSM_CI_WORKFLOW_DIRECTORY ??
  new URL("../.github/workflows/", import.meta.url).pathname;
const validation = [
  "benchmark.yml",
  "ci-cognitive-infra.yml",
  "committed-tree-compiles.yml",
  "company-os-credential-boundary.yml",
  "company-os-data-lifecycle.yml",
  "company-os-onboarding-docs.yml",
  "company-os-provider-broker.yml",
  "company-os-sdk.yml",
  "company-os-supply-chain.yml",
  "company-os-workflow-pinning.yml",
  "company-os.yml",
  "docs-site.yml",
  "full-suite.yml",
  "meta-harness.yml",
  "scheduled-health.yml",
];
const other = [
  "company-os-dist.yml",
  "company-os-image.yml",
  "company-os-packages-release.yml",
  "company-os-release.yml",
  "hsm-agent-release.yml",
  "security-review.yml",
];
const read = (name) => readFileSync(join(directory, name), "utf8");

// These workflows use block mappings and inline branch lists. Reject missing
// sections instead of treating an unrecognized shape as an unfiltered trigger.
function section(source, name, indent = 0) {
  const lines = source.split("\n");
  const start = lines.findIndex((line) => line.startsWith(`${" ".repeat(indent)}${name}:`));
  if (start < 0) return null;
  const body = [];
  for (const line of lines.slice(start + 1)) {
    if (line.trim() && !line.trimStart().startsWith("#") && line.search(/\S/) <= indent) break;
    body.push(line);
  }
  return body.join("\n");
}

function list(source, name, indent) {
  const inline = source.match(new RegExp(`^ {${indent}}${name}: \\[(.*)\\]`, "m"));
  if (inline) return inline[1].split(",").map((value) => value.trim().replace(/^["']|["']$/g, ""));
  const block = section(source, name, indent);
  return block === null
    ? null
    : [...block.matchAll(/^\s+-\s+["']?(.*?)["']?\s*$/gm)].map((match) => match[1]);
}

function startsFor(source, eventName, ref, changedFiles) {
  const events = section(source, "on");
  assert.notEqual(events, null, "workflow needs an event mapping");
  const event = section(events, eventName, 2);
  if (event === null) return false;
  const branches = list(event, "branches", 4);
  if (branches && !branches.some((pattern) => matchesGlob(ref.replace("refs/heads/", ""), pattern)))
    return false;
  const paths = list(event, "paths", 4);
  if (paths && !changedFiles.some((file) => paths.some((pattern) => matchesGlob(file, pattern))))
    return false;
  const ignored = list(event, "paths-ignore", 4);
  return (
    !ignored || changedFiles.some((file) => !ignored.some((pattern) => matchesGlob(file, pattern)))
  );
}

function evaluate(expression, github) {
  const value = expression.replace(/^\$\{\{\s*|\s*\}\}$/g, "");
  return Function("github", `return (${value});`)(github);
}

function concurrency(source, eventName, ref, runId) {
  const block = section(source, "concurrency");
  assert.notEqual(block, null, "workflow needs cancellation policy");
  const group = block.match(/^  group: (.+)$/m)?.[1];
  const cancel = block.match(/^  cancel-in-progress: (.+)$/m)?.[1];
  assert.ok(group && cancel, "workflow needs a group and cancellation policy");
  const github = { workflow: "validation", event_name: eventName, ref, run_id: runId };
  return {
    group: group.replace(/\$\{\{(.*?)\}\}/g, (_, expression) =>
      String(evaluate(expression, github)),
    ),
    cancel: evaluate(cancel, github),
  };
}

test("every workflow has an explicit validation or publishing/review classification", () => {
  const files = readdirSync(directory)
    .filter((name) => /\.ya?ml$/.test(name))
    .sort();
  assert.deepEqual(
    files,
    [...validation, ...other].sort(),
    "classify a new workflow before it can evade the full-event policy",
  );
});

// GitHub Free's monthly Actions minutes cannot pay for a run per push, so
// validation runs on a schedule (at most daily) and by hand, never on push or
// pull request. docs/LOCAL_CHECKS_AND_CI.md, "What runs on GitHub".
const manual = ["full-suite.yml"];
const perChange = ["push", "pull_request", "pull_request_target", "merge_group"];

for (const file of validation) {
  test(`${file} never starts on a push or pull request`, () => {
    const events = section(read(file), "on");
    assert.notEqual(events, null, `${file} needs an event mapping`);
    for (const event of perChange)
      assert.equal(section(events, event, 2), null, `${file} must not run on ${event}`);
    assert.notEqual(section(events, "workflow_dispatch", 2), null, `${file} must run by hand`);
    const scheduled = [...(section(events, "schedule", 2) ?? "").matchAll(/cron: "([^"]+)"/g)].map(
      (match) => match[1],
    );
    if (manual.includes(file)) {
      assert.deepEqual(scheduled, [], `${file} runs only by hand`);
      return;
    }
    assert.equal(scheduled.length, 1, `${file} needs one schedule`);
    const [minute, hour] = scheduled[0].split(" ");
    assert.match(`${minute} ${hour}`, /^\d+ \d+$/, `${file} must run at most once a day`);
  });

  test(`${file} keeps scheduled and main runs and supersedes branch runs`, () => {
    const source = read(file);
    for (const [event, ref] of [
      ["schedule", "refs/heads/main"],
      ["workflow_dispatch", "refs/heads/main"],
    ]) {
      const first = concurrency(source, event, ref, 101);
      const second = concurrency(source, event, ref, 102);
      assert.equal(first.cancel, false, `${file} must not cancel ${event} on main`);
      assert.notEqual(first.group, second.group, `${file} must not replace a pending ${event} run`);
    }
    const first = concurrency(source, "workflow_dispatch", "refs/heads/feature", 101);
    const second = concurrency(source, "workflow_dispatch", "refs/heads/feature", 102);
    assert.equal(first.cancel, true, `${file} must supersede an older run on the same branch`);
    assert.equal(
      first.group,
      second.group,
      `${file} branch runs must share the cancellation group`,
    );
  });
}

for (const [file, job] of [
  ["ci-cognitive-infra.yml", "nightly-lbug"],
  ["meta-harness.yml", "full-nightly"],
]) {
  test(`${file} ${job} runs on the weekly schedule`, () => {
    const body = section(section(read(file), "jobs"), job, 2);
    assert.notEqual(body, null);
    const guard = body.match(/^    if: (.+)$/m)?.[1];
    assert.ok(guard, `${file} ${job} needs an explicit routing guard`);
    assert.equal(
      evaluate(guard, { event_name: "schedule", ref: "refs/heads/main", event: { inputs: {} } }),
      true,
      `${file} skipped ${job} on its schedule`,
    );
  });
}
