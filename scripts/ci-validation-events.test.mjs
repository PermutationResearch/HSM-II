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

// Fix branches ship via PR. A second, unfiltered branch push can launch
// dozens of duplicate jobs before the PR revision even reaches a runner.
for (const [file, input] of Object.entries({
  "ci-cognitive-infra.yml": "README.md",
  "committed-tree-compiles.yml": "src/lib.rs",
  "company-os-data-lifecycle.yml": "config/company-os-data-lifecycle.v1.json",
  "company-os-onboarding-docs.yml": "docs/QUICKSTART.md",
  "company-os-provider-broker.yml": "scripts/company-os-provider-broker.mjs",
  "company-os-sdk.yml": ".gitmodules",
  "company-os-supply-chain.yml": "Cargo.lock",
  "company-os-workflow-pinning.yml": ".github/workflows/company-os.yml",
  "company-os.yml": "Cargo.toml",
  "meta-harness.yml": "scripts/meta-harness/meta_harness.py",
})) {
  test(`${file} validates fix branches on PR and allows manual checks before opening`, () => {
    const source = read(file);
    assert.equal(startsFor(source, "pull_request", "refs/heads/main", [input]), true);
    assert.equal(startsFor(source, "workflow_dispatch", "refs/heads/fix/example", [input]), true);
    assert.equal(startsFor(source, "push", "refs/heads/fix/example", [input]), false);
  });
}

for (const file of validation) {
  test(`${file} runs every main and merge-group revision`, () => {
    const source = read(file);
    for (const changed of [["README.md"], ["future-input.not-yet-classified"]]) {
      assert.equal(
        startsFor(source, "push", "refs/heads/main", changed),
        true,
        `${file} missed main change ${changed}`,
      );
      assert.equal(
        startsFor(source, "merge_group", "refs/heads/gh-readonly-queue/main/pr-1", changed),
        true,
        `${file} missed merge group`,
      );
    }
    const push = section(section(source, "on"), "push", 2);
    assert.doesNotMatch(
      push,
      /^    (?:paths|paths-ignore):/m,
      "main must remain unfiltered, including future inputs",
    );
  });

  test(`${file} preserves full revisions and supersedes branch feedback`, () => {
    const source = read(file);
    for (const [event, ref] of [
      ["push", "refs/heads/main"],
      ["merge_group", "refs/heads/gh-readonly-queue/main/pr-1"],
      ["schedule", "refs/heads/main"],
    ]) {
      const first = concurrency(source, event, ref, 101);
      const second = concurrency(source, event, ref, 102);
      assert.equal(first.cancel, false, `${file} must not cancel ${event}`);
      assert.notEqual(first.group, second.group, `${file} must not replace a pending ${event} run`);
    }
    for (const [event, ref] of [
      ["push", "refs/heads/feature"],
      ["pull_request", "refs/pull/1/merge"],
    ]) {
      const first = concurrency(source, event, ref, 101);
      const second = concurrency(source, event, ref, 102);
      assert.equal(first.cancel, true, `${file} must supersede branch feedback`);
      assert.equal(
        first.group,
        second.group,
        `${file} branch commits must share the cancellation group`,
      );
    }
  });
}

for (const [file, job] of [
  ["ci-cognitive-infra.yml", "nightly-lbug"],
  ["meta-harness.yml", "full-nightly"],
]) {
  test(`${file} ${job} executes on main and in the merge queue`, () => {
    const body = section(section(read(file), "jobs"), job, 2);
    assert.notEqual(body, null);
    const guard = body.match(/^    if: (.+)$/m)?.[1];
    assert.ok(guard, `${file} ${job} needs an explicit routing guard`);
    for (const [event, ref] of [
      ["push", "refs/heads/main"],
      ["merge_group", "refs/heads/gh-readonly-queue/main/pr-1"],
      ["schedule", "refs/heads/main"],
    ]) {
      assert.equal(
        evaluate(guard, { event_name: event, ref, event: { inputs: {} } }),
        true,
        `${file} skipped ${job} for ${event}`,
      );
    }
    assert.equal(
      evaluate(guard, {
        event_name: "pull_request",
        ref: "refs/pull/1/merge",
        event: { inputs: {} },
      }),
      false,
    );
  });
}

test("paired workflow benchmarks build the two revisions in separate Cargo directories", () => {
  const targets = [...read("benchmark.yml").matchAll(/^ +CARGO_TARGET_DIR: (.+)$/gm)].map(
    ([, value]) => value.trim(),
  );
  assert.equal(targets.length, 2);
  assert.notEqual(targets[0], targets[1], "the head build can reuse the base binary");
});
