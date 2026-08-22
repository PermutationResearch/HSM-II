import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";

const root = resolve(import.meta.dirname, "..");
const slugs = [
  "implement-reviewed",
  "research-plan-implement",
  "debug-until-green",
  "parallel-ticket-fleet",
  "council-debate-and-gate",
  "migration-with-approval",
];
const read = (path) => readFileSync(resolve(root, path), "utf8");

test("six governed recipes have source, companion skill, and eval contracts", () => {
  assert.equal(slugs.length, 6);
  for (const slug of slugs) {
    const workflowPath = `.hsm/workflows/${slug}.workflow.md`;
    const skillPath = `skills/workflow-${slug}/SKILL.md`;
    const evalPath = `.hsm/evals/${slug}.eval.json`;
    const source = read(workflowPath);
    const skill = read(skillPath);
    const fixture = JSON.parse(read(evalPath));

    assert.match(source, /```hsm-workflow\n<[A-Z]/, slug);
    assert.doesNotMatch(source, /\b(?:provider|vendor|model|harness)=/i, slug);
    assert.match(skill, new RegExp(`name: workflow-${slug}`), slug);
    assert.ok(skill.includes(`\`${workflowPath}\``), slug);
    assert.equal(fixture.schema, "hsm.company_os.workflow_recipe_eval.v1", slug);
    assert.equal(fixture.recipe, slug, slug);
    assert.equal(fixture.workflowSource, workflowPath, slug);
    assert.ok(Array.isArray(fixture.cases) && fixture.cases.length > 0, slug);

    const authoredIds = new Set(
      [...source.matchAll(/\bid="([^"]+)"/g)].map((match) => match[1]),
    );
    for (const evalCase of fixture.cases) {
      assert.ok(Object.keys(evalCase.inputs ?? {}).length > 0, `${slug}: inputs`);
      assert.ok(evalCase.expectedNodeIds.length > 0, `${slug}: expected nodes`);
      assert.ok(evalCase.expectedReceipts.length > 0, `${slug}: expected receipts`);
      assert.ok(evalCase.refusals.length > 0, `${slug}: refusal cases`);
      for (const id of evalCase.expectedNodeIds) {
        assert.ok(authoredIds.has(id), `${slug}: eval references missing node ${id}`);
      }
    }
  }
});
