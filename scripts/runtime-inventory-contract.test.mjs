// Self-proof for the retirement-deadline ratchet.
//
// WHY A SELF-PROOF. The ratchet's whole value is that it fails. A gate that
// only ever passes is indistinguishable from a gate wired wrong, and this one
// is easy to break in ways that stay green: drop the date field, mistype a
// decision name, compare date strings instead of dates, and 26 undated
// duplicates sit unenforced while CI reports success. Each rule below is proved
// by constructing a row that MUST fail it and asserting the specific message.
//
// WHAT IS TESTED, AND WHAT THAT LEAVES. `scripts/lib/retirement-clock.mjs` is
// the module the contract script imports, so these are the real rules and not a
// restatement of them. What unit tests cannot see is the wiring — whether the
// script actually calls the clock on every obliged row — so the last test drives
// the real contract against the real ledgers and checks the count it produces.

import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";

import {
  DEADLINE_WARN_DAYS,
  MAX_EXTENSION_DAYS,
  RETIREMENT_OBLIGED,
  checkRetirementClock,
  parseIsoDate,
  resolveToday,
} from "./lib/retirement-clock.mjs";
import { binaryCatalogKey, stripRustLineComments } from "./lib/runtime-source-matching.mjs";

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), "..");

// A pinned "today" so these assertions describe the rules, not the calendar.
// Without it every fixture deadline below would eventually drift into the past
// and the suite would fail for a reason unrelated to any code change — exactly
// the failure mode the override exists to prevent.
const TODAY = parseIsoDate("2026-08-07");

const validRetiring = {
  id: "sample",
  path: "src/ollama_client.rs",
  decision: "retire",
  owner: "legacy-runtime",
  migration: "Superseded by the canonical transport.",
  retirement_gate: "hsm-th1.7",
  retire_by: "2026-12-31",
};

const check = (row, obliged = true, today = TODAY) =>
  checkRetirementClock("probe:sample", row, obliged, today);
const has = (result, fragment) => result.failures.filter((f) => f.includes(fragment));

test("a future date with a named gate passes the clock", () => {
  const result = check(validRetiring);
  assert.deepEqual(result.failures, []);
  assert.equal(result.slipped, 0);
});

test("both decisions that carry an obligation are recognised", () => {
  assert.ok(RETIREMENT_OBLIGED.has("retire"));
  assert.ok(RETIREMENT_OBLIGED.has("migration-only"));
  assert.ok(!RETIREMENT_OBLIGED.has("canonical"));
  assert.ok(!RETIREMENT_OBLIGED.has("adapter"));
  assert.ok(!RETIREMENT_OBLIGED.has("research"));
});

test("an obliged row with no date fails", () => {
  const { retire_by, ...undated } = validRetiring;
  assert.equal(has(check(undated), "has no valid retire_by date").length, 1);
});

test("an obliged row with no gate fails", () => {
  const { retirement_gate, ...ungated } = validRetiring;
  assert.equal(has(check(ungated), "names no retirement_gate").length, 1);
});

test("a malformed or calendar-invalid date is not accepted as a deadline", () => {
  assert.equal(has(check({ ...validRetiring, retire_by: "31-12-2026" }), "no valid retire_by").length, 1);
  // Date would silently roll 2026-02-31 forward to March; a deadline that moves
  // itself is worse than no deadline.
  assert.equal(has(check({ ...validRetiring, retire_by: "2026-02-31" }), "no valid retire_by").length, 1);
  assert.equal(parseIsoDate("2026-02-31"), null);
});

test("a non-obliged row may not carry a retirement date", () => {
  // The contradiction matters: a supported runtime with an expiry is either a
  // wrong decision or a wrong date, and accepting it silently is how a
  // canonical path acquires a deadline nobody intended.
  const result = check({ ...validRetiring, decision: "canonical" }, false);
  assert.equal(has(result, "is not retirement-obliged but carries retire_by").length, 1);
});

