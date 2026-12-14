import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { access, cp, mkdtemp, realpath, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";
import test, { after, before } from "node:test";

const execute = promisify(execFile);
const root = await mkdtemp(join(await realpath(tmpdir()), "anatomy-orbit-page-"));
const example = "examples/turning-dial";
const page = join(root, example, "turning-dial-verify-light.html");
after(() => rm(root, { recursive: true, force: true }));
before(async () => {
  // The page is generated, not tracked. Run the real builder in a private
  // tree so parallel runs never read a stale page or overwrite a local build.
  for (const path of ["kit", "scripts", example]) {
    await cp(new URL("../" + path, import.meta.url), join(root, path), {
      recursive: true,
      filter: (file) => !file.endsWith(".html"),
    });
  }
  await execute(process.execPath, [join(root, example, "build.mjs"), "--verify", "--light"], {
    timeout: 60000,
  });
  await access(page);
});
async function run(args) {
  try {
    return {
      code: 0,
      ...(await execute(process.execPath, ["scripts/turn-check.mjs", page, ...args], {
        timeout: 60000,
      })),
    };
  } catch (error) {
    return { code: error.code, stdout: error.stdout, stderr: error.stderr };
  }
}
for (const step of ["NaN", "Infinity", "-1", "721"])
  test(`rejects orbit step ${step} instead of passing an empty sweep`, async () => {
    const result = await run(["--order", "--step", step]);
    assert.equal(result.code, 1);
    assert.match(result.stderr, /--step must be a finite number/);
    assert.doesNotMatch(result.stdout, /turn check passed/);
  });
test("rejects an empty explicit pose list instead of auditing zero states", async () => {
  const directory = await mkdtemp(join(tmpdir(), "anatomy-orbit-states-"));
  try {
    const file = join(directory, "states.json");
    await writeFile(file, "[]");
    const result = await run(["--order", "--states", file]);
    assert.equal(result.code, 1);
    assert.match(result.stderr, /nonempty JSON list/);
    assert.doesNotMatch(result.stdout, /turn check passed/);
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});
test("rejects a nonfinite fine step instead of silently skipping the second difference", async () => {
  const result = await run(["--pops", "--step", "360", "--fine", "NaN"]);
  assert.equal(result.code, 1);
  assert.match(result.stderr, /--fine must be a finite number/);
  assert.doesNotMatch(result.stdout, /turn check passed/);
});
test("preserves a valid native orbit sweep and its planted control", async () => {
  const result = await run(["--order", "--step", "360"]);
  assert.equal(result.code, 0, result.stderr || result.stdout);
  assert.match(result.stdout, /order: 1 states/);
  assert.match(result.stdout, /order control.*fails as it should/);
  assert.match(result.stdout, /turn check passed/);
});

test("preserves a nonempty explicit pose list and its planted control", async () => {
  const directory = await mkdtemp(join(tmpdir(), "anatomy-orbit-states-"));
  try {
    const file = join(directory, "states.json");
    await writeFile(file, "[0,90]");
    const result = await run(["--order", "--states", file]);
    assert.equal(result.code, 0, result.stderr || result.stdout);
    assert.match(result.stdout, /order: 2 states/);
    assert.match(result.stdout, /order control.*fails as it should/);
    assert.match(result.stdout, /turn check passed/);
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});
