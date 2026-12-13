import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

// Exercise the public checker. Only the external psql catalog rows are fixtures.
function check(t, entry, tableGrants = "", columnGrants = "") {
  const root = mkdtempSync(join(tmpdir(), "grant-check-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  for (const dir of ["config", "scripts", "migrations"]) mkdirSync(join(root, dir));
  const script = "company-os-runtime-grants-check.mjs";
  copyFileSync(join(import.meta.dirname, script), join(root, "scripts", script));
  writeFileSync(
    join(root, "config/company-os-runtime-grant-classifications.json"),
    JSON.stringify({
      legacy_grant_baseline: {
        snapshot_through_migration: "20260819010000",
        table_count: 0,
        sha256: createHash("sha256").digest("hex"),
      },
      tables: { invitations: entry },
    }),
  );
  writeFileSync(
    join(root, "psql"),
    `#!/bin/sh
case "$*" in
  --version) exit 0 ;;
  *role_table_grants*) echo 'invitations|${tableGrants}' ;;
  *role_column_grants*) echo '${columnGrants}' ;;
  *_sqlx_migrations*) echo 20261003020000 ;;
  *) exit 2 ;;
esac
`,
    { mode: 0o700 },
  );
  return spawnSync(process.execPath, [join(root, "scripts", script)], {
    env: { PATH: root, DATABASE_URL: "postgres://fixture.invalid/test" },
    encoding: "utf8",
  });
}

const columns = {
  consumer: "hsm_company_runtime",
  requires: [],
  requires_columns: { SELECT: ["id", "status"] },
  granted_by: "20261003020000",
};

test("a precise column-only grant satisfies the contract", (t) => {
  const result = check(t, columns, "", "invitations|SELECT|id,status");
  assert.equal(result.status, 0, result.stderr);
});

test("a partial revocation names the missing column", (t) => {
  const result = check(t, columns, "", "invitations|SELECT|id");
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stderr, /missing column SELECT on status/);
});

test("revoking every required column fails closed", (t) => {
  const result = check(t, columns);
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stderr, /missing column SELECT on id,status/);
});

test("a table-level grant cannot substitute for a restricted column grant", (t) => {
  const result = check(t, columns, "SELECT", "invitations|SELECT|id,status,secret");
  assert.equal(result.status, 1, result.stdout);
  assert.match(result.stderr, /unexpected table SELECT/);
});

test("an extra column is an escalation even without a table grant", (t) => {
  const result = check(t, columns, "", "invitations|SELECT|id,status,secret");
  assert.equal(result.status, 1, result.stdout);
  assert.match(result.stderr, /unexpected column SELECT on secret/);
});

test("must_never_grant rejects a single exposed column", (t) => {
  const result = check(
    t,
    { consumer: "none", must_never_grant: true },
    "",
    "invitations|SELECT|secret",
  );
  assert.equal(result.status, 1, result.stdout);
  assert.match(result.stderr, /unexpected column SELECT on secret/);
});

test("an undeclared table privilege fails even if the required verb remains", (t) => {
  const result = check(
    t,
    { consumer: "hsm_company_runtime", requires: ["SELECT"] },
    "DELETE,SELECT",
  );
  assert.equal(result.status, 1, result.stdout);
  assert.match(result.stderr, /unexpected table DELETE/);
});
