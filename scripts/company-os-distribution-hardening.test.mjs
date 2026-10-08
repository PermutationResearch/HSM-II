import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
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
const roleBootstrap = join(root, "infrastructure/docker/postgres-init/10-company-os-roles.sh");
const databaseBootstrap = join(root, "crates/company-os-core/src/database.rs");
const requiredCredentials = [
  "COMPANY_OS_SUPERUSER_PASSWORD",
  "COMPANY_OS_MIGRATION_PASSWORD",
  "COMPANY_OS_RUNTIME_PASSWORD",
  "COMPANY_OS_EXECUTOR_PASSWORD",
  "COMPANY_OS_RECONCILER_PASSWORD",
  "COMPANY_OS_READONLY_PASSWORD",
  "COMPANY_OS_VCS_BROKER_PASSWORD",
  "COMPANY_OS_API_TOKEN",
];

const fixtureImage =
  "ghcr.io/permutationresearch/company-os@sha256:" + "a".repeat(64);

function runInstall(dir) {
  return spawnSync("bash", [
    install,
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

test("canonical backup utility protects private artifacts and refuses existing or symlink targets", () => {
  // The shell surface now delegates to the typed runner. Mocking psql cannot
  // intercept the utility's SQLx role verification, and testing that removed
  // shell implementation gives no coverage of the actual filesystem owner.
  // Execute its Rust artifact tests, which use real files and dangling links.
  const result = spawnSync("bash", [
    "scripts/cargo-reliable.sh", "test", "-p", "company-os-db-cli",
    "--bin", "company-os-db", "tests::", "--", "--test-threads=1",
  ], { cwd: root, env: process.env, encoding: "utf8", timeout: 180_000 });
  assert.equal(result.status, 0, result.error?.message ?? result.stderr + result.stdout);
  for (const check of [
    "existing_files_and_symlinks_are_refused",
    "a_pre_created_dump_file_keeps_owner_only_mode_when_truncated",
    "private_writes_refuse_to_clobber_and_are_owner_only",
  ]) {
    assert.ok(result.stdout.includes(`test tests::${check} ... ok`), result.stdout);
  }
});
