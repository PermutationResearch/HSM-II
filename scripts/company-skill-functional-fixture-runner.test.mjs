import assert from "node:assert/strict";
import { mkdtemp, realpath, readdir, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { runFunctionalFixture } from "./company-skill-functional-fixture-runner.mjs";

function probe(env = {}) {
  return runFunctionalFixture({
    skill: { directory: import.meta.dirname },
    fixture: {
      fixture_id: "local-environment",
      env,
      commands: [
        {
          command: process.execPath,
          args: [
            "-e",
            `
          const { dirname } = require('node:path');
          const { homedir, tmpdir } = require('node:os');
          console.log(JSON.stringify({
            parent: dirname(process.cwd()),
            home: homedir(),
            temp: tmpdir(),
            inherited: 'HSM_HOST_ONLY' in process.env,
            declared: process.env.HSM_DECLARED,
          }));
        `,
          ],
        },
      ],
    },
  });
}

test("the runner uses the configured temporary directory and removes the sandbox", async (t) => {
  const parent = await mkdtemp(join(await realpath(tmpdir()), "fixture parent-"));
  const previous = process.env.TMPDIR;
  t.after(async () => {
    if (previous === undefined) delete process.env.TMPDIR;
    else process.env.TMPDIR = previous;
    await rm(parent, { recursive: true, force: true });
  });
  process.env.TMPDIR = parent;
  const report = await probe();
  assert.equal(report.status, "pass");
  assert.equal(report.commands[0].parsed_json.parent, parent);
  assert.deepEqual(await readdir(parent), []);
});

test("commands get a private home and temp directory plus explicitly declared variables", async (t) => {
  const previous = process.env.HSM_HOST_ONLY;
  t.after(() => {
    if (previous === undefined) delete process.env.HSM_HOST_ONLY;
    else process.env.HSM_HOST_ONLY = previous;
  });
  process.env.HSM_HOST_ONLY = "host";
  const report = await probe({ HSM_DECLARED: "fixture" });
  assert.equal(report.status, "pass");
  const result = report.commands[0].parsed_json;
  assert.equal(result.inherited, false);
  assert.equal(result.home, "${SANDBOX}/home");
  assert.equal(result.temp, "${SANDBOX}");
  assert.equal(result.declared, "fixture");
});

test("OpenClaw dry-run evidence is portable across temporary roots", async (t) => {
  const { readFile } = await import("node:fs/promises");
  const root = join(import.meta.dirname, "..");
  const manifest = JSON.parse(
    await readFile(
      join(root, "config/company-os-imported-skill-functional-fixtures.v1.json"),
      "utf8",
    ),
  );
  const fixture = manifest.fixtures.find((item) => item.skill_id === "openclaw-migration");
  const path = ".claude/skills/hermes-optional/migration/openclaw-migration";
  const skill = { directory: join(root, path), import_path: path };
  const original = process.env.TMPDIR;
  const parent = await mkdtemp(join(await realpath(tmpdir()), "long fixture path for migration-"));
  t.after(async () => {
    if (original === undefined) delete process.env.TMPDIR;
    else process.env.TMPDIR = original;
    await rm(parent, { recursive: true, force: true });
  });
  const first = await runFunctionalFixture({ skill, fixture });
  process.env.TMPDIR = parent;
  const second = await runFunctionalFixture({ skill, fixture });
  for (const result of [first, second]) {
    assert.equal(result.status, "pass", result.oracle.failures.join("\n"));
    assert.match(result.commands.at(-1).stdout, /personal-skills/);
    assert.match(result.commands.at(-1).stdout, /\$\{SANDBOX\}\/openclaw/);
  }
  assert.deepEqual(first.commands, second.commands);
  assert.deepEqual(first.filesystem_diff, second.filesystem_diff);
  assert.deepEqual(first.artifacts, second.artifacts);
});
