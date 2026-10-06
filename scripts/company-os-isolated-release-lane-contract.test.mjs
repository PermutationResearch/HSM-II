#!/usr/bin/env node

import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { spawnSync } from "node:child_process";

const root = resolve(import.meta.dirname, "..");
const recipePath = join(root, "config", "company-os-isolated-release-lane.env");
const laneVariables = [
  "HSM_COMPANY_OS_DATABASE_URL",
  "HSM_COMPANY_OS_MIGRATION_DATABASE_URL",
  "HSM_COMPANY_OS_EXECUTOR_DATABASE_URL",
  "HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL",
  "HSM_COMPANY_OS_READ_ONLY_DATABASE_URL",
  "HSM_COMPANY_OS_HUMAN_EXCHANGE_DATABASE_URL",
];
const fixtureInputs = {
  HSM_RELEASE_LANE_RUNTIME_PASSWORD_URLENCODED: "fixture-runtime-secret",
  HSM_RELEASE_LANE_MIGRATION_PASSWORD_URLENCODED: "fixture-migration-secret",
  HSM_RELEASE_LANE_EXECUTOR_PASSWORD_URLENCODED: "fixture-executor-secret",
  HSM_RELEASE_LANE_RECONCILIATION_PASSWORD_URLENCODED: "fixture-reconciliation-secret",
  HSM_RELEASE_LANE_READ_ONLY_PASSWORD_URLENCODED: "fixture-readonly-secret",
  HSM_RELEASE_LANE_HUMAN_EXCHANGE_PASSWORD_URLENCODED: "fixture-human-exchange-secret",
};

