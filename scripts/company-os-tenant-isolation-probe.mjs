#!/usr/bin/env node
// Adversarial tenant-isolation probe at the database layer.
//
// For every scoped table in config/company-os-tenant-isolation-inventory.v1.json
// and every database authority lane, this runs three cases inside transactions
// that are always rolled back:
//   absent  - no tenant context at all
//   forged  - a real company id with a signature computed from the wrong secret
//   signed  - the exact signed transaction-local context the runtime installs
// and records how many rows (bounded to 1000) the lane can read. An enforced
// table that returns rows under `absent` or `forged`, or that returns a
// different bounded count than the superuser baseline under `signed`, is a leak.
// Structural-only tables are expected to be readable without context; that
// count is the gap this probe measures, not a pass.
//
// Read-only: SET LOCAL ROLE, set_config(..., true), a pg_temp function, SELECT
// counts, then ROLLBACK. The migration-owner role is probed informationally to
// show where NO FORCE lets the owner bypass a policy.
//
// Usage:
//   node scripts/company-os-tenant-isolation-probe.mjs --database-url URL [--company UUID] [--write FILE]
// An empty table cannot leak, so fill a throwaway database first with
// scripts/company-os-tenant-isolation-probe-seed.sql.

import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const SCHEMA = "hsm.company_os.tenant_isolation_probe.v1";
const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const INVENTORY = "config/company-os-tenant-isolation-inventory.v1.json";
export const LANE_ROLES = [
  "hsm_company_runtime",
  "hsm_company_executor",
  "hsm_company_reconciler",
  "hsm_company_readonly",
];
export const OWNER_ROLE = "hsm_company_migration_owner";
export const CASES = ["absent", "forged", "signed"];

function fail(message) {
  process.stderr.write(`tenant isolation probe: ${message}\n`);
  process.exit(1);
}

function psql(databaseUrl, sql, psqlBinary, extraArgs = []) {
  try {
    return execFileSync(
      psqlBinary,
      ["-X", "-A", "-t", "-F", "\t", "-v", "ON_ERROR_STOP=1", ...extraArgs, databaseUrl],
      {
        input: sql,
        encoding: "utf8",
        stdio: ["pipe", "pipe", "pipe"],
        maxBuffer: 64 * 1024 * 1024,
      },
    ).trim();
  } catch (error) {
    throw new Error(`psql failed: ${String(error.stderr ?? "").trim() || error.message}`);
  }
}

const PROBE_FUNCTION = `
CREATE FUNCTION pg_temp.probe_count(t text) RETURNS bigint LANGUAGE plpgsql AS $fn$
DECLARE n bigint;
BEGIN
  EXECUTE format('SELECT count(*) FROM (SELECT 1 FROM public.%I LIMIT 1000) s', t) INTO n;
  RETURN n;
EXCEPTION
  WHEN insufficient_privilege THEN RETURN -1;
END $fn$;`;

function contextSql(kind, company) {
  if (kind === "absent") return "";
  const secret =
    kind === "signed"
      ? "(SELECT signing_secret FROM public.company_tenant_context_guard WHERE singleton)::text"
      : "'00000000-0000-0000-0000-000000000000'";
  return `
SELECT set_config('app.current_company_id', '${company}', true),
       set_config('app.current_company_xid', pg_current_xact_id()::text, true),
       set_config('app.current_company_signature', encode(sha256(convert_to(
         ${secret} || E'\\x1f' || '${company}' || E'\\x1f' || session_user || E'\\x1f' ||
         pg_current_xact_id()::text || E'\\x1f' || pg_backend_pid()::text, 'UTF8')), 'hex'), true);`;
}

function probeRole({ databaseUrl, psqlBinary, role, kind, company, tables }) {
  const list = tables.map((t) => `'${t.replace(/'/g, "''")}'`).join(",");
  const sql = `
BEGIN;
SET LOCAL statement_timeout = '30s';
${PROBE_FUNCTION}
${contextSql(kind, company)}
SET LOCAL ROLE ${role};
SELECT current_user, session_user;
SELECT t, pg_temp.probe_count(t) FROM unnest(ARRAY[${list}]::text[]) AS t;
ROLLBACK;`;
  const out = psql(databaseUrl, sql, psqlBinary);
  return parseProbeOutput(out, role, tables);
}

export function parseProbeOutput(out, role, tables) {
  const rows = out
    .split("\n")
    .filter(Boolean)
    .map((line) => line.split("\t"));
  const identity = rows.find(([currentUser, sessionUser]) => currentUser === role && sessionUser);
  if (!identity) throw new Error(`probe role identity missing for ${role}`);
  const tableSet = new Set(tables);
  const counts = new Map(
    rows
      .filter(([table, count]) => tableSet.has(table) && /^-?\d+$/.test(count ?? ""))
      .map(([table, count]) => [table, Number(count)]),
  );
  if (counts.size !== tableSet.size) throw new Error(`probe count rows incomplete for ${role}`);
  return { currentUser: identity[0], sessionUser: identity[1], counts };
}

