import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { resolve } from "node:path";
import test from "node:test";

const root = resolve(import.meta.dirname, "..");

test("canonical backup utility protects private artifacts and refuses existing or symlink targets", () => {
  // The shell surface now delegates to the typed runner. Mocking psql cannot
  // intercept the utility's SQLx role verification, and testing that removed
  // shell implementation gives no coverage of the actual filesystem owner.
  // Execute its Rust artifact tests, which use real files and dangling links.
  const result = spawnSync(
    "bash",
    [
      "scripts/cargo-reliable.sh",
      "test",
      "-p",
      "company-os-db-cli",
      "--bin",
      "company-os-db",
      "tests::",
      "--",
      "--test-threads=1",
    ],
    { cwd: root, env: process.env, encoding: "utf8", timeout: 180_000 },
  );
  assert.equal(result.status, 0, result.error?.message ?? result.stderr + result.stdout);
  for (const check of [
    "existing_files_and_symlinks_are_refused",
    "a_pre_created_dump_file_keeps_owner_only_mode_when_truncated",
    "private_writes_refuse_to_clobber_and_are_owner_only",
  ]) {
    assert.ok(result.stdout.includes(`test tests::${check} ... ok`), result.stdout);
  }
});
