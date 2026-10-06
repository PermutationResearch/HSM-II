import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  chmodSync,
  lstatSync,
  mkdtempSync,
  mkdirSync,
  readFileSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";

const root = resolve(import.meta.dirname, "..");
const install = join(root, "install.sh");
const backup = join(root, "scripts/company_os_backup.sh");
const roleBootstrap = join(root, "infrastructure/docker/postgres-init/10-company-os-roles.sh");
const databaseBootstrap = join(root, "crates/company-os-core/src/database.rs");
const requiredCredentials = [
  "COMPANY_OS_SUPERUSER_PASSWORD",
  "COMPANY_OS_MIGRATION_PASSWORD",
  "COMPANY_OS_RUNTIME_PASSWORD",
  "COMPANY_OS_EXECUTOR_PASSWORD",
  "COMPANY_OS_RECONCILER_PASSWORD",
  "COMPANY_OS_READONLY_PASSWORD",
  "COMPANY_OS_HUMAN_EXCHANGE_PASSWORD",
  "COMPANY_OS_VCS_BROKER_PASSWORD",
  "COMPANY_OS_API_TOKEN",
];

const fixtureImage =
  "ghcr.io/permutationresearch/company-os@sha256:" + "a".repeat(64);

function runInstall(dir, extraArgs = []) {
  return spawnSync("bash", [
    install,
    ...extraArgs,
    "--dir",
    dir,
    "--image",
    fixtureImage,
    "--no-start",
    "--no-open",
  ], {
    cwd: root,
    encoding: "utf8",
  });
}

test("installer creates and reuses only a complete owner-only credential file", () => {
  const dir = mkdtempSync(join(tmpdir(), "hsm-install-hardening-"));
  const first = runInstall(dir);
  assert.equal(first.status, 0, first.stderr);
  const envFile = join(dir, ".env");
  assert.equal(lstatSync(envFile).mode & 0o777, 0o600);
  const body = readFileSync(envFile, "utf8");
  for (const key of requiredCredentials) {
    assert.match(body, new RegExp("^" + key + "=.+$", "m"));
  }
  assert.equal(runInstall(dir).status, 0);

  chmodSync(envFile, 0o644);
  const permissive = runInstall(dir);
  assert.notEqual(permissive.status, 0);
  assert.match(permissive.stderr, /mode 0600/);
});

test("installer adds one human exchange credential to an older private install", () => {
  const dir = mkdtempSync(join(tmpdir(), "hsm-install-human-exchange-"));
  const first = runInstall(dir);
  assert.equal(first.status, 0, first.stderr);
  const envFile = join(dir, ".env");
  const original = readFileSync(envFile, "utf8");
  const missingCredential = original.replace(/^COMPANY_OS_HUMAN_EXCHANGE_PASSWORD=.*\n/m, "");
  assert.notEqual(missingCredential, original, "fresh install must generate a human exchange password");
  writeFileSync(envFile, missingCredential, { mode: 0o600 });

  const upgrade = runInstall(dir, ["--upgrade"]);
  assert.equal(upgrade.status, 0, upgrade.stderr);
  const upgraded = readFileSync(envFile, "utf8");
  assert.equal(lstatSync(envFile).mode & 0o777, 0o600);
  assert.match(upgraded, /^COMPANY_OS_HUMAN_EXCHANGE_PASSWORD=.+$/m);
  assert.equal((upgraded.match(/^COMPANY_OS_HUMAN_EXCHANGE_PASSWORD=/gm) ?? []).length, 1);
  const newPassword = upgraded.match(/^COMPANY_OS_HUMAN_EXCHANGE_PASSWORD=(.+)$/m)?.[1];
  const rollback = readFileSync(join(dir, ".env.rollback"), "utf8");
  assert.equal(rollback.match(/^COMPANY_OS_HUMAN_EXCHANGE_PASSWORD=(.+)$/m)?.[1], newPassword,
    "rollback configuration must retain the same newly provisioned password");
  for (const line of missingCredential.split("\n").filter((line) => line.includes("_PASSWORD=") || line.startsWith("COMPANY_OS_API_TOKEN="))) {
    assert.ok(upgraded.split("\n").includes(line), `upgrade must preserve ${line.split("=")[0]}`);
  }
  const rerun = runInstall(dir);
  assert.equal(rerun.status, 0, rerun.stderr);
  assert.equal(readFileSync(envFile, "utf8"), upgraded, "rerun must not rotate the new credential");

  const emptyCredential = upgraded.replace(/^COMPANY_OS_HUMAN_EXCHANGE_PASSWORD=.+$/m, "COMPANY_OS_HUMAN_EXCHANGE_PASSWORD=");
  writeFileSync(envFile, emptyCredential, { mode: 0o600 });
  const invalid = runInstall(dir);
  assert.notEqual(invalid.status, 0, "empty existing credential must be refused");
  assert.match(invalid.stderr, /missing non-empty COMPANY_OS_HUMAN_EXCHANGE_PASSWORD/);
  assert.equal(readFileSync(envFile, "utf8"), emptyCredential, "invalid credential must not be repaired silently");

  const duplicateCredential = `${upgraded}COMPANY_OS_HUMAN_EXCHANGE_PASSWORD=duplicate\n`;
  writeFileSync(envFile, duplicateCredential, { mode: 0o600 });
  const duplicate = runInstall(dir);
  assert.notEqual(duplicate.status, 0, "duplicate credential must be refused");
  assert.match(duplicate.stderr, /duplicate COMPANY_OS_HUMAN_EXCHANGE_PASSWORD/);
  assert.equal(readFileSync(envFile, "utf8"), duplicateCredential, "duplicate credential must not be rewritten");
});

