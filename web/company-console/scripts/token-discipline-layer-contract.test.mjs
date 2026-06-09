import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const ROOT = resolve(import.meta.dirname, "..");
const REPO = resolve(ROOT, "..", "..");

function read(path) {
  return readFileSync(resolve(REPO, path), "utf8");
}

test("run output compressor contract preserves raw output and exposes compact timeline output", () => {
  const source = read("web/company-console/app/lib/run-output-compressor.ts");

  assert.match(source, /RunOutputCompressor/);
  assert.match(source, /rawOutput/);
  assert.match(source, /compactOutput/);
  assert.match(source, /rawAvailable/);
  assert.match(source, /compressed/);
  assert.match(source, /compression_failed/);
  assert.match(source, /Compression failed; showing raw output/);
});

test("run output compressor declares command-specific summarizers", () => {
  const source = read("web/company-console/app/lib/run-output-compressor.ts");

  [
    "git status",
    "git diff",
    "npm test",
    "cargo test",
    "rg",
    "curl",
  ].forEach((command) => {
    assert.match(source, new RegExp(command.replace(" ", "\\s+")), `missing summarizer for ${command}`);
  });
});

test("verified run timeline renders compact output badges and expensive retry gate", () => {
  const projection = read("web/company-console/app/lib/verified-task-run.ts");
  const component = read("web/company-console/app/components/console/VerifiedRunTimeline.tsx");

  assert.match(projection, /compressedCommandOutputs/);
  assert.match(projection, /expensiveRetryGate/);
  assert.match(component, /Raw available/);
  assert.match(component, /Compressed/);
  assert.match(component, /Compression failed; showing raw output/);
  assert.match(component, /Expensive retry gate/);
  assert.match(component, /Human approval required/);
});

test("backend run event writer enforces raw-output persistence contract", () => {
  const source = read("src/company_os/run_execution_events.rs");

  assert.match(source, /normalize_payload_for_raw_output_contract/);
  assert.match(source, /raw_output_contract/);
  assert.match(source, /raw_available/);
  assert.match(source, /compact_timeline/);
  assert.match(source, /SqlxJson\(payload\)/);
});

test("verified run timeline renders context budget and provider cost badges", () => {
  const projection = read("web/company-console/app/lib/verified-task-run.ts");
  const component = read("web/company-console/app/components/console/VerifiedRunTimeline.tsx");

  assert.match(projection, /contextBudget/);
  assert.match(projection, /providerCostBadges/);
  assert.match(projection, /estimatedTokens/);
  assert.match(projection, /actualCostUsd/);
  assert.match(component, /Context budget/);
  assert.match(component, /Provider \/ cost/);
  assert.match(component, /tokens/);
  assert.match(component, /budget exceeded/);
});
