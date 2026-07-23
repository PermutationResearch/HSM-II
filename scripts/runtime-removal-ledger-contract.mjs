// Gate 6 (hsm-th1.7) removal-ledger contract.
//
// Mechanically enforces that docs/company-os/RUNTIME_REMOVAL_LEDGER.md
// accounts for every superseded runtime row (decision retire, migration-only,
// or research in RUNTIME_INVENTORY.json), that executed removals stay deleted,
// and that canonical docs do not reference removed paths. Exit 0 with
// {"passed": true} on success; exit 1 with failures otherwise.
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";

const root = new URL("..", import.meta.url).pathname;
const inventoryPath = join(root, "docs/company-os/RUNTIME_INVENTORY.json");
const ledgerPath = join(root, "docs/company-os/RUNTIME_REMOVAL_LEDGER.md");

const failures = [];
const inventory = JSON.parse(readFileSync(inventoryPath, "utf8"));
const ledger = existsSync(ledgerPath) ? readFileSync(ledgerPath, "utf8") : "";
if (!ledger) failures.push("removal ledger is missing");

const superseded = [];
const removed = [];
for (const [category, rows] of Object.entries(inventory.inventories ?? {})) {
  for (const row of rows) {
    if (!["retire", "migration-only", "research"].includes(row.decision)) continue;
    superseded.push({ ...row, category });
    if (row.status === "removed") removed.push({ ...row, category });
  }
}
if (superseded.length === 0) {
  failures.push("inventory has no superseded rows; the ledger contract is vacuous");
}

for (const row of superseded) {
  if (!ledger.includes(`\`${row.id}\``)) {
    failures.push(`ledger does not account for ${row.category}/${row.id}`);
  }
}

for (const row of removed) {
  if (row.path && existsSync(join(root, row.path))) {
    failures.push(`removed row ${row.id} path still exists: ${row.path}`);
  }
  if (!ledger.includes("git revert")) {
    failures.push(`removed row ${row.id} has no documented rollback in the ledger`);
  }
}

// Canonical docs must not reference removed paths. The inventory and the
// ledger itself are the only files allowed to keep the historical name.
const canonicalDocs = [
  join(root, "AGENTS.md"),
  ...readdirSync(join(root, "docs/company-os"))
    .filter((name) => name.endsWith(".md"))
    .map((name) => join(root, "docs/company-os", name)),
].filter(
  (path) =>
    !path.endsWith("RUNTIME_REMOVAL_LEDGER.md") &&
    existsSync(path),
);
for (const row of removed) {
  if (!row.path) continue;
  for (const doc of canonicalDocs) {
    if (readFileSync(doc, "utf8").includes(row.path)) {
      failures.push(`canonical doc ${doc.slice(root.length)} references removed path ${row.path}`);
    }
  }
}

const result = {
  superseded_rows: superseded.length,
  removed_rows: removed.length,
  canonical_docs_checked: canonicalDocs.length,
  failures,
  passed: failures.length === 0,
};
console.log(JSON.stringify(result, null, 2));
process.exit(result.passed ? 0 : 1);
