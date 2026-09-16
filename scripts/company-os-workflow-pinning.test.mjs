import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";

const root = new URL("..", import.meta.url).pathname;
const workflowDirectory = join(root, ".github", "workflows");
const workflowFiles = readdirSync(workflowDirectory)
  .filter((name) => name.endsWith(".yml") || name.endsWith(".yaml"))
  .sort();

function usesEntries(source) {
  return [...source.matchAll(/^\s*-?\s*uses:\s*([^\s#]+)/gm)].map((match) => ({
    ref: match[1],
    line: source.slice(0, match.index).split("\n").length,
  }));
}

test("every external GitHub Actions dependency is immutable", () => {
  const mutable = [];

  for (const file of workflowFiles) {
    const source = readFileSync(join(workflowDirectory, file), "utf8");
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

  assert.deepEqual(
    mutable,
    [],
    `mutable third-party action references:\n${mutable.join("\n")}`,
  );
});

test("the immutable-action contract runs whenever workflow definitions change", () => {
  const workflow = readFileSync(
    join(workflowDirectory, "company-os-workflow-pinning.yml"),
    "utf8",
  );

  assert.match(workflow, /- "\.github\/workflows\/\*\*"/);
  assert.match(workflow, /node --test scripts\/company-os-workflow-pinning\.test\.mjs/);
});
