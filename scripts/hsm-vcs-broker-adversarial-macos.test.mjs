import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

const harness = readFileSync(new URL("./hsm-vcs-broker-adversarial-macos.sh", import.meta.url), "utf8");

function phaseBody(phase) {
  const match = harness.match(new RegExp(`\\n\\s*${phase}\\)\\n([\\s\\S]*?)\\n\\s*;;`));
  return match?.[1] ?? "";
}

test("pre-opened source mutation is released before import at the admitted barrier", () => {
  const admitted = phaseBody("admitted");
  const prePublish = phaseBody("pre_publish");

  assert.match(admitted, /preopened_mutate/);
  assert.match(admitted, /pre-import|import window/i);
  assert.doesNotMatch(prePublish, /preopened_mutate/);
});
