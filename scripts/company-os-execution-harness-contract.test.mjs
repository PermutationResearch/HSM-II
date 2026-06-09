import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");

function read(path) {
  return readFileSync(resolve(root, path), "utf8");
}

test("execution harness doctrine is available as an operator doc", () => {
  const doc = read("docs/company-os/EXECUTION_HARNESS.md");

  [
    "Clear Thinking & Reliability",
    "Execution Over Ideas",
    "High Agency & Ownership",
    "Strategic Problem Spotting",
    "Documentation & Stakeholder Management",
    "Build by Shipping",
    "Clarity of End Goals",
    "Power/Soft Skills",
    "Core PM Disciplines",
    "Anti-Patterns to Kill",
  ].forEach((heading) => assert.match(doc, new RegExp(heading.replace(/[&]/g, "\\$&"))));

  assert.match(doc, /What does success look like\?/);
  assert.match(doc, /Why does this matter\?/);
  assert.match(doc, /done criteria/i);
  assert.match(doc, /value link/i);
});

test("execution harness config encodes checks instead of prose only", () => {
  const config = JSON.parse(read("config/company-os-execution-harness.json"));

  assert.equal(config.schema, "company-os.execution-harness.v1");
  assert.equal(config.name, "Company OS Execution Harness");
  assert.deepEqual(config.success_questions, [
    "What does success look like?",
    "Why does this matter?",
  ]);
  assert.equal(config.mindsets.length, 4);
  assert.equal(config.practices.length, 5);
  assert.equal(config.execution_loop.length, 7);
  assert.equal(config.anti_patterns.length, 6);
  config.execution_loop.forEach((step) => {
    assert.ok(step.id, "step id required");
    assert.ok(step.done_criteria, `done criteria required for ${step.id}`);
    assert.ok(step.value_link, `value link required for ${step.id}`);
  });
});

test("operations and docs-site expose execution harness as a Company OS surface", () => {
  const ops = read("docs/company-os/OPERATIONS.md");
  const manifest = JSON.parse(read("docs-site/sync-manifest.json"));

  assert.match(ops, /EXECUTION_HARNESS\.md/);
  assert.match(ops, /company-os-execution-harness\.json/);
  assert.ok(
    manifest.entries.some(
      (entry) =>
        entry.repoPath === "docs/company-os/EXECUTION_HARNESS.md" &&
        entry.slug === "execution-harness" &&
        entry.publicFile === "EXECUTION_HARNESS.md" &&
        entry.sidebarLabel === "Execution harness",
    ),
    "docs-site manifest must sync the execution harness doc",
  );
});
