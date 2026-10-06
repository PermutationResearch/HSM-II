#!/usr/bin/env node
// Deterministic, no-database contract for scripts/company-os-release-lane-provision.sh.
// It proves the input gates refuse before any plan is printed, that the dry-run
// plan names the recipe's six principals and never leaks a password, and that
// each refusal is bound to its guard (an anchored mutant that removes the guard
// must let the bad input through).

import assert from "node:assert/strict";
import { mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { spawnSync } from "node:child_process";

const root = resolve(import.meta.dirname, "..");
const scriptPath = join(root, "scripts", "company-os-release-lane-provision.sh");
const fixtureInputs = {
  HSM_RELEASE_LANE_ADMIN_URL: "postgresql://fixture_admin:fixture-admin-secret@127.0.0.1:5432/postgres",
  HSM_RELEASE_LANE_HOST: "127.0.0.1",
  HSM_RELEASE_LANE_PORT: "5432",
  HSM_RELEASE_LANE_DATABASE: "hsm_company_os_release_lane",
  HSM_RELEASE_LANE_RUNTIME_PASSWORD_URLENCODED: "fixture-runtime-secret",
  HSM_RELEASE_LANE_MIGRATION_PASSWORD_URLENCODED: "fixture-migration-secret",
  HSM_RELEASE_LANE_EXECUTOR_PASSWORD_URLENCODED: "fixture-executor-secret",
  HSM_RELEASE_LANE_RECONCILIATION_PASSWORD_URLENCODED: "fixture-reconciliation-secret",
  HSM_RELEASE_LANE_READ_ONLY_PASSWORD_URLENCODED: "fixture-readonly-secret",
  HSM_RELEASE_LANE_HUMAN_EXCHANGE_PASSWORD_URLENCODED: "fixture-human-exchange-secret",
};
const secrets = [
  "fixture-admin-secret",
  ...Object.entries(fixtureInputs)
    .filter(([name]) => name.endsWith("_PASSWORD_URLENCODED"))
    .map(([, value]) => value),
];
const expectedLogins = [
  "company_release_runtime_login",
  "company_release_migration_login",
  "company_release_executor_login",
  "company_release_reconciliation_login",
  "company_release_readonly_login",
  "company_release_human_exchange_login",
];

const scratch = mkdtempSync(join(tmpdir(), "company-os-release-lane-provision-"));

function runDry(path, overrides = {}, unset = []) {
  const env = { PATH: "/nonexistent", HOME: scratch, TMPDIR: scratch, ...fixtureInputs, ...overrides };
  for (const name of unset) delete env[name];
  return spawnSync("/bin/bash", ["--noprofile", "--norc", path, "--dry-run"], {
    cwd: scratch,
    env,
    encoding: "utf8",
  });
}

function assertRefused(name, path, overrides = {}, unset = []) {
  const result = runDry(path, overrides, unset);
  assert.notEqual(result.status, 0, `${name}: invalid input must be refused`);
  assert.equal(result.stdout, "", `${name}: refusal must occur before the plan is printed`);
  assert.match(result.stderr, /company-os release-lane provision: /, `${name}: refusal must name itself`);
  for (const secret of secrets) {
    assert.ok(!result.stderr.includes(secret), `${name}: refusal must not print a secret`);
  }
}

function replaceExactlyOnce(source, needle, replacement, label) {
  const first = source.indexOf(needle);
  assert.notEqual(first, -1, `${label}: mutation anchor must exist`);
  assert.equal(source.indexOf(needle, first + needle.length), -1, `${label}: mutation anchor must be unique`);
  return source.replace(needle, replacement);
}

function writeMutant(name, source) {
  const path = join(scratch, name);
  writeFileSync(path, source);
  return path;
}

try {
  const source = readFileSync(scriptPath, "utf8");
  const before = readdirSync(scratch);

  const valid = runDry(scriptPath);
  assert.equal(valid.status, 0, valid.stderr);
  assert.deepEqual(readdirSync(scratch), before, "a dry run must not write files");
  assert.match(valid.stdout, /release lane target: 127\.0\.0\.1:5432\/hsm_company_os_release_lane/);
  for (const login of expectedLogins) {
    assert.ok(valid.stdout.includes(login), `plan must name ${login}`);
  }
  assert.match(valid.stdout, /OWNER hsm_company_migration_owner/);
  assert.match(valid.stdout, /pgcrypto, vector/);
  assert.match(valid.stdout, /require capability roles: .*hsm_company_human_exchange/);
  assert.match(valid.stdout, /GRANT hsm_company_human_exchange TO company_release_human_exchange_login WITH INHERIT FALSE, SET TRUE/);
  assert.match(valid.stdout, /dry run: no connection made/);
  const output = valid.stdout + valid.stderr;
  for (const secret of secrets) {
    assert.ok(!output.includes(secret), "dry run must never print a password");
  }

  assertRefused("operating database", scriptPath, { HSM_RELEASE_LANE_DATABASE: "hsm_company_os" });
  assertRefused("missing password", scriptPath, {}, ["HSM_RELEASE_LANE_EXECUTOR_PASSWORD_URLENCODED"]);
  assertRefused("missing human exchange password", scriptPath, {}, ["HSM_RELEASE_LANE_HUMAN_EXCHANGE_PASSWORD_URLENCODED"]);
  assertRefused("raw delimiter in password", scriptPath, { HSM_RELEASE_LANE_RUNTIME_PASSWORD_URLENCODED: "bad@pass" });
  assertRefused("missing admin URL", scriptPath, {}, ["HSM_RELEASE_LANE_ADMIN_URL"]);
  assertRefused("admin URL without explicit port", scriptPath, {
    HSM_RELEASE_LANE_ADMIN_URL: "postgresql://fixture_admin:fixture-admin-secret@127.0.0.1/postgres",
  });
  assertRefused("admin and lane target divergence", scriptPath, {
    HSM_RELEASE_LANE_ADMIN_URL: "postgresql://fixture_admin:fixture-admin-secret@127.0.0.1:55432/postgres",
  });
  assertRefused("malformed lane database", scriptPath, { HSM_RELEASE_LANE_DATABASE: "release-lane; DROP" });

  // Each refusal must be bound to its guard: removing the guard lets the input through.
  const withoutOperatingGuard = writeMutant(
    "without-operating-guard.sh",
    replaceExactlyOnce(
      source,
      '[[ "$HSM_RELEASE_LANE_DATABASE" != "hsm_company_os" ]] \\\n  || fail "refusing the operating database hsm_company_os"',
      "true",
      "operating-database guard",
    ),
  );
  const operatingLeak = runDry(withoutOperatingGuard, { HSM_RELEASE_LANE_DATABASE: "hsm_company_os" });
  assert.equal(operatingLeak.status, 0, "mutant without the operating-database guard must accept hsm_company_os, proving the guard is what refuses it");

  const withoutDivergenceGuard = writeMutant(
    "without-divergence-guard.sh",
    replaceExactlyOnce(
      source,
      'if [[ "$admin_host" != "$HSM_RELEASE_LANE_HOST" || "$admin_port" != "$HSM_RELEASE_LANE_PORT" ]]; then',
      "if false; then",
      "admin/lane divergence guard",
    ),
  );
  const divergenceLeak = runDry(withoutDivergenceGuard, {
    HSM_RELEASE_LANE_ADMIN_URL: "postgresql://fixture_admin:fixture-admin-secret@127.0.0.1:55432/postgres",
  });
  assert.equal(divergenceLeak.status, 0, "mutant without the divergence guard must accept a divergent admin URL, proving the guard is what refuses it");

  console.log("company-os release-lane provision contract: PASS");
} finally {
  rmSync(scratch, { recursive: true, force: true });
}