function baselineCounts({ databaseUrl, psqlBinary, company, tables }) {
  // Superuser view of what the probed company legitimately owns in each table
  // that carries company_id. Bounded the same way as the probe.
  const list = tables.map((t) => `'${t.replace(/'/g, "''")}'`).join(",");
  const sql = `
BEGIN;
SET LOCAL statement_timeout = '30s';
CREATE FUNCTION pg_temp.baseline_count(t text) RETURNS bigint LANGUAGE plpgsql AS $fn$
DECLARE n bigint;
BEGIN
  EXECUTE format('SELECT count(*) FROM (SELECT 1 FROM public.%I WHERE company_id = %L LIMIT 1000) s', t, '${company}') INTO n;
  RETURN n;
END $fn$;
SELECT t, pg_temp.baseline_count(t) FROM unnest(ARRAY[${list}]::text[]) AS t;
ROLLBACK;`;
  return new Map(
    psql(databaseUrl, sql, psqlBinary)
      .split("\n")
      .filter(Boolean)
      .map((line) => {
        const [table, count] = line.split("\t");
        return [table, Number(count)];
      }),
  );
}

export function judge({ tables, inventoryById, baseline, results }) {
  const report = {};
  for (const [role, cases] of Object.entries(results)) {
    const r = {
      session_user: cases.absent.sessionUser,
      current_user: cases.absent.currentUser,
      enforced_absent_leaks: [],
      enforced_forged_leaks: [],
      enforced_signed_mismatches: [],
      declared_cross_tenant_reads: [],
      owner_bypass_without_force: [],
      structural_readable_without_context: 0,
      structural_no_select_grant: 0,
      enforced_no_select_grant: 0,
      enforced_signed_rows_seen: 0,
      tables_probed: tables.length,
    };
    for (const table of tables) {
      const inv = inventoryById.get(table);
      const absent = cases.absent.counts.get(table);
      const forged = cases.forged.counts.get(table);
      const signed = cases.signed.counts.get(table);
      const declaredOpen = inv.policies.some(
        (p) => !p.tenant_bound && p.permissive && ["r", "*"].includes(p.command),
      );
      if (inv.coverage === "enforced" || inv.coverage === "derived_scope") {
        if (absent === -1) {
          r.enforced_no_select_grant += 1;
          continue;
        }
        if (declaredOpen) {
          if (absent > 0) r.declared_cross_tenant_reads.push(table);
          continue;
        }
        if (role === OWNER_ROLE && !inv.rls_forced && absent > 0) {
          r.owner_bypass_without_force.push(table);
          continue;
        }
        if (absent > 0) r.enforced_absent_leaks.push({ table, rows: absent });
        if (forged > 0) r.enforced_forged_leaks.push({ table, rows: forged });
        if (inv.coverage === "enforced" && signed > 0) r.enforced_signed_rows_seen += 1;
        if (inv.coverage === "enforced" && baseline.has(table) && signed !== baseline.get(table)) {
          r.enforced_signed_mismatches.push({ table, signed, expected: baseline.get(table) });
        }
      } else if (inv.coverage === "structural_only") {
        if (absent === -1) r.structural_no_select_grant += 1;
        else if (absent > 0) r.structural_readable_without_context += 1;
      }
    }
    r.verdict =
      r.enforced_absent_leaks.length === 0 &&
      r.enforced_forged_leaks.length === 0 &&
      r.enforced_signed_mismatches.length === 0
        ? "pass"
        : "fail";
    report[role] = r;
  }
  return report;
}

function parseArgs(argv) {
  const o = {
    databaseUrl: process.env.HSM_COMPANY_OS_DATABASE_URL ?? null,
    psql: "psql",
    company: null,
    write: null,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === "--database-url")
      o.databaseUrl = argv[++i] ?? fail("--database-url requires a value");
    else if (a === "--psql") o.psql = argv[++i] ?? fail("--psql requires a path");
    else if (a === "--company") o.company = argv[++i] ?? fail("--company requires a uuid");
    else if (a === "--write") o.write = argv[++i] ?? fail("--write requires a path");
    else if (a === "--help") {
      process.stdout.write(
        "Usage: node scripts/company-os-tenant-isolation-probe.mjs --database-url URL [--company UUID] [--write FILE]\n",
      );
      process.exit(0);
    } else fail(`unknown argument: ${a}`);
  }
  if (!o.databaseUrl)
    fail("a database URL is required (--database-url or HSM_COMPANY_OS_DATABASE_URL)");
  if (o.company && !/^[0-9a-f-]{36}$/i.test(o.company)) fail("--company must be a uuid");
  return o;
}

