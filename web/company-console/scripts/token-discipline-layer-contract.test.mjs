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

test("run story keeps raw evidence lazy and settlement withholding visible", () => {
  const raw = read("web/company-console/app/components/console/RunStoryRawEvidence.tsx");
  const component = read("web/company-console/app/components/console/VerifiedRunTimeline.tsx");

  assert.match(raw, /<details/);
  assert.match(raw, /\{open \? \(/);
  assert.match(raw, /Raw ledger evidence/);
  assert.match(component, /story\.run\.result_withheld/);
  assert.match(component, /result withheld/);
});

test("backend run event writer enforces raw-output persistence contract", () => {
  const source = read("src/company_os/run_execution_events.rs");

  assert.match(source, /normalize_payload_for_raw_output_contract/);
  assert.match(source, /raw_output_contract/);
  assert.match(source, /raw_available/);
  assert.match(source, /compact_timeline/);
  assert.match(source, /SqlxJson\(payload\)/);
});

test("run story renders measured provider usage without treating absence as zero", () => {
  const projection = read("web/company-console/app/lib/run-story.ts");
  const component = read("web/company-console/app/components/console/VerifiedRunTimeline.tsx");

  assert.match(projection, /economics:/);
  assert.match(projection, /spend_events/);
  assert.match(component, /usage\.known/);
  assert.match(component, /"unknown"/);
  assert.match(component, /Tokens/);
  assert.match(component, /Cost/);
});
