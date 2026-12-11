import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";

const root = new URL("..", import.meta.url).pathname;
const workflowDirectory = join(root, ".github", "workflows");
const workflowFiles = readdirSync(workflowDirectory)
  .filter((name) => name.endsWith(".yml") || name.endsWith(".yaml"))
  .sort();
const actionDirectory = join(root, ".github", "actions");
const localActions = existsSync(actionDirectory)
  ? readdirSync(actionDirectory, { recursive: true })
      .filter((name) => /(?:^|\/)action\.ya?ml$/.test(name))
      .map((name) => join(actionDirectory, name))
  : [];

function usesEntries(source) {
  return [...source.matchAll(/^\s*-?\s*uses:\s*([^\s#]+)/gm)].map((match) => ({
    ref: match[1],
    line: source.slice(0, match.index).split("\n").length,
  }));
}

test("every external GitHub Actions dependency is immutable", () => {
  const mutable = [];

  for (const file of [
    ...workflowFiles.map((name) => join(workflowDirectory, name)),
    ...localActions,
  ]) {
    const source = readFileSync(file, "utf8");
    for (const entry of usesEntries(source)) {
      if (entry.ref.startsWith("./")) continue;

      if (entry.ref.startsWith("docker://")) {
        if (!/@sha256:[0-9a-f]{64}$/.test(entry.ref)) {
          mutable.push(`${file}:${entry.line}: ${entry.ref}`);
        }
        continue;
      }

      if (!/@[0-9a-f]{40}$/.test(entry.ref)) {
        mutable.push(`${file}:${entry.line}: ${entry.ref}`);
      }
    }
  }

  assert.deepEqual(mutable, [], `mutable third-party action references:\n${mutable.join("\n")}`);
});

test("the immutable-action contract runs whenever workflow definitions change", () => {
  // GitHub runs the pinning workflow weekly; the commit hook is the per-change gate.
  const workflow = readFileSync(join(workflowDirectory, "company-os-workflow-pinning.yml"), "utf8");
  assert.match(workflow, /node --test scripts\/company-os-workflow-pinning\.test\.mjs/);
  const hooks = readFileSync(join(root, ".pre-commit-config.yaml"), "utf8");
  const hook = hooks
    .split("      - id: ")
    .find((entry) => entry.startsWith("workflow-contracts\n"));
  assert.ok(hook, "a commit hook must run the workflow contracts");
  assert.match(hook, /entry: node --test scripts\/company-os-workflow-pinning\.test\.mjs/);
  const files = new RegExp(hook.match(/^\s+files: (.+)$/m)[1]);
  for (const path of [
    ".github/workflows/full-suite.yml",
    ".github/actions/node-dependencies/action.yml",
  ])
    assert.match(path, files, `editing ${path} must run the hook`);
});
