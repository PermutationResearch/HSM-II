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

test("both frozen snapshots assign every generated test to exactly one worker", async () => {
  const { caseNames, partition, workerGroups } = await import("./ci-recovery-human.mjs");
  const registered = [];
  for (const directory of ["fixture", "recognition-red"]) {
    const names = await caseNames(
      join(
        import.meta.dirname,
        "..",
        packet,
        "human-inventory",
        directory,
        "scripts/company-os-mutation-auth-inventory.test.mjs",
      ),
    );
    assert.equal(names.length, 87);
    registered.push(names);
    const selected = [];
    for (let index = 1; index <= 16; ++index) {
      const shard = partition(names, `${index}/16`);
      const workers = workerGroups(shard);
      assert.equal(workers.length, 3);
      assert.deepEqual(workers.flat().sort(), [...shard].sort());
      // Independent counts from the pinned file's registration order.
      // The original fourth shard paired cases 20 and 68 (five invocations).
      for (const [i, worker] of workers.entries()) {
        assert.ok(worker.length);
        const calls = worker.reduce((total, name) => {
          const number = names.indexOf(name) + 1;
          if ([1, 2, 3, 4, 48].includes(number)) return total + 1;
          if ([25, 45, 68, 75].includes(number)) return total + 3;
          return total + 2;
        }, 0);
        // Recognition-red runs the original validator on the first worker as well.
        const control = directory === "recognition-red" && index === 1 && i === 0;
        const load = calls + Number(control);
        assert.ok(load <= 4, `shard ${index} assigned ${load} calls to one worker`);
        selected.push(...worker);
      }
    }
    assert.deepEqual(selected.sort(), [...names].sort());
    for (const bad of ["0/16", "17/16", "1/88", "", "1/0"]) {
      assert.throws(() => partition(names, bad), /inventory shard/);
    }
  }
  assert.deepEqual(registered[0], registered[1]);
});

test("the inventory runner rejects missing, skipped or failed cases and unrelated red failures", (t) => {
  const { cwd, write } = fixture(t);
  const file = join(cwd, "runner.mjs");
  const run = (body, names, red = false) => {
    write("contracts.test.mjs", `import test from "node:test";\n${body}`);
    write(
      "runner.mjs",
      `
      import { execute } from "${new URL("./ci-recovery-human.mjs", import.meta.url)}";
      await execute("contracts.test.mjs", ${JSON.stringify(names)}, ${red});
    `,
    );
    const env = { ...process.env };
    delete env.NODE_TEST_CONTEXT;
    return spawnSync(process.execPath, [file], { cwd, encoding: "utf8", env });
  };
  const success = 'test("a [1]", () => {}); test("other", () => { throw Error("unselected"); });';
  const complete = run(success, ["a [1]"]);
  assert.equal(complete.status, 0, complete.stderr || complete.stdout);
  assert.match(complete.stdout, /a \[1\]/);
  assert.notEqual(run(success, ["a [1]", "missing"]).status, 0);
  assert.notEqual(run(success, ["other"]).status, 0);
  assert.notEqual(run('test.skip("skipped", () => {});', ["skipped"]).status, 0);
  const boundary = "protected human authority preserves the existing public inventory boundary";
  const wrong = run(
    `
    import assert from "node:assert/strict";
    test("${boundary}", () => assert.equal(1, 0, '{"summary":{"classification_errors":15}}'));
  `,
    [boundary],
    true,
  );
  assert.notEqual(wrong.status, 0);
  assert.match(wrong.stderr, /different reason/);
});
