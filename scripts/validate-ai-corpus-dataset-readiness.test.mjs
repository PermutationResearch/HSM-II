import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

import { validateDatasetReadiness } from "./validate-ai-corpus-dataset-readiness.mjs";

const manifest = JSON.parse(
  readFileSync(new URL("../config/ai-corpus-dataset-readiness.v1.json", import.meta.url), "utf8"),
);

test("current corpus dataset manifest is honestly not ready and performs no export", () => {
  const validated = validateDatasetReadiness(manifest);
  assert.equal(validated.ready, false);
  assert.equal(validated.exportPerformed, false);
  assert.equal(validated.remoteUploadPerformed, false);
  assert.ok(validated.gates.some((gate) => gate.required && gate.status !== "pass"));
});

test("validator rejects premature readiness or export", () => {
  assert.throws(
    () => validateDatasetReadiness({ ...manifest, ready: true }),
    /ready must equal/,
  );
  assert.throws(
    () => validateDatasetReadiness({ ...manifest, exportPerformed: true }),
    /export requires every required gate to pass/,
  );
});

test("validator rejects private paths and credential-shaped evidence", () => {
  const withEvidence = (evidence) => ({
    ...manifest,
    gates: manifest.gates.map((gate, index) => index === 0 ? { ...gate, evidence } : gate),
  });
  assert.throws(() => validateDatasetReadiness(withEvidence("/Users/example/private.jsonl")), /private path/);
  assert.throws(() => validateDatasetReadiness(withEvidence("token sk-proj-abcdefghijklmnopqrstuvwxyz123456")), /credential/);
});