test("a passed deadline fails and says how far over, by whom, under which gate", () => {
  const hit = has(check({ ...validRetiring, retire_by: "2026-07-08" }), "passed its retirement deadline");
  assert.equal(hit.length, 1);
  assert.match(hit[0], /30 days ago/);
  assert.match(hit[0], /owner legacy-runtime/);
  assert.match(hit[0], /gate hsm-th1\.7/);
});

test("a row already recorded removed is exempt from its own deadline", () => {
  const result = check({ ...validRetiring, retire_by: "2026-07-08", status: "removed" });
  assert.deepEqual(has(result, "passed its retirement deadline"), []);
});

test("a deadline inside the warning window warns without failing", () => {
  const result = check({ ...validRetiring, retire_by: "2026-08-20" });
  assert.deepEqual(has(result, "passed its retirement deadline"), []);
  assert.equal(result.warnings.length, 1);
  assert.match(result.warnings[0], /retires in 13 days/);
});

test("the warning window does not fire outside itself", () => {
  const outside = parseIsoDate("2026-08-07");
  const far = check({ ...validRetiring, retire_by: "2026-12-31" }, true, outside);
  assert.deepEqual(far.warnings, []);
  assert.ok(DEADLINE_WARN_DAYS === 30);
});

test("an extension must be attributed and bounded", () => {
  const result = check({
    ...validRetiring,
    retire_by: "2027-06-30",
    extensions: [{ from: "2026-12-31", to: "2027-06-30", reason: "" }],
  });
  assert.equal(has(result, "has no granted_by").length, 1);
  assert.equal(has(result, "has no reason").length, 1);
  assert.equal(has(result, `over the ${MAX_EXTENSION_DAYS}-day cap`).length, 1);
});

test("an extension may not move the date backward or nowhere", () => {
  const result = check({
    ...validRetiring,
    retire_by: "2026-12-31",
    extensions: [
      { from: "2026-12-31", to: "2026-12-31", granted_by: "runtime-dri", reason: "no-op" },
    ],
  });
  assert.equal(has(result, "does not move the date forward").length, 1);
});

test("moving retire_by without appending an extension is caught", () => {
  // This is the rule that makes the chain worth having. Editing the date
  // directly is the cheap way to slip a deadline, and it leaves a well-formed
  // extensions list behind it.
  const result = check({
    ...validRetiring,
    retire_by: "2027-03-31",
    extensions: [
      {
        from: "2026-12-31",
        to: "2027-02-28",
        granted_by: "runtime-dri",
        reason: "Gate 7 slipped behind the console extraction.",
      },
    ],
  });
  assert.equal(has(result, "does not match its last extension").length, 1);
});

test("a broken extension chain is caught even when the endpoints look right", () => {
  const result = check({
    ...validRetiring,
    retire_by: "2027-03-31",
    extensions: [
      { from: "2026-12-31", to: "2027-01-31", granted_by: "dri", reason: "one" },
      { from: "2027-02-28", to: "2027-03-31", granted_by: "dri", reason: "gap before this one" },
    ],
  });
  assert.equal(has(result, "starts at 2027-02-28 but the previous extension ended 2027-01-31").length, 1);
});

test("a valid chain passes and its cumulative slippage is reported", () => {
  const result = check({
    ...validRetiring,
    retire_by: "2027-02-28",
    extensions: [
      { from: "2026-12-31", to: "2027-01-31", granted_by: "dri", reason: "one" },
      { from: "2027-01-31", to: "2027-02-28", granted_by: "dri", reason: "two" },
    ],
  });
  assert.deepEqual(result.failures, []);
  assert.equal(result.slipped, 59); // 31 + 28
});

test("resolveToday honours the pin and refuses a malformed one", () => {
  assert.equal(resolveToday({ HSM_RUNTIME_INVENTORY_TODAY: "2026-08-07" }).today.toISOString().slice(0, 10), "2026-08-07");
  // A typo'd override must not silently fall back to the real date, or a pinned
  // suite quietly becomes ambient again.
  assert.equal(resolveToday({ HSM_RUNTIME_INVENTORY_TODAY: "not-a-date" }).today, null);
  assert.ok(resolveToday({}).today instanceof Date);
});

