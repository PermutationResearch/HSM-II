import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";

const packet = "tasks/session-integration-recovery-01a134ae";
const proposal = `${packet}/legacy-profile/proposed`;
const verifier = `${proposal}/infrastructure/docker/verify-legacy493-release.test.mjs`;

function fixture(t) {
  const cwd = mkdtempSync(join(tmpdir(), "hsm-test-recovery-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const write = (file, contents) => {
    mkdirSync(join(cwd, dirname(file)), { recursive: true });
    writeFileSync(join(cwd, file), contents);
  };
  const run = (...inputs) => {
    const env = { ...process.env };
    delete env.NODE_TEST_CONTEXT;
    return spawnSync(
      process.execPath,
      [join(import.meta.dirname, "ci-recovery-replay.mjs"), ...inputs],
      {
        cwd,
        encoding: "utf8",
        env,
      },
    );
  };
  return { cwd, write, run };
}

test("release replay resolves the proposed files against frozen migrations and reports failures", (t) => {
  const { cwd, write, run } = fixture(t);
  write("migrations/source.sql", "live");
  write(`${packet}/human-inventory/fixture/migrations/source.sql`, "frozen");
  write(`${proposal}/migration_profiles/legacy493/profile.sql`, "proposal");
  write(`${proposal}/infrastructure/docker/verify-legacy493-release.sh`, "verifier");
  write(
    verifier,
    `
    import test from "node:test";
    import assert from "node:assert/strict";
    import { readFileSync } from "node:fs";
    test("overlay", () => {
      assert.equal(readFileSync("migrations/source.sql", "utf8"), "frozen");
      assert.equal(readFileSync("migration_profiles/legacy493/profile.sql", "utf8"), "proposal");
      assert.equal(readFileSync("infrastructure/docker/verify-legacy493-release.sh", "utf8"), "verifier");
    });
  `,
  );
  const passed = run(verifier);
  assert.equal(passed.status, 0, passed.stderr || passed.stdout);
  assert.equal(existsSync(join(cwd, "migration_profiles")), false);
  write(`${proposal}/migration_profiles/legacy493/profile.sql`, "damaged");
  const failed = run(verifier);
  assert.equal(failed.status, 1);
  assert.match(failed.stdout + failed.stderr, /damaged/);
});

test("new recovery tests cannot be silently discarded", (t) => {
  const { run } = fixture(t);
  const result = run(verifier, `${proposal}/infrastructure/docker/new.test.mjs`);
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /Unexpected recovery suite inputs/);
});
