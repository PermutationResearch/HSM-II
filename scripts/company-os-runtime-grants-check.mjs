#!/usr/bin/env node
// Bead hsm-hmd — LIVE runtime-grant assertion.
//
// Migration 20260728010000 grants runtime access with a one-time DO loop over
// the tables that existed at that moment, and pg_default_acl gives
// hsm_company_runtime nothing. So every table created afterwards silently has
// no runtime grant unless its own migration adds one. That defect is invisible
// to the Rust test suite by construction: sqlx::test runs as a rolcreatedb
// superuser that OWNS the tables it creates, so a missing grant never surfaces
// there. It only appears in the role-separated runtime, after shipping.
//
// This check therefore asserts against information_schema.role_table_grants in
// a LIVE database rather than scanning migration text, and fails closed.
//
// Contract, per table in `public`:
//   * reviewed-snapshot grant             -> exact baseline row must match
//   * explicitly classified consumer      -> exact table and column grants
//   * explicitly classified consumer:none -> no table or column grants
//   * post-snapshot table, unclassified   -> FAIL even when it holds a grant
//   * classified must_never_grant, held   -> FAIL (privilege escalation)
//
// Usage:
//   node scripts/company-os-runtime-grants-check.mjs
//   DATABASE_URL=postgres://hsm:hsm@127.0.0.1:5432/hsm_company_os node scripts/...
//
// Exit 0 pass, 1 violations found, 2 could not run (missing psql/db/config).

