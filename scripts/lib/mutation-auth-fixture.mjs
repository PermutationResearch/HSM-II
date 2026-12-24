// Shared by company-os-mutation-auth-inventory.test.mjs and mutation-auth-{gate,human,issuers}.test.mjs.
// Every case runs the whole inventory, so one file with all of them took longer than a pull
// request's test time limit. Separate files run side by side, each with its own copy of the tree.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  cpSync,
  mkdtempSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import test, { after } from "node:test";
import { dirname, join, resolve } from "node:path";

export const root = resolve(import.meta.dirname, "../..");
const SCRIPT = "scripts/company-os-mutation-auth-inventory.mjs";
export const ADMISSION_PATH = "src/company_os/http_ops.rs";

export function runInventory(cwd = root, args = ["--summary", "--check"]) {
  const result = spawnSync(process.execPath, [SCRIPT, ...args], { cwd, encoding: "utf8" });
  return { status: result.status, stdout: result.stdout, stderr: result.stderr };
}

// A gate that only ever passes proves nothing. Each case below reproduces a real weakening of the
// runtime against an isolated copy of the tree and requires the gate to fail closed.
const FIXTURE_PATHS = [
  SCRIPT,
  "config/company-os-mutation-auth-classifications.json",
  "crates/company-os-api/src/http.rs",
  "migrations",
  "src/console/mod.rs",
  "src/company_os",
];

// One copy of the tree serves every case, as copying it is most of what a case costs. Each case
// undoes what it did, and each test file ends with checkSharedCopyIsClean().
let shared;
function sharedFixture() {
  if (shared) return shared;
  shared = mkdtempSync(join(tmpdir(), "hsm-mutation-auth-gate-"));
  for (const path of FIXTURE_PATHS) {
    const target = join(shared, path);
    mkdirSync(dirname(target), { recursive: true });
    cpSync(join(root, path), target, { recursive: true });
  }
  // The fixture must start green, otherwise a later failure proves nothing.
  assert.equal(runInventory(shared).status, 0, "unmutated fixture should pass");
  return shared;
}
after(() => shared && rmSync(shared, { recursive: true, force: true }));

const ADDED_MIGRATION = "99999999999999__";

export function withFixture(run) {
  const fixture = sharedFixture();
  const undo = [];
  const patch = (path, mutate) => {
    const target = join(fixture, path);
    const original = readFileSync(target, "utf8");
    const mutated = mutate(original);
    assert.notEqual(mutated, original, `adversarial mutation did not apply to ${path}`);
    writeFileSync(target, mutated);
    const restore = () => writeFileSync(target, original);
    undo.push(restore);
    return restore;
  };
  try {
    run({ fixture, patch });
  } finally {
    while (undo.length) undo.pop()();
    const migrations = join(fixture, "migrations");
    for (const name of readdirSync(migrations)) {
      if (name.startsWith(ADDED_MIGRATION)) rmSync(join(migrations, name));
    }
  }
}

export function assertGateRejects(fixture, expected) {
  const result = runInventory(fixture);
  assert.equal(result.status, 1, `gate accepted a weakened runtime: ${result.stdout}`);
  const errors = JSON.parse(result.stdout).classification_errors;
  assert.ok(
    errors.some((error) => error.includes(expected)),
    `expected an error mentioning ${JSON.stringify(expected)}, got ${JSON.stringify(errors)}`,
  );
}

// Call this last in each test file.
export function checkSharedCopyIsClean() {
  test("no case left a change in the shared copy", () => {
    const fixture = sharedFixture();
    const diff = spawnSync("diff", ["-rq", join(root, "migrations"), join(fixture, "migrations")], {
      encoding: "utf8",
    });
    assert.equal(diff.stdout, "");
    const source = spawnSync(
      "diff",
      ["-rq", join(root, "src/company_os"), join(fixture, "src/company_os")],
      { encoding: "utf8" },
    );
    assert.equal(source.stdout, "");
  });
}