function sourceRecipe(path, overrides = {}) {
  const script = String.raw`set -euo pipefail
source "$1"
printf '%s\0' "$HSM_COMPANY_OS_IGNORE_ENV_FILES"
printf '%s\0' "$HSM_COMPANY_OS_DATABASE_URL"
printf '%s\0' "$HSM_COMPANY_OS_MIGRATION_DATABASE_URL"
printf '%s\0' "$HSM_COMPANY_OS_EXECUTOR_DATABASE_URL"
printf '%s\0' "$HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL"
printf '%s\0' "$HSM_COMPANY_OS_READ_ONLY_DATABASE_URL"
printf '%s\0' "$HSM_COMPANY_OS_HUMAN_EXCHANGE_DATABASE_URL"
`;
  return spawnSync("/bin/bash", ["--noprofile", "--norc", "-c", script, "contract", path], {
    cwd: scratch,
    env: {
      PATH: "/nonexistent",
      HOME: scratch,
      TMPDIR: scratch,
      ...fixtureInputs,
      ...overrides,
    },
    encoding: "buffer",
  });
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

function assertRefused(name, path, overrides = {}) {
  const result = sourceRecipe(path, overrides);
  assert.notEqual(result.status, 0, `${name}: invalid recipe must be refused`);
  assert.equal(result.stdout.length, 0, `${name}: refusal must occur before lane values are emitted`);
}

const scratch = mkdtempSync(join(tmpdir(), "company-os-release-lane-contract-"));
try {
  const source = readFileSync(recipePath, "utf8");
  const before = readdirSync(scratch);
  const valid = sourceRecipe(recipePath);
  assert.equal(valid.status, 0, valid.stderr.toString("utf8"));
  assert.deepEqual(readdirSync(scratch), before, "sourcing the recipe must not write files");

  const values = valid.stdout.toString("utf8").split("\0");
  values.pop();
  assert.equal(values.length, laneVariables.length + 1, "recipe must emit isolation flag plus six lanes");
  assert.equal(values[0], "1", "repository env files must be ignored");

  const urls = values.slice(1).map((value, index) => {
    assert.ok(value, `${laneVariables[index]} must be set`);
    assert.doesNotThrow(() => new URL(value), `${laneVariables[index]} must be a well-formed URL`);
    return new URL(value);
  });
  assert.equal(new Set(urls.map((url) => url.username)).size, 6, "all six login principals must be distinct");
  assert.equal(urls[5].username, "company_release_human_exchange_login");
  assert.equal(
    new Set(urls.map((url) => `${url.hostname}:${url.port}/${url.pathname.slice(1)}`)).size,
    1,
    "all six lanes must share one explicit host, port, and database target",
  );
  assert.equal(urls[0].hostname, "127.0.0.1");
  assert.equal(urls[0].port, "55432");
  assert.equal(urls[0].pathname, "/hsm_company_os_release_lane");
  assert.notEqual(urls[0].pathname, "/hsm_company_os");
  assert.notEqual(urls[5].password, urls[0].password, "human exchange must use its own password");

  assertRefused(
    "missing lane",
    writeMutant(
      "missing-lane.env",
      replaceExactlyOnce(
        source,
        'local read_only_url="postgresql://${read_only_login}:${HSM_RELEASE_LANE_READ_ONLY_PASSWORD_URLENCODED}@${HSM_RELEASE_LANE_HOST}:${HSM_RELEASE_LANE_PORT}/${HSM_RELEASE_LANE_DATABASE}"',
        'local read_only_url=""',
        "missing lane",
      ),
    ),
  );
  assertRefused(
    "duplicate principal",
    writeMutant(
      "duplicate-principal.env",
      replaceExactlyOnce(
        source,
        'local read_only_login="company_release_readonly_login"',
        'local read_only_login="company_release_runtime_login"',
        "duplicate principal",
      ),
    ),
  );
  assertRefused(
    "malformed URL",
    writeMutant(
      "malformed-url.env",
      replaceExactlyOnce(
        source,
        'local migration_url="postgresql://',
        'local migration_url="not-a-postgres-url://',
        "malformed URL",
      ),
    ),
  );
  assertRefused(
    "target divergence",
    writeMutant(
      "target-divergence.env",
      replaceExactlyOnce(
        source,
        'local executor_url="postgresql://${executor_login}:${HSM_RELEASE_LANE_EXECUTOR_PASSWORD_URLENCODED}@${HSM_RELEASE_LANE_HOST}:${HSM_RELEASE_LANE_PORT}/${HSM_RELEASE_LANE_DATABASE}"',
        'local executor_url="postgresql://${executor_login}:${HSM_RELEASE_LANE_EXECUTOR_PASSWORD_URLENCODED}@${HSM_RELEASE_LANE_HOST}:${HSM_RELEASE_LANE_PORT}/${HSM_RELEASE_LANE_DATABASE}_other"',
        "target divergence",
      ),
    ),
  );
  assertRefused("operating database", recipePath, { HSM_RELEASE_LANE_DATABASE: "hsm_company_os" });

  const missingHumanExchange = { ...fixtureInputs };
  delete missingHumanExchange.HSM_RELEASE_LANE_HUMAN_EXCHANGE_PASSWORD_URLENCODED;
  const missingHumanExchangeResult = spawnSync(
    "/bin/bash",
    ["--noprofile", "--norc", "-c", 'set -euo pipefail; source "$1"', "contract", recipePath],
    { cwd: scratch, env: { PATH: "/nonexistent", HOME: scratch, TMPDIR: scratch, ...missingHumanExchange }, encoding: "buffer" },
  );
  assert.notEqual(missingHumanExchangeResult.status, 0, "missing human exchange password must be refused");
  assert.equal(missingHumanExchangeResult.stdout.length, 0, "missing human exchange password must not emit lane values");

  const partialInputs = { ...fixtureInputs };
  delete partialInputs.HSM_RELEASE_LANE_EXECUTOR_PASSWORD_URLENCODED;
  const partial = spawnSync(
    "/bin/bash",
    ["--noprofile", "--norc", "-c", 'set -euo pipefail; source "$1"', "contract", recipePath],
    { cwd: scratch, env: { PATH: "/nonexistent", HOME: scratch, TMPDIR: scratch, ...partialInputs }, encoding: "buffer" },
  );
  assert.notEqual(partial.status, 0, "partial operator inputs must be refused");
  assert.equal(partial.stdout.length, 0, "partial input refusal must not emit lane values");

  console.log("company-os isolated release-lane recipe contract: PASS");
} finally {
  rmSync(scratch, { recursive: true, force: true });
}
