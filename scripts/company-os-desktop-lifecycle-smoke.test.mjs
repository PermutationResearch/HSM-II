import assert from "node:assert/strict";
import { chmodSync, mkdtempSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { PHASES, runLifecycle } from "./company-os-desktop-lifecycle-smoke.mjs";

function hookResult(phase) {
  if (phase === "proof_receipt") return { receiptId: "receipt-proof", runId: "run-proof" };
  if (phase === "provider_failure") return { failureObserved: true, category: "provider_unavailable" };
  if (phase === "provider_recovery") return { receiptId: "receipt-recovered", runId: "run-recovered" };
  if (phase === "upgrade") return { version: "2.0.0" };
  if (phase === "rollback") return { version: "1.0.0" };
  return { observed: true };
}

function fixture() {
  const root = mkdtempSync(join(tmpdir(), "company-os-desktop-lifecycle-"));
  const candidate = join(root, "Company-OS.dmg");
  const hooks = join(root, "hooks");
  const evidence = join(root, "evidence", "lifecycle.json");
  writeFileSync(candidate, "immutable-candidate");
  mkdirSync(hooks);
  for (const phase of PHASES) {
    const hook = join(hooks, phase);
    writeFileSync(hook, `#!/bin/sh\nprintf '%s\\n' '${JSON.stringify(hookResult(phase))}'\n`);
    chmodSync(hook, 0o700);
  }
  return { root, candidate, hooks, evidence };
}

test("records every clean-machine lifecycle phase against one immutable candidate", () => {
  const { candidate, hooks, evidence } = fixture();
  const record = runLifecycle({ candidate, hooks_dir: hooks, evidence, candidate_id: "rc-arm64-test" });
  assert.equal(record.status, "passed");
  assert.deepEqual(record.phases.map((phase) => phase.name), PHASES);
  assert.equal(record.phases.find((phase) => phase.name === "proof_receipt").details.receiptId, "receipt-proof");
  assert.equal(record.phases.find((phase) => phase.name === "provider_recovery").details.receiptId, "receipt-recovered");
  assert.equal(JSON.parse(readFileSync(evidence, "utf8")).candidate.sha256.length, 64);
});

test("fails closed when a required phase is absent or reports skipped", () => {
  const missing = fixture();
  writeFileSync(join(missing.hooks, "rollback"), "not executable\n");
  chmodSync(join(missing.hooks, "rollback"), 0o600);
  assert.throws(
    () => runLifecycle({ candidate: missing.candidate, hooks_dir: missing.hooks, evidence: missing.evidence }),
    /rollback hook is not executable/,
  );
  assert.equal(JSON.parse(readFileSync(missing.evidence, "utf8")).status, "failed");

  const skipped = fixture();
  const proof = join(skipped.hooks, "proof_receipt");
  writeFileSync(proof, "#!/bin/sh\nprintf '%s\\n' '{\"skipped\":true}'\n");
  chmodSync(proof, 0o700);
  assert.throws(
    () => runLifecycle({ candidate: skipped.candidate, hooks_dir: skipped.hooks, evidence: skipped.evidence }),
    /proof_receipt reported skipped/,
  );
});

test("fails closed when proof or recovery lacks a durable receipt", () => {
  const proof = fixture();
  const hook = join(proof.hooks, "proof_receipt");
  writeFileSync(hook, "#!/bin/sh\nprintf '%s\\n' '{\"runId\":\"only-run\"}'\n");
  chmodSync(hook, 0o700);
  assert.throws(
    () => runLifecycle({ candidate: proof.candidate, hooks_dir: proof.hooks, evidence: proof.evidence }),
    /proof_receipt did not return receiptId/,
  );
});