test("installer rejects symlink and incomplete credential reuse", () => {
  const symlinkDir = mkdtempSync(join(tmpdir(), "hsm-install-symlink-"));
  symlinkSync("/dev/null", join(symlinkDir, ".env"));
  const symlink = runInstall(symlinkDir);
  assert.notEqual(symlink.status, 0);
  assert.match(symlink.stderr, /regular non-symlink file/);

  const incompleteDir = mkdtempSync(join(tmpdir(), "hsm-install-incomplete-"));
  mkdirSync(incompleteDir, { recursive: true });
  writeFileSync(
    join(incompleteDir, ".env"),
    "COMPANY_OS_RUNTIME_PASSWORD=present\n",
    { mode: 0o600 },
  );
  const incomplete = runInstall(incompleteDir);
  assert.notEqual(incomplete.status, 0);
  assert.match(incomplete.stderr, /missing non-empty COMPANY_OS_SUPERUSER_PASSWORD/);
});

test("role bootstrap revokes and runtime validates public schema CREATE", () => {
  const roles = readFileSync(roleBootstrap, "utf8");
  const database = readFileSync(databaseBootstrap, "utf8");
  assert.match(roles, /REVOKE CREATE ON SCHEMA public FROM PUBLIC;/);
  assert.match(database, /grant_row\.grantee=0/);
  assert.match(database, /PUBLIC must not have CREATE on schema public/);
});

test("backup uses private atomic files and rejects existing or symlink targets", () => {
  const dir = mkdtempSync(join(tmpdir(), "hsm-backup-hardening-"));
  const bin = join(dir, "bin");
  mkdirSync(bin);
  const psql = join(bin, "psql");
  writeFileSync(
    psql,
    [
      "#!/usr/bin/env bash",
      'args="$*"',
      'if [[ "$args" == *"pg_auth_members"* ]]; then',
      '  printf "%s\\n" "hsm_review_ledger_owner|hsm_company_migration_owner|t|t|t" "hsm_vcs_broker|hsm_company_migration_owner|t|t|t" "hsm_vcs_broker|hsm_vcs_broker_login|f|f|t" "hsm_vcs_ledger_client|hsm_company_migration_owner|t|t|t" "hsm_vcs_ledger_owner|hsm_company_migration_owner|t|t|t"',
      "elif [[ \"$args\" == *\"rolname='hsm_vcs_broker_login'\"* ]]; then printf \"t|f|f|f|f|f|f|4\\\\n\"",
      "elif [[ \"$args\" == *\"rolname='hsm_vcs_ledger_owner'\"* || \"$args\" == *\"rolname='hsm_vcs_ledger_client'\"* || \"$args\" == *\"rolname='hsm_vcs_broker'\"* || \"$args\" == *\"rolname='hsm_review_ledger_owner'\"* ]]; then printf \"f|f|f|f|f|f|f|-1\\\\n\"",
      "else printf \"f|t|f|f|f|f|%s|-1\\\\n\" \"$([[ \"$args\" == *\"rolname='hsm_admin'\"* ]] && echo t || echo f)\"",
      "fi",
      "",
    ].join("\n"),
    { mode: 0o700 },
  );
  const pgDump = join(bin, "pg_dump");
  writeFileSync(
    pgDump,
    [
      "#!/usr/bin/env bash",
      'out=""',
      'while [[ $# -gt 0 ]]; do if [[ "$1" == "--file" ]]; then out="$2"; shift 2; else shift; fi; done',
      'printf "GRANT SELECT ON proof TO hsm_company_readonly;\\n" >"$out"',
      "",
    ].join("\n"),
    { mode: 0o700 },
  );

  const output = join(dir, "company.sql");
  const env = {
    ...process.env,
    PATH: bin + ":" + process.env.PATH,
    HSM_COMPANY_OS_DATABASE_URL: "postgres://fixture",
  };
  execFileSync("bash", [backup, "--output", output], {
    cwd: root,
    env,
    encoding: "utf8",
  });
  assert.equal(lstatSync(output).mode & 0o777, 0o600);
  assert.equal(lstatSync(join(dir, "company.roles.sql")).mode & 0o777, 0o600);

  const exists = spawnSync("bash", [backup, "--output", output], {
    cwd: root,
    env,
    encoding: "utf8",
  });
  assert.notEqual(exists.status, 0);
  assert.match(exists.stderr, /refusing to overwrite/);

  const linked = join(dir, "linked.sql");
  symlinkSync("/dev/null", linked);
  const symlink = spawnSync("bash", [backup, "--output", linked], {
    cwd: root,
    env,
    encoding: "utf8",
  });
  assert.notEqual(symlink.status, 0);
  assert.match(symlink.stderr, /symlink backup target/);
});
