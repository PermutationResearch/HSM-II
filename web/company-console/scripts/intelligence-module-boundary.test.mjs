import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";

const root = resolve(import.meta.dirname, "..");
const read = (path) => readFileSync(resolve(root, path), "utf8");

test("Intelligence page delegates each domain tab to a focused module", () => {
  const page = read("app/workspace/intelligence/page.tsx");
  for (const moduleName of [
    "IntelligenceSelfImprovementTab",
    "IntelligencePromoteTab",
    "IntelligenceMemoryTab",
    "IntelligenceDbCxoTab",
    "IntelligenceActivityTab",
    "IntelligenceGoalsTab",
  ]) {
    assert.match(page, new RegExp(`import \\{ ${moduleName} \\}`));
    assert.match(page, new RegExp(`<${moduleName}`));
  }
  assert.doesNotMatch(page, /<TabsContent/);
});

test("Intelligence mutations are grouped behind focused hooks", () => {
  const page = read("app/workspace/intelligence/page.tsx");
  const hooks = read("app/components/workspace/intelligence/useIntelligenceMutations.ts");
  assert.doesNotMatch(page, /useMutation\s*\(/);
  for (const hookName of [
    "useIntelligenceGoalMutation",
    "useIntelligenceImprovementMutations",
    "useIntelligencePromotionMutations",
    "useIntelligenceMemoryMutations",
  ]) {
    assert.match(hooks, new RegExp(`export function ${hookName}`));
    assert.match(page, new RegExp(`${hookName}\\(`));
  }
});
