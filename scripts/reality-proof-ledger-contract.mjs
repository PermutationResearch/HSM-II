// Reality-proof ledger contract.
//
// Mechanically enforces that docs/company-os/REALITY_PROOF_LEDGER.md accounts
// for every row of REALITY_PROOF_INVENTORY.json, that every open row names the
// cheapest proof that would close it, and that no arc exceeds the slice cap
// without an explicit waiver. Exit 0 with {"passed": true} on success; exit 1
// with failures otherwise.
//
// The cap is the point: it bounds how much work may be built on an unvalidated
// external assumption before that assumption is checked.
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";

const root = new URL("..", import.meta.url).pathname;
const inventoryPath = join(root, "docs/company-os/REALITY_PROOF_INVENTORY.json");
const ledgerPath = join(root, "docs/company-os/REALITY_PROOF_LEDGER.md");

const failures = [];
const inventory = JSON.parse(readFileSync(inventoryPath, "utf8"));
const ledger = existsSync(ledgerPath) ? readFileSync(ledgerPath, "utf8") : "";
if (!ledger) failures.push("reality proof ledger is missing");

const rows = inventory.rows ?? [];
const cap = inventory.slice_cap_without_contact;

// Vacuity guard: an empty inventory would make every assertion below pass
// while proving nothing.
if (rows.length === 0) {
  failures.push("inventory has no rows; the reality-proof contract is vacuous");
}
if (!Number.isInteger(cap) || cap < 1) {
  failures.push("slice_cap_without_contact must be a positive integer");
}

const STATUSES = new Set(["blocked-on-operator", "ready-to-prove", "proven"]);
const seen = new Set();

for (const row of rows) {
  const id = row.id ?? "<missing id>";
  if (seen.has(id)) failures.push(`duplicate row id: ${id}`);
  seen.add(id);

  for (const field of ["id", "arc", "external_dependency", "status", "cheapest_proof"]) {
    if (!row[field] || String(row[field]).trim() === "") {
      failures.push(`row ${id} is missing ${field}`);
    }
  }
  if (!STATUSES.has(row.status)) {
    failures.push(`row ${id} has unknown status ${row.status}`);
  }
  // The ledger must name the row, so the backlog is readable by a human and
  // cannot drift out of the machine-readable source.
  if (ledger && !ledger.includes(`\`${id}\``)) {
    failures.push(`ledger does not account for row ${id}`);
  }

  const slices = row.slices_without_contact;
  if (!Number.isInteger(slices) || slices < 0) {
    failures.push(`row ${id} has a non-numeric slices_without_contact`);
    continue;
  }
  const calls = row.real_calls;
  if (!Number.isInteger(calls) || calls < 0) {
    failures.push(`row ${id} has a non-numeric real_calls`);
    continue;
  }

  if (row.status === "proven") {
    // A proven row must show its work, and must not still claim zero calls.
    if (calls < 1) {
      failures.push(`row ${id} is proven but records no real call`);
    }
    if (!row.evidence || String(row.evidence).trim() === "") {
      failures.push(`row ${id} is proven but cites no evidence`);
    }
    continue;
  }

  // An unproven row that claims real calls is contradicting itself.
  if (calls > 0) {
    failures.push(`row ${id} records ${calls} real call(s) but is not marked proven`);
  }

  // THE CAP. Exceeding it is allowed only with an explicit, written waiver.
  if (slices > cap && (!row.waiver || String(row.waiver).trim() === "")) {
    failures.push(
      `row ${id} has ${slices} slices without external contact (cap ${cap}) and no waiver — ` +
        `land one real call before the next slice, or record why not`,
    );
  }
}

// The cap must actually be reachable by the current data, otherwise the rule is
// decorative: at least one row has to be at or past it.
if (rows.length > 0 && !rows.some((row) => (row.slices_without_contact ?? 0) >= cap)) {
  failures.push("no row is at or past the cap; the cap check never exercises");
}

const passed = failures.length === 0;
process.stdout.write(`${JSON.stringify({ passed, failures }, null, 2)}\n`);
process.exit(passed ? 0 : 1);