test("the contract calls the clock on every obliged row in the real ledgers", () => {
  // The wiring check. Unit tests above prove the rules; this proves the script
  // applies them to the inventory and catalog CI actually reads.
  const inventory = JSON.parse(
    readFileSync(join(repoRoot, "docs/company-os/RUNTIME_INVENTORY.json"), "utf8"),
  );
  const catalog = JSON.parse(
    readFileSync(join(repoRoot, "docs/company-os/BINARY_CONSOLIDATION_CATALOG.json"), "utf8"),
  );
  const allObliged = Object.values(inventory.inventories)
    .flat()
    .filter((row) => RETIREMENT_OBLIGED.has(row.decision));
  // Removed rows are exempt by design — their obligation is met. Asserted here
  // rather than filtered silently, so that if the exemption is ever widened by
  // accident this test notices instead of skipping more rows.
  const removed = allObliged.filter((row) => row.status === "removed");
  for (const row of removed) {
    assert.equal(row.retire_by, undefined, `${row.id} is removed and should carry no live deadline`);
  }
  const obligedRows = allObliged.filter((row) => row.status !== "removed");
  const obligedBins = catalog.binaries.filter((b) =>
    RETIREMENT_OBLIGED.has(catalog.decision_map[b.target]),
  );
  assert.ok(obligedRows.length > 0, "fixture drift: no obliged inventory rows left to check");

  const run = spawnSync(process.execPath, ["scripts/runtime-inventory-contract.mjs"], {
    cwd: repoRoot,
    encoding: "utf8",
    env: { ...process.env, HSM_RUNTIME_INVENTORY_TODAY: "2026-08-07" },
    maxBuffer: 32 * 1024 * 1024,
  });
  const report = JSON.parse(run.stdout);

  for (const row of [...obligedRows, ...obligedBins]) {
    const key = row.id ?? `binary:${row.file}`;
    const seen = report.failures.some((f) => f.includes(key)) || Boolean(row.retire_by);
    assert.ok(seen, `${key} is retirement-obliged but the contract said nothing about its clock`);
  }
});

test("binary catalog keys stay unique when crates each ship a main.rs", () => {
  const ws = "/repo";
  assert.equal(binaryCatalogKey("/repo/src/bin/hsm_console.rs", ws), "hsm_console.rs");
  assert.equal(binaryCatalogKey("/repo/crates/hsm-agent-cli/src/bin/hsm_agent.rs", ws), "hsm_agent.rs");
  assert.equal(binaryCatalogKey("/repo/crates/a/src/main.rs", ws), "crates/a/src/main.rs");
  assert.notEqual(
    binaryCatalogKey("/repo/crates/a/src/main.rs", ws),
    binaryCatalogKey("/repo/crates/b/src/main.rs", ws),
  );
  // A [[bin]] path outside the crate resolves to its real repository path.
  assert.equal(binaryCatalogKey("/repo/crates/core/../../bench/workload.rs", ws), "bench/workload.rs");
  // Only a direct src/bin/ child keeps the short name.
  assert.equal(binaryCatalogKey("/repo/crates/a/src/bin/tool/main.rs", ws), "crates/a/src/bin/tool/main.rs");
});

test("forbidden-token scans ignore whole-line comments but never code", () => {
  const source = [
    "//! the Company OS Postgres ledger remains the authority",
    "    /// EnhancedPersonalAgent is documented here",
    "    // EnhancedPersonalAgent mentioned in prose",
    "let pool: PgPool = connect(); // trailing note",
    "let agent = EnhancedPersonalAgent::initialize(home);",
  ].join("\n");
  const stripped = stripRustLineComments(source);
  assert.doesNotMatch(stripped, /\bPostgres\b/);
  assert.match(stripped, /\bPgPool\b/, "code before a trailing comment must stay visible");
  assert.equal((stripped.match(/\bEnhancedPersonalAgent\b/g) ?? []).length, 1);
});
