import test from "node:test";
import assert from "node:assert/strict";
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { spawnSync } from "node:child_process";

const ROOT = resolve(new URL("..", import.meta.url).pathname);
const GATE = "scripts/company-os-sacred-loops-release-gate.sh";
const RECIPE = "config/company-os-isolated-release-lane.env";
const OPERATING = "postgres://hsm:hsm@127.0.0.1:5432/hsm_company_os";
const PASSWORDS = {
  HSM_RELEASE_LANE_RUNTIME_PASSWORD_URLENCODED: "fixture-runtime-secret",
  HSM_RELEASE_LANE_MIGRATION_PASSWORD_URLENCODED: "fixture-migration-secret",
  HSM_RELEASE_LANE_EXECUTOR_PASSWORD_URLENCODED: "fixture-executor-secret",
  HSM_RELEASE_LANE_RECONCILIATION_PASSWORD_URLENCODED: "fixture-reconciliation-secret",
  HSM_RELEASE_LANE_READ_ONLY_PASSWORD_URLENCODED: "fixture-readonly-secret",
};

// Run the real gate and recipe from a fixture root whose release-lane proof only
// records that it was reached, so no database, cargo, or release digest runs.
function runGate(env) {
  const fixture = mkdtempSync(join(tmpdir(), "company-os-sacred-gate-"));
  mkdirSync(join(fixture, "scripts"));
  mkdirSync(join(fixture, "config"));
  copyFileSync(join(ROOT, GATE), join(fixture, GATE));
  copyFileSync(join(ROOT, RECIPE), join(fixture, RECIPE));
  const marker = join(fixture, "proof-invoked");
  const proof = join(fixture, "scripts/company-os-release-lane-proof.sh");
  writeFileSync(proof, `#!/bin/bash\nprintf '%s\\n' "$HSM_RELEASE_LANE_RUN" > '${marker}'\n`, "utf8");
  chmodSync(proof, 0o755);
  try {
    const result = spawnSync("/bin/bash", [join(fixture, GATE)], {
      cwd: fixture,
      env: { PATH: "/usr/bin:/bin", HOME: fixture, TMPDIR: fixture, ...env },
      encoding: "utf8",
    });
    const proofRun = existsSync(marker) ? readFileSync(marker, "utf8").trim() : null;
    return { ...result, proofRun };
  } finally {
    rmSync(fixture, { recursive: true, force: true });
  }
}

function assertRefused(result, pattern) {
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stderr, pattern);
  assert.equal(result.proofRun, null, "a refused gate must never reach the sacred-loop proof");
}

test("refuses without the explicit release-lane authorization", () => {
  const result = runGate({ ...PASSWORDS, HSM_COMPANY_OS_DATABASE_URL: OPERATING });
  assertRefused(result, /HSM_RELEASE_LANE_RUN=1/);
});

test("refuses when no operating database is named to prove the lane distinct from", () => {
  const result = runGate({ ...PASSWORDS, HSM_RELEASE_LANE_RUN: "1" });
  assertRefused(result, /no operating database URL is set/);
});

test("refuses when the release-lane recipe rejects its inputs", () => {
  const { HSM_RELEASE_LANE_READ_ONLY_PASSWORD_URLENCODED: _omitted, ...fourPasswords } = PASSWORDS;
  const result = runGate({ ...fourPasswords, HSM_RELEASE_LANE_RUN: "1", HSM_COMPANY_OS_DATABASE_URL: OPERATING });
  assertRefused(result, /recipe refused its inputs/);
});

test("refuses a release lane that is the database the run audits, however it is spelled", () => {
  const result = runGate({
    ...PASSWORDS,
    HSM_RELEASE_LANE_RUN: "1",
    HSM_COMPANY_OS_DATABASE_URL: "postgresql://hsm@localhost:55432/hsm_company_os_release_lane?sslmode=disable",
  });
  assertRefused(result, /127\.0\.0\.1:55432\/hsm_company_os_release_lane is a database this run already names as operating/);
});

test("refuses when any inherited lane, not only the primary one, names the release target", () => {
  const result = runGate({
    ...PASSWORDS,
    HSM_RELEASE_LANE_RUN: "1",
    HSM_COMPANY_OS_DATABASE_URL: OPERATING,
    HSM_COMPANY_OS_MIGRATION_DATABASE_URL: "postgres://owner:x@127.0.0.1:55432/hsm_company_os_release_lane",
  });
  assertRefused(result, /already names as operating/);
});

test("refuses an inherited lane URL it cannot resolve to a database target", () => {
  const result = runGate({
    ...PASSWORDS,
    HSM_RELEASE_LANE_RUN: "1",
    HSM_COMPANY_OS_DATABASE_URL: "postgres:///hsm_company_os",
  });
  assertRefused(result, /HSM_COMPANY_OS_DATABASE_URL is not a parseable/);
});

test("delegates to the guarded release-lane proof when all five lanes are isolated", () => {
  const result = runGate({ ...PASSWORDS, HSM_RELEASE_LANE_RUN: "1", HSM_COMPANY_OS_DATABASE_URL: OPERATING });
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.proofRun, "1", "the proof must run under the explicit release-lane authorization");
  assert.match(result.stdout, /isolated target 127\.0\.0\.1:55432\/hsm_company_os_release_lane on all five lanes/);
  for (const secret of Object.values(PASSWORDS)) {
    assert.ok(!result.stdout.includes(secret) && !result.stderr.includes(secret), "lane passwords must never be printed");
  }
});

test("market readiness records sacred loops as a release gate through the isolated-lane gate", () => {
  const readiness = readFileSync(resolve(ROOT, "scripts/company-os-market-readiness.sh"), "utf8");
  assert.match(readiness, /run_step "Sacred loops" \\\n\s+bash "\$ROOT\/scripts\/company-os-sacred-loops-release-gate\.sh"/);
});
