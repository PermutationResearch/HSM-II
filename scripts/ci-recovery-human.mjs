// Two snapshots have the same positive tests. The older validator was also
// preserved as a negative control for one exact public-boundary regression.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { copyFileSync, cpSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { registerHooks } from "node:module";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { run } from "node:test";
import { pathToFileURL } from "node:url";
import report from "./ci-no-skips-reporter.mjs";

const inventory = "tasks/session-integration-recovery-01a134ae/human-inventory";
const validator = "scripts/company-os-mutation-auth-inventory.mjs";
const tests = "scripts/company-os-mutation-auth-inventory.test.mjs";
const boundary = "protected human authority preserves the existing public inventory boundary";
const digest = (data) => createHash("sha256").update(data).digest("hex");
const readJson = (name) => JSON.parse(readFileSync(join(inventory, name), "utf8"));

function checkFrozenInputs() {
  const pins = readJson("frozen-input-pins.json");
  const applied = readJson("proof.json").exact_applied_hashes;
  const config = "config/company-os-mutation-auth-classifications.json";
  for (const snapshot of ["fixture", "recognition-red"]) {
    const check = (path, pin) => {
      const file = join(inventory, snapshot, path);
      assert.equal(digest(readFileSync(file)), pin, `Frozen input drift: ${file}`);
    };
    check(config, pins[config]);
    check(tests, applied[tests]);
    check(validator, snapshot === "fixture" ? applied[validator] : pins[validator]);
  }
}

// Record the names registered by the pinned file, including cases created
// inside its loops. Only discovery redirects the import. Execution below uses
// fresh Node processes and the unmodified node:test implementation.
export async function caseNames(file) {
  const url = pathToFileURL(file).href;
  const registry =
    "data:text/javascript," +
    encodeURIComponent("export const names = []; export default name => names.push(name);");
  const { names } = await import(registry);
  names.length = 0;
  const hooks = registerHooks({
    resolve(specifier, context, next) {
      if (specifier === "node:test" && context.parentURL === url) {
        return { shortCircuit: true, url: registry };
      }
      return next(specifier, context);
    },
  });
  try {
    await import(url);
  } finally {
    hooks.deregister();
  }
  assert.equal(new Set(names).size, names.length, "Duplicate archived test name");
  return [...names];
}

// Most mutations run the validator twice (baseline and rejection). Each of
// these runs it three times, so reserve both slots of a two-case worker.
const threeScans = new Set([
  "gate fails closed when the handler-owned registry pattern is too wide",
  "human write authority cannot delegate to the standing-grant expiry policy",
  "nested navigator admission still requires the actual scoped lock and revalidation",
  "world grant child routes require their parent helper to revalidate live human authority",
]);

const workers = 3;

export function partition(names, shard, { negativeControl = false } = {}) {
  const match = /^([1-9]\d*)\/([1-9]\d*)$/.exec(shard);
  if (!match) throw new Error(`Invalid inventory shard: ${shard}`);
  const [, index, count] = match.map(Number);
  if (index > count || count > names.length) throw new Error(`Empty inventory shard: ${shard}`);
  const slots = (name) => (threeScans.has(name) ? 2 : 1);
  const groups = Array.from({ length: count }, () => ({ load: 0, cases: [] }));
  // The historical rejection runs before any positive worker can start. Charge
  // that serial scan to each worker on shard one, leaving at least one real
  // case there even when callers ask for a shard per test.
  if (negativeControl) groups[0].load = Math.min(workers, Math.floor(names.length / count) - 1);
  for (const name of [...names].sort((a, b) => slots(b) - slots(a))) {
    const group = groups.reduce((best, next) => (next.load < best.load ? next : best));
    group.cases.push(name);
    group.load += slots(name);
  }
  return groups[index - 1].cases;
}

export async function execute(file, names, red = false) {
  const events = run({
    files: [file],
    testNamePatterns: names.map((name) => new RegExp(`^${RegExp.escape(name)}$`)),
    randomize: true,
  });
  const passed = [];
  const failed = [];
  events.on("test:pass", ({ name }) => passed.push(name));
  events.on("test:fail", (event) => failed.push(event));
  for await (const output of report(events)) {
    if (!red) process.stdout.write(output);
  }
  if (!red) {
    assert.equal(failed.length, 0, "Archived positive contract failed");
    assert.deepEqual(passed.sort(), [...names].sort(), "Incomplete inventory replay");
    return;
  }

  assert.equal(passed.length, 0, "Historical validator unexpectedly passed");
  assert.equal(failed.length, 1);
  assert.equal(failed[0].name, boundary);
  const error = failed[0].details.error.cause;
  assert.equal(error.code, "ERR_ASSERTION");
  assert.equal(error.operator, "strictEqual");
  assert.equal(error.actual, 1);
  assert.equal(error.expected, 0);
  const result = JSON.parse(error.message.split("\n\n")[0]);
  // Digest of the complete canonical JSON assertion in recovery-recognition-red.log.
  assert.equal(result.summary.classification_errors, 15);
  assert.equal(
    digest(JSON.stringify(result)),
    "17dbddf0614c58f27f81dff46e2af428631ba23a1c939771a5cbe7928a353e0e",
    "Historical validator failed for a different reason",
  );
  console.log("Verified the exact 15 archived recognition-red diagnostics.");
}

export async function replayHuman(inputs) {
  const [file, option, value] = inputs;
  if (
    !["fixture", "recognition-red"].some((snapshot) => file === join(inventory, snapshot, tests)) ||
    !(inputs.length === 1 || (inputs.length === 3 && option === "--shard"))
  )
    throw new Error(`Unexpected recovery suite inputs: ${inputs.join(", ")}`);
  checkFrozenInputs();
  const names = await caseNames(file);
  assert.equal(names.length, 87, "Expected all frozen cases to register");
  const shard = value ?? "1/1";
  const red = file === join(inventory, "recognition-red", tests);
  const selected = partition(names, shard, { negativeControl: red });
  if (red && shard.startsWith("1/")) await execute(resolve(file), [boundary], true);

  // The historical validator must reject the protected seam. All positive
  // assertions run on their own snapshot with the recovered validator.
  const overlay = red ? mkdtempSync(join(tmpdir(), "hsm-recovery-human-")) : null;
  try {
    if (overlay) {
      cpSync(join(inventory, "recognition-red"), overlay, { recursive: true });
      copyFileSync(join(inventory, "fixture", validator), join(overlay, validator));
    }
    const target = overlay ? join(overlay, tests) : resolve(file);
    const n = Math.min(workers, selected.length);
    const jobs = Array.from({ length: n }, (_, i) =>
      execute(target, partition(selected, `${i + 1}/${n}`)),
    );
    const results = await Promise.allSettled(jobs);
    for (const result of results) if (result.status === "rejected") throw result.reason;
  } finally {
    if (overlay) rmSync(overlay, { recursive: true, force: true });
  }
}