import { existsSync, readFileSync, readdirSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import assert from "node:assert/strict";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const REPO = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const CONFIG = join(REPO, "config", "company-os-runtime-grant-classifications.json");
const ROLE = "hsm_company_runtime";

function legacyGrantBaseline(rows) {
  const normalized = rows
    .map(([table, privileges, columnPrivileges = {}]) => {
      const columns = Object.entries(columnPrivileges)
        .map(([privilege, names]) => `${privilege}:${[...names].sort().join(",")}`)
        .sort()
        .join(";");
      return `${table}|table:${[...privileges].sort().join(",")}|columns:${columns}`;
    })
    .sort();
  return {
    table_count: normalized.length,
    sha256: createHash("sha256").update(normalized.join("\n")).digest("hex"),
  };
}

function tableIntroductionMapFromEntries(entries, throughMigration = "99999999999999") {
  const introduced = new Map();
  const createTable =
    /CREATE\s+TABLE\s+(?:IF\s+NOT\s+EXISTS\s+)?(?:public\.)?([a-zA-Z_][a-zA-Z0-9_]*)/gi;
  for (const [file, sql] of entries.sort(([left], [right]) => left.localeCompare(right))) {
    const migration = file.slice(0, 14);
    if (!/^\d{14}$/.test(migration) || migration > throughMigration) continue;
    for (const match of sql.matchAll(createTable)) {
      if (!introduced.has(match[1])) introduced.set(match[1], migration);
    }
  }
  return introduced;
}

function migrationTableIntroductionMap(migrationsDir, throughMigration) {
  return tableIntroductionMapFromEntries(
    readdirSync(migrationsDir)
      .filter((name) => name.endsWith(".sql"))
      .map((file) => [file, readFileSync(join(migrationsDir, file), "utf8")]),
    throughMigration,
  );
}

if (process.argv.includes("--self-test")) {
  const baseline = legacyGrantBaseline([
    ["b", ["UPDATE", "SELECT"]],
    ["a", ["INSERT", "SELECT"]],
  ]);
  assert.deepEqual(
    baseline,
    legacyGrantBaseline([
      ["a", ["SELECT", "INSERT"]],
      ["b", ["SELECT", "UPDATE"]],
    ]),
    "baseline must be independent of table and privilege ordering",
  );
  assert.notEqual(
    baseline.sha256,
    legacyGrantBaseline([
      ["a", ["INSERT", "SELECT"]],
      ["b", ["SELECT"]],
    ]).sha256,
    "partial privilege revocation must change the baseline",
  );
  assert.notEqual(
    baseline.sha256,
    legacyGrantBaseline([
      ["a", ["INSERT", "SELECT"]],
      ["b", ["SELECT", "UPDATE"]],
      ["c", ["SELECT"]],
    ]).sha256,
    "an undeclared new table must change the baseline",
  );
  assert.notEqual(
    legacyGrantBaseline([["a", ["SELECT"], { INSERT: ["id", "company_id"] }]]).sha256,
    legacyGrantBaseline([["a", ["SELECT"], { INSERT: ["id"] }]]).sha256,
    "partial column-privilege revocation must change the baseline",
  );
  assert.deepEqual(
    [
      ...tableIntroductionMapFromEntries(
        [
          ["20260101000000__alpha.sql", "CREATE TABLE alpha(id integer);"],
          ["20260102000000__beta.sql", "CREATE TABLE IF NOT EXISTS public.beta(id integer);"],
          ["20260103000000__gamma.sql", "CREATE TABLE gamma(id integer);"],
        ],
        "20260102000000",
      ),
    ].sort(([left], [right]) => left.localeCompare(right)),
    [
      ["alpha", "20260101000000"],
      ["beta", "20260102000000"],
    ],
    "baseline snapshot discovery must stop at the configured migration",
  );
  console.log("runtime grant baseline self-test: ok");
  process.exit(0);
}

const DB =
  process.env.DATABASE_URL ||
  process.env.HSM_COMPANY_OS_DATABASE_URL ||
  "postgres://hsm:hsm@127.0.0.1:5432/hsm_company_os";

// psql is not always on PATH (Homebrew keg-only on macOS); probe known spots.
function findPsql() {
  const candidates = [
    "psql",
    "/opt/homebrew/opt/postgresql@16/bin/psql",
    "/usr/local/opt/postgresql@16/bin/psql",
    "/usr/bin/psql",
  ];
  for (const c of candidates) {
    try {
      execFileSync(c, ["--version"], { stdio: "ignore" });
      return c;
    } catch {
      /* try next */
    }
  }
  return null;
}

function die(code, msg) {
  console.error(msg);
  process.exit(code);
}

const psql = findPsql();
if (!psql) die(2, "FAIL(setup): psql not found on PATH or in the usual Homebrew/system locations.");
if (!existsSync(CONFIG)) die(2, `FAIL(setup): missing classification file ${CONFIG}`);

let config;
try {
  config = JSON.parse(readFileSync(CONFIG, "utf8"));
} catch (e) {
  die(2, `FAIL(setup): ${CONFIG} is not valid JSON — ${e.message}`);
}
const classified = config.tables || {};
const configuredLegacyBaseline = config.legacy_grant_baseline;
if (!configuredLegacyBaseline?.snapshot_through_migration) {
  die(2, "FAIL(setup): legacy_grant_baseline.snapshot_through_migration is required.");
}
const migrationIntroductions = migrationTableIntroductionMap(join(REPO, "migrations"));
const snapshotTables = new Set(
  [...migrationIntroductions]
    .filter(([, migration]) => migration <= configuredLegacyBaseline.snapshot_through_migration)
    .map(([table]) => table),
);
for (const table of configuredLegacyBaseline.external_legacy_tables || []) {
  snapshotTables.add(table);
}

// One round trip: every public base table with the runtime privileges it holds.
const SQL = `
select t.table_name || '|' || coalesce(
         string_agg(distinct g.privilege_type, ',' order by g.privilege_type), '')
  from information_schema.tables t
  left join information_schema.role_table_grants g
    on g.table_schema = 'public'
   and g.table_name  = t.table_name
   and g.grantee     = '${ROLE}'
 where t.table_schema = 'public' and t.table_type = 'BASE TABLE'
 group by t.table_name
 order by t.table_name;`;

const COLUMN_SQL = `
select table_name || '|' || privilege_type || '|' ||
       string_agg(column_name, ',' order by column_name)
  from information_schema.role_column_grants
 where table_schema = 'public'
   and grantee = '${ROLE}'
 group by table_name, privilege_type
 order by table_name, privilege_type;`;

const MIGRATION_SQL = `
select version::text
  from _sqlx_migrations
 where success
 order by version;`;

let raw;
let rawColumns;
let rawMigrations;
try {
  raw = execFileSync(psql, [DB, "-At", "-v", "ON_ERROR_STOP=1", "-c", SQL], {
    encoding: "utf8",
    stdio: ["ignore", "pipe", "pipe"],
  });
  rawColumns = execFileSync(psql, [DB, "-At", "-v", "ON_ERROR_STOP=1", "-c", COLUMN_SQL], {
    encoding: "utf8",
    stdio: ["ignore", "pipe", "pipe"],
  });
  rawMigrations = execFileSync(psql, [DB, "-At", "-v", "ON_ERROR_STOP=1", "-c", MIGRATION_SQL], {
    encoding: "utf8",
    stdio: ["ignore", "pipe", "pipe"],
  });
} catch (e) {
  die(2, `FAIL(setup): could not query the database.\n${e.stderr || e.message}`);
}

const live = new Map();
for (const line of raw
  .split("\n")
  .map((l) => l.trim())
  .filter(Boolean)) {
  const idx = line.indexOf("|");
  if (idx === -1) continue;
  const name = line.slice(0, idx);
  const privs = line.slice(idx + 1);
  live.set(name, privs ? privs.split(",").filter(Boolean) : []);
}

const liveColumns = new Map();
for (const line of rawColumns
  .split("\n")
  .map((l) => l.trim())
  .filter(Boolean)) {
  const [table, privilege, names = ""] = line.split("|");
  if (!table || !privilege) continue;
  if (!liveColumns.has(table)) liveColumns.set(table, {});
  liveColumns.get(table)[privilege] = names ? names.split(",").filter(Boolean) : [];
}

const appliedMigrations = new Set(
  rawMigrations
    .split("\n")
    .map((line) => line.trim())
    .filter(Boolean),
);

if (live.size === 0)
  die(2, "FAIL(setup): no public tables returned — is this the Company OS database?");

const unclassified = [];
const undeclaredButGranted = [];
const postSnapshotUnclassified = [];
const missingPrivs = [];
const missingColumnPrivs = [];
const escalated = [];
const staleEntries = [];
const unappliedClassifications = [];

for (const [table, privs] of live) {
  const entry = classified[table];

  if (!entry && !snapshotTables.has(table)) {
    postSnapshotUnclassified.push(
      `${table} holds ${privs.length ? privs.join(",") : "no privileges"}.`,
    );
    continue;
  }

  if (!entry) {
    if (privs.length) undeclaredButGranted.push(table);
    else unclassified.push(table);
    continue;
  }

  const deny = entry.must_never_grant || entry.consumer === "none";
  const need = deny ? [] : (entry.requires ?? []);
  const requiredColumns = deny ? {} : (entry.requires_columns ?? {});
  if (!deny && !need.length && !Object.values(requiredColumns).some((columns) => columns.length)) {
    missingPrivs.push(`${table} declares a consumer without required privileges.`);
  }
  const held = new Set(privs);
  const absent = need.filter((p) => !held.has(p));
  if (absent.length) {
    missingPrivs.push(`${table} is missing ${absent.join(",")} (holds ${privs.join(",")}).`);
  }
  const unexpected = privs.filter((p) => !need.includes(p));
  if (unexpected.length) escalated.push(`${table} has unexpected table ${unexpected.join(",")}.`);

  const actualColumns = liveColumns.get(table) ?? {};
  for (const [privilege, columns] of Object.entries(requiredColumns)) {
    const granted = new Set(actualColumns[privilege] ?? []);
    const missing = columns.filter((column) => !granted.has(column));
    if (missing.length)
      missingColumnPrivs.push(`${table} is missing column ${privilege} on ${missing.join(",")}.`);
  }
  for (const [privilege, columns] of Object.entries(actualColumns)) {
    // PostgreSQL expands a table grant into all its columns in role_column_grants.
    // A table-wide verb absent from the contract is already an escalation above.
    if (held.has(privilege)) continue;
    const allowed = new Set(requiredColumns[privilege] ?? []);
    const extra = columns.filter((column) => !allowed.has(column));
    if (extra.length)
      escalated.push(`${table} has unexpected column ${privilege} on ${extra.join(",")}.`);
  }
}

// A classification for an unapplied migration is deployment drift, not stale
// configuration. Keep it non-green, but name the operator action accurately.
for (const [table, entry] of Object.entries(classified)) {
  if (live.has(table)) continue;
  const migration = entry.granted_by || migrationIntroductions.get(table);
  if (migration && !appliedMigrations.has(String(migration))) {
    unappliedClassifications.push(`${table} (migration ${migration})`);
  } else {
    staleEntries.push(table);
  }
}

const observedLegacyBaseline = legacyGrantBaseline(
  undeclaredButGranted.map((table) => [table, live.get(table) || [], liveColumns.get(table) || {}]),
);

const problems = [];
if (unclassified.length) {
  problems.push(
    `${unclassified.length} table(s) have NO ${ROLE} grant and NO classification entry.\n` +
      `  This is the hsm-hmd defect: the table will fail closed with SQLSTATE 42501 in the\n` +
      `  role-separated runtime while every test passes. Either add the grant in the table's\n` +
      `  own migration, or record why it needs none in config/company-os-runtime-grant-classifications.json.\n` +
      unclassified.map((t) => `    - ${t}`).join("\n"),
  );
}
if (postSnapshotUnclassified.length) {
  problems.push(
    `${postSnapshotUnclassified.length} post-snapshot table(s) have no explicit classification:\n` +
      postSnapshotUnclassified.map((m) => `    - ${m}`).join("\n"),
  );
}
if (missingPrivs.length) {
  problems.push(
    `${missingPrivs.length} table(s) do not hold the privileges they declare:\n` +
      missingPrivs.map((m) => `    - ${m}`).join("\n"),
  );
}
if (missingColumnPrivs.length) {
  problems.push(
    `${missingColumnPrivs.length} table(s) do not hold the column privileges they declare:\n` +
      missingColumnPrivs.map((m) => `    - ${m}`).join("\n"),
  );
}
if (escalated.length) {
  problems.push(
    `${escalated.length} undeclared runtime grants:\n` +
      escalated.map((m) => `    - ${m}`).join("\n"),
  );
}
if (staleEntries.length) {
  problems.push(
    `${staleEntries.length} classification entr(ies) name a table that no longer exists:\n` +
      staleEntries.map((t) => `    - ${t}`).join("\n"),
  );
}
if (unappliedClassifications.length) {
  problems.push(
    `${unappliedClassifications.length} classified table(s) belong to unapplied migrations:\n` +
      `  Apply migrations through the governed deployment path; do not delete their classifications.\n` +
      unappliedClassifications.map((entry) => `    - ${entry}`).join("\n"),
  );
}
if (
  !configuredLegacyBaseline ||
  configuredLegacyBaseline.table_count !== observedLegacyBaseline.table_count ||
  configuredLegacyBaseline.sha256 !== observedLegacyBaseline.sha256
) {
  problems.push(
    `legacy granted-table baseline drifted: expected ` +
      `${configuredLegacyBaseline?.table_count ?? "missing"} table(s) / ` +
      `${configuredLegacyBaseline?.sha256 ?? "missing digest"}, observed ` +
      `${observedLegacyBaseline.table_count} / ${observedLegacyBaseline.sha256}.\n` +
      `  A partial privilege change or removed table in the reviewed snapshot changes this\n` +
      `  digest. This v2 digest also includes effective information_schema column grants, so a later\n` +
      `  ADD COLUMN under a table-level grant changes it even when pg_attribute.attacl is empty.\n` +
      `  Compare post-review schema additions and explicit column ACLs before updating the baseline.\n` +
      `  Later unclassified tables are rejected separately. Add an explicit table classification or\n` +
      `  deliberately review and update legacy_grant_baseline.`,
  );
}

const declaredConsumers = Object.values(classified).filter((e) => e.consumer !== "none").length;
const declaredNone = Object.values(classified).filter((e) => e.consumer === "none").length;

if (problems.length) {
  console.error(`FAIL: runtime grant check found ${problems.length} problem class(es).\n`);
  for (const p of problems) console.error(`  ${p}\n`);
  console.error(
    `Scanned ${live.size} public tables against ${Object.keys(classified).length} classifications.` +
      ` ${undeclaredButGranted.length} granted table(s) have no entry, so their verbs are unverified.`,
  );
  process.exit(1);
}

console.log(
  `PASS: ${live.size} public tables checked against live ${ROLE} grants. ` +
    `${declaredConsumers} declared runtime consumers hold their required privileges; ` +
    `${declaredNone} are recorded as needing none.`,
);
console.log(
  `      ${observedLegacyBaseline.table_count} snapshot granted table(s) match the reviewed ` +
    `legacy privilege baseline ${observedLegacyBaseline.sha256}.`,
);
