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
const staleAfterDays = inventory.stale_after_days;

// Injectable clock. Aging that can only be observed by waiting is aging that
// never gets tested, so REALITY_PROOF_TODAY lets the escalation path be
// exercised deliberately.
const today = parseDay(process.env.REALITY_PROOF_TODAY) ?? new Date();

function parseDay(value) {
  if (!value) return null;
  const parsed = new Date(`${value}T00:00:00Z`);
  return Number.isNaN(parsed.getTime()) ? null : parsed;
}

function daysBetween(from, to) {
  return Math.floor((to.getTime() - from.getTime()) / 86_400_000);
}

// Vacuity guard: an empty inventory would make every assertion below pass
// while proving nothing.
if (rows.length === 0) {
  failures.push("inventory has no rows; the reality-proof contract is vacuous");
}
if (!Number.isInteger(cap) || cap < 1) {
  failures.push("slice_cap_without_contact must be a positive integer");
}
if (!Number.isInteger(staleAfterDays) || staleAfterDays < 1) {
  failures.push("stale_after_days must be a positive integer");
}

const STATUSES = new Set(["blocked-on-operator", "ready-to-prove", "proven"]);
const seen = new Set();
const ages = [];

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

  // AGING. An open row must not simply sit. Past the staleness window it has to
  // carry a fresh reviewed_on: either resolve it or consciously re-affirm it.
  // Without this the ledger becomes the same silent backlog it replaced, just
  // in one file instead of scattered across bead comments.
  const recorded = parseDay(row.first_recorded);
  if (!recorded) {
    failures.push(`row ${id} has no valid first_recorded (YYYY-MM-DD)`);
    continue;
  }
  const ageDays = daysBetween(recorded, today);
  if (ageDays < 0) {
    failures.push(`row ${id} has first_recorded in the future`);
    continue;
  }
  ages.push({ id, ageDays, arc: row.arc, gapSince: row.gap_since ?? null });

  if (ageDays > staleAfterDays) {
    const reviewed = parseDay(row.reviewed_on);
    const sinceReview = reviewed ? daysBetween(reviewed, today) : null;
    if (sinceReview === null || sinceReview > staleAfterDays) {
      failures.push(
        `row ${id} has been open ${ageDays} days (stale after ${staleAfterDays}) with ` +
          `${reviewed ? `no review in ${sinceReview} days` : "no reviewed_on"} — ` +
          `prove it, or set reviewed_on to re-affirm that it is still deliberately blocked`,
      );
    }
  }
}

// The cap must actually be reachable by the current data, otherwise the rule is
// decorative: at least one row has to be at or past it.
if (rows.length > 0 && !rows.some((row) => (row.slices_without_contact ?? 0) >= cap)) {
  failures.push("no row is at or past the cap; the cap check never exercises");
}

// Oldest first: the report itself is the nag. A row that keeps climbing this
// list is the thing to fix next.
ages.sort((a, b) => b.ageDays - a.ageDays);
const open_rows_by_age = ages.map((row) => ({
  id: row.id,
  arc: row.arc,
  days_open: row.ageDays,
  ...(row.gapSince ? { gap_began: row.gapSince } : {}),
}));

const passed = failures.length === 0;
process.stdout.write(
  `${JSON.stringify({ passed, stale_after_days: staleAfterDays, open_rows_by_age, failures }, null, 2)}\n`,
);
process.exit(passed ? 0 : 1);