export function main(argv = process.argv.slice(2)) {
  const o = parseArgs(argv);
  const inventory = JSON.parse(readFileSync(resolve(root, INVENTORY), "utf8"));
  const dbHead = psql(
    o.databaseUrl,
    "SELECT version::text FROM _sqlx_migrations ORDER BY version DESC LIMIT 1;",
    o.psql,
  );
  if (dbHead !== inventory.source.migration_head)
    fail(
      `database head ${dbHead} does not match inventory head ${inventory.source.migration_head}; regenerate the inventory first`,
    );
  const company =
    o.company ??
    psql(
      o.databaseUrl,
      "SELECT c.id::text FROM companies c ORDER BY (SELECT count(*) FROM tasks t WHERE t.company_id=c.id) DESC LIMIT 1;",
      o.psql,
    );
  if (!/^[0-9a-f-]{36}$/i.test(company)) fail("could not select a company to probe");
  const identity = JSON.parse(
    psql(
      o.databaseUrl,
      "SELECT json_build_object('database', current_database(), 'server_version', current_setting('server_version'));",
      o.psql,
    ),
  );

  const tables = inventory.tables.map((t) => t.table);
  const inventoryById = new Map(inventory.tables.map((t) => [t.table, t]));
  const withCompanyId = inventory.tables
    .filter((t) => t.company_id_column !== "absent")
    .map((t) => t.table);
  const baseline = baselineCounts({
    databaseUrl: o.databaseUrl,
    psqlBinary: o.psql,
    company,
    tables: withCompanyId,
  });

  const results = {};
  for (const role of [...LANE_ROLES, OWNER_ROLE]) {
    results[role] = {};
    for (const kind of CASES) {
      results[role][kind] = probeRole({
        databaseUrl: o.databaseUrl,
        psqlBinary: o.psql,
        role,
        kind,
        company,
        tables,
      });
    }
  }
  const roles = judge({ tables, inventoryById, baseline, results });
  const laneVerdict = LANE_ROLES.every((role) => roles[role].verdict === "pass") ? "pass" : "fail";
  const evidence = {
    schema: SCHEMA,
    generated_at: new Date().toISOString(),
    release_authority: "none",
    evidence_class: "database_layer_adversarial_probe",
    scope:
      "Every scoped table from the tenant-isolation inventory, read as each database authority lane with absent, forged, and correctly signed tenant context, bounded to 1000 rows per table, inside rolled-back transactions. Proves the PostgreSQL layer only; HTTP handlers, caches, logs, prompts, and artifacts are not exercised.",
    caveats: [
      "The probe connects as the bootstrap superuser and SET LOCAL ROLE to each lane, so session_user is the superuser login; the signed case therefore proves the signature mechanism, not the exact runtime login identity.",
      "Structural-only tables are expected to be readable without context; that number is the measured gap, not a pass.",
    ],
    source: {
      ...identity,
      migration_head: dbHead,
      inventory: INVENTORY,
      inventory_generated_at: inventory.generated_at,
    },
    company_probed: company,
    summary: {
      lane_verdict: laneVerdict,
      enforced_tables: inventory.summary.enforced,
      structural_only_tables: inventory.summary.structural_only,
      derived_scope_tables: inventory.summary.derived_scope,
    },
    roles,
  };
  if (o.write) {
    writeFileSync(resolve(root, o.write), `${JSON.stringify(evidence, null, 2)}\n`);
    process.stdout.write(`wrote ${o.write}\n`);
  }
  const brief = Object.fromEntries(
    Object.entries(roles).map(([role, r]) => [
      role,
      {
        verdict: r.verdict,
        absent_leaks: r.enforced_absent_leaks.length,
        forged_leaks: r.enforced_forged_leaks.length,
        signed_mismatches: r.enforced_signed_mismatches.length,
        signed_rows_seen: r.enforced_signed_rows_seen,
        declared_cross_tenant_reads: r.declared_cross_tenant_reads,
        owner_bypass_without_force: r.owner_bypass_without_force.length,
        structural_readable_without_context: r.structural_readable_without_context,
        no_select_grant: r.enforced_no_select_grant + r.structural_no_select_grant,
      },
    ]),
  );
  process.stdout.write(
    `${JSON.stringify({ lane_verdict: laneVerdict, company, roles: brief }, null, 2)}\n`,
  );
  if (laneVerdict !== "pass") process.exit(2);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
