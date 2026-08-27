import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";

const root = resolve(import.meta.dirname, "..");
const read = (path) => readFileSync(resolve(root, path), "utf8");

function topLevelWorkflowSection(source, heading, nextHeading) {
  const start = source.indexOf(`${heading}:`);
  assert.notEqual(start, -1, `workflow is missing ${heading}`);
  const end = source.indexOf(`${nextHeading}:`, start + heading.length + 1);
  return source.slice(start, end === -1 ? source.length : end);
}

test("Company OS path filters cover the workspace and desktop boundaries", () => {
  const workflow = read(".github/workflows/company-os.yml");
  const push = topLevelWorkflowSection(workflow, "  push", "  pull_request");
  const pullRequest = topLevelWorkflowSection(workflow, "  pull_request", "  workflow_dispatch");
  for (const [name, section] of [["push", push], ["pull_request", pullRequest]]) {
    for (const path of [
      "Cargo.toml",
      "Cargo.lock",
      "crates/**",
      "native/**",
      ".claude/skills/hermes-main/**",
      ".claude/skills/hermes-optional/**",
      "config/company-os-imported-skill-functional-fixtures.v1.json",
      "config/company-os-runtime-grant-classifications.json",
      "scripts/company-skill-functional-fixture-runner.mjs",
      "scripts/imported-hermes-skill-proof.mjs",
      "web/company-console-desktop/**",
    ]) {
      assert.ok(section.includes(`- "${path}"`), `${name} paths must include ${path}`);
    }
  }
});

test("canonical workflows explicitly compile the workspace and native member", () => {
  const companyWorkflow = read(".github/workflows/company-os.yml");
  const cognitiveWorkflow = read(".github/workflows/ci-cognitive-infra.yml");
  for (const [name, source] of [["Company OS", companyWorkflow], ["cognitive", cognitiveWorkflow]]) {
    assert.match(source, /bash scripts\/cargo-reliable\.sh check --workspace --all-targets --locked/, `${name} workflow lost workspace coverage`);
    assert.match(source, /bash scripts\/cargo-reliable\.sh check -p company_os_native --all-targets --locked/, `${name} workflow lost native coverage`);
  }
});

test("desktop compile is lockfile-backed and headless", () => {
  const workflow = read(".github/workflows/company-os.yml");
  assert.match(workflow, /web\/company-console-desktop\/package-lock\.json/);
  assert.match(workflow, /working-directory: web\/company-console-desktop\s+run: npm ci/);
  assert.match(workflow, /working-directory: web\/company-console-desktop\s+run: npm run compile/);
  assert.match(read("web/company-console-desktop/package.json"), /"compile"\s*:\s*"tsc -p tsconfig\.json"/);
  assert.ok(read("web/company-console-desktop/package-lock.json").length > 0, "desktop lockfile must be checked in");
});

test("committed-tree proof checks every workspace target", () => {
  assert.match(
    read("scripts/check-committed-tree-compiles.sh"),
    /cargo check --workspace --all-targets --locked --quiet/,
  );
});

test("Company OS CI rejects stale imported Hermes skill proof", () => {
  assert.match(
    read(".github/workflows/company-os.yml"),
    /node scripts\/imported-hermes-skill-proof\.mjs --check/,
  );
});
