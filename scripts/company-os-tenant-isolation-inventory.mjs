#!/usr/bin/env node
// Company OS tenant-isolation inventory.
//
// Enumerates every table in the public schema that is company-scoped (has a
// `company_id` column) or carries a row-level-security policy, and records the
// exact database-enforced posture for each: RLS enabled, RLS forced, the
// policies with their predicates, the owner, and the grants held by the six
// database authority lanes. The inventory is bound to the migration head it was
// generated from and refuses to run when the database head and the repository
// head disagree, so it can never describe a schema the tree does not contain.
//
// This is a schema inventory, not release proof. It says which tables the
// database itself constrains and which rely only on handler `WHERE` clauses. It
// does not prove handlers, caches, logs, prompts, or artifact paths.
//
// Usage:
//   node scripts/company-os-tenant-isolation-inventory.mjs --database-url URL --write config/company-os-tenant-isolation-inventory.v1.json
//   node scripts/company-os-tenant-isolation-inventory.mjs --database-url URL --check
//   node scripts/company-os-tenant-isolation-inventory.mjs --database-url URL --summary
//
// The URL may also come from HSM_COMPANY_OS_DATABASE_URL. Only read-only catalog
// queries are issued. The stored inventory never records the URL or a password.

import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { readFileSync, readdirSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const SCHEMA = "hsm.company_os.tenant_isolation_inventory.v1";
export const INVENTORY_PATH = "config/company-os-tenant-isolation-inventory.v1.json";
export const TENANT_CONTEXT_FUNCTION = "public.app_current_company_id";
export const LANE_ROLES = [
  "hsm_company_runtime",
  "hsm_company_human_exchange",
  "hsm_company_executor",
  "hsm_company_reconciler",
  "hsm_company_readonly",
  "hsm_company_migration_owner",
];
export const COVERAGE_CLASSES = [
  "enforced",
  "structural_only",
  "rls_without_policy",
  "policy_without_rls",
  "derived_scope",
];

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");

function fail(message) {
  process.stderr.write(`tenant isolation inventory: ${message}\n`);
  process.exit(1);
}

export function repositoryMigrationHead(migrationDir = resolve(root, "migrations")) {
  const files = readdirSync(migrationDir)
    .filter((name) => /^\d{14}__.+\.sql$/.test(name))
    .sort();
  if (files.length === 0) throw new Error(`no SQL migrations found in ${migrationDir}`);
  return files.at(-1).slice(0, 14);
}

// A policy is tenant-bound when its predicate is decided by the signed tenant
// context function. Anything else (a bare `true`, a role check, an absent
// predicate) does not scope rows by company even though RLS is on.
export function policyIsTenantBound(policy) {
  const marker = `${TENANT_CONTEXT_FUNCTION.split(".").at(-1)}()`;
  return [policy.using, policy.with_check].some(
    (text) => typeof text === "string" && text.includes(marker),
  );
}

export function classifyTable(table) {
  const policies = Array.isArray(table.policies) ? table.policies : [];
  const hasCompanyId = table.company_id_column !== "absent";
  if (!hasCompanyId) return "derived_scope";
  if (table.rls_enabled && policies.length > 0) return "enforced";
  if (table.rls_enabled) return "rls_without_policy";
  if (policies.length > 0) return "policy_without_rls";
  return "structural_only";
}

export function summarize(tables, roles) {
  const summary = Object.fromEntries(COVERAGE_CLASSES.map((cls) => [cls, 0]));
  summary.scoped_tables = tables.length;
  summary.forced = 0;
  summary.enforced_without_tenant_predicate = [];
  for (const table of tables) {
    summary[table.coverage] += 1;
    if (table.rls_forced) summary.forced += 1;
    if (table.coverage === "enforced" && !table.policies.some(policyIsTenantBound)) {
      summary.enforced_without_tenant_predicate.push(table.table);
    }
  }
  summary.lane_roles_with_bypass = roles
    .filter((role) => LANE_ROLES.includes(role.role) && (role.superuser || role.bypass_rls))
    .map((role) => role.role);
  summary.bypass_roles = roles
    .filter((role) => role.superuser || role.bypass_rls)
    .map((role) => role.role);
  return summary;
}

const TABLE_QUERY = `
WITH lane_roles AS (
  SELECT unnest($$LANES$$::text[]) AS rolname
),
tables AS (
  SELECT c.oid, c.relname, c.relrowsecurity, c.relforcerowsecurity,
         pg_get_userbyid(c.relowner) AS owner,
         (SELECT a.attnotnull FROM pg_attribute a
           WHERE a.attrelid = c.oid AND a.attname = 'company_id' AND NOT a.attisdropped) AS company_id_not_null
  FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
  WHERE n.nspname = 'public' AND c.relkind IN ('r', 'p')
),
scoped AS (
  SELECT * FROM tables t
  WHERE t.company_id_not_null IS NOT NULL
     OR EXISTS (SELECT 1 FROM pg_policy p WHERE p.polrelid = t.oid)
)
SELECT COALESCE(json_agg(json_build_object(
  'table', s.relname,
  'company_id_column', CASE WHEN s.company_id_not_null IS NULL THEN 'absent'
                            WHEN s.company_id_not_null THEN 'not_null' ELSE 'nullable' END,
  'rls_enabled', s.relrowsecurity,
  'rls_forced', s.relforcerowsecurity,
  'owner', s.owner,
  'policies', COALESCE((
    SELECT json_agg(json_build_object(
      'name', p.polname,
      'command', p.polcmd::text,
      'permissive', p.polpermissive,
      'roles', (SELECT COALESCE(array_agg(r.rolname ORDER BY r.rolname), ARRAY[]::text[])
                  FROM pg_roles r WHERE r.oid = ANY (p.polroles)),
      'using', pg_get_expr(p.polqual, p.polrelid),
      'with_check', pg_get_expr(p.polwithcheck, p.polrelid)
    ) ORDER BY p.polname)
    FROM pg_policy p WHERE p.polrelid = s.oid), '[]'::json),
  'grants', (SELECT json_object_agg(l.rolname, COALESCE(g.privs, '') ORDER BY l.rolname)
             FROM lane_roles l
             LEFT JOIN (SELECT grantee, string_agg(privilege_type, ',' ORDER BY privilege_type) AS privs
                          FROM information_schema.role_table_grants
                         WHERE table_schema = 'public' AND table_name = s.relname
                         GROUP BY grantee) g ON g.grantee = l.rolname)
) ORDER BY s.relname), '[]'::json)
FROM scoped s;
`;

const ROLE_QUERY = `
SELECT COALESCE(json_agg(json_build_object(
  'role', rolname, 'superuser', rolsuper, 'bypass_rls', rolbypassrls, 'can_login', rolcanlogin
) ORDER BY rolname), '[]'::json)
FROM pg_roles WHERE rolname LIKE 'hsm%' OR rolname LIKE 'company%';
`;

function psql(databaseUrl, sql, psqlBinary) {
  try {
    return execFileSync(psqlBinary, ["-X", "-A", "-t", "-v", "ON_ERROR_STOP=1", databaseUrl, "-c", sql], {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    }).trim();
  } catch (error) {
    const stderr = String(error.stderr ?? "").trim();
    throw new Error(`psql failed: ${stderr || error.message}`);
  }
}

export function collectInventory({ databaseUrl, psqlBinary = "psql", now = new Date() }) {
  const repoHead = repositoryMigrationHead();
  const dbHead = psql(databaseUrl, "SELECT version::text FROM _sqlx_migrations ORDER BY version DESC LIMIT 1;", psqlBinary);
  if (dbHead !== repoHead) {
    throw new Error(`migration head mismatch: database is at ${dbHead || "<none>"}, repository is at ${repoHead}; apply or reconcile before generating an inventory`);
  }
  const identity = psql(databaseUrl, "SELECT json_build_object('database', current_database(), 'server_version', current_setting('server_version'));", psqlBinary);
  const functionDefinition = psql(databaseUrl, `SELECT pg_get_functiondef('${TENANT_CONTEXT_FUNCTION}'::regproc);`, psqlBinary);
  if (!functionDefinition) throw new Error(`${TENANT_CONTEXT_FUNCTION} is not defined`);
  const lanes = `ARRAY[${LANE_ROLES.map((role) => `'${role}'`).join(",")}]`;
  const rawTables = JSON.parse(psql(databaseUrl, TABLE_QUERY.replace("$$LANES$$", lanes), psqlBinary));
  const roles = JSON.parse(psql(databaseUrl, ROLE_QUERY, psqlBinary));

  const tables = rawTables.map((table) => {
    const coverage = classifyTable(table);
    return {
      table: table.table,
      coverage,
      company_id_column: table.company_id_column,
      rls_enabled: table.rls_enabled,
      rls_forced: table.rls_forced,
      owner: table.owner,
      policies: table.policies.map((policy) => ({ ...policy, tenant_bound: policyIsTenantBound(policy) })),
      grants: table.grants,
    };
  });

  const source = {
    ...JSON.parse(identity),
    migration_head: dbHead,
    tenant_context_function: TENANT_CONTEXT_FUNCTION,
    tenant_context_function_sha256: createHash("sha256").update(functionDefinition).digest("hex"),
  };

  return {
    schema: SCHEMA,
    generated_at: now.toISOString(),
    release_authority: "none",
    evidence_class: "schema_inventory",
    scope: "Every public-schema table with a company_id column or a row-level-security policy, as enforced by PostgreSQL at the recorded migration head. Handler, cache, log, prompt, artifact, and derived-store paths are outside this inventory.",
    coverage_semantics: {
      enforced: "RLS is enabled and at least one policy exists; the lane roles are not owners, so the policy applies to them whether or not RLS is forced.",
      structural_only: "The table carries company_id but PostgreSQL enforces nothing; isolation depends entirely on every handler's WHERE clause.",
      rls_without_policy: "RLS is enabled with no policy, so non-owner roles see nothing (deny-all).",
      policy_without_rls: "A policy exists but RLS is disabled, so the policy is inert.",
      derived_scope: "No company_id column; the policy scopes rows through a join to a company-scoped parent.",
    },
    source,
    roles,
    summary: summarize(tables, roles),
    tables,
  };
}

function stripVolatile(inventory) {
  const { generated_at: _generatedAt, ...rest } = inventory;
  return rest;
}

export function diffInventories(committed, fresh) {
  const problems = [];
  if (committed.source?.migration_head !== fresh.source.migration_head) {
    problems.push(`migration head: committed ${committed.source?.migration_head} vs database ${fresh.source.migration_head}`);
  }
  if (committed.source?.tenant_context_function_sha256 !== fresh.source.tenant_context_function_sha256) {
    problems.push("tenant context function definition changed");
  }
  const committedTables = new Map((committed.tables ?? []).map((table) => [table.table, table]));
  for (const table of fresh.tables) {
    const previous = committedTables.get(table.table);
    if (!previous) {
      problems.push(`new scoped table not in inventory: ${table.table} (${table.coverage})`);
      continue;
    }
    committedTables.delete(table.table);
    if (JSON.stringify(previous) !== JSON.stringify(table)) {
      problems.push(`table drifted: ${table.table} (${previous.coverage} -> ${table.coverage})`);
    }
  }
  for (const name of committedTables.keys()) problems.push(`inventory lists a table the database no longer has: ${name}`);
  if (JSON.stringify(stripVolatile(committed).roles) !== JSON.stringify(fresh.roles)) problems.push("role bypass/superuser posture changed");
  return problems;
}

function parseArgs(argv) {
  const options = { databaseUrl: process.env.HSM_COMPANY_OS_DATABASE_URL ?? null, psql: "psql", write: null, check: false, summary: false };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--database-url") options.databaseUrl = argv[++index] ?? fail("--database-url requires a value");
    else if (arg === "--psql") options.psql = argv[++index] ?? fail("--psql requires a path");
    else if (arg === "--write") options.write = argv[++index] ?? fail("--write requires a path");
    else if (arg === "--check") options.check = true;
    else if (arg === "--summary") options.summary = true;
    else if (arg === "--help") {
      process.stdout.write("Usage: node scripts/company-os-tenant-isolation-inventory.mjs [--database-url URL] [--psql BIN] [--write FILE | --check | --summary]\n");
      process.exit(0);
    } else fail(`unknown argument: ${arg}`);
  }
  if (!options.databaseUrl) fail("a database URL is required (--database-url or HSM_COMPANY_OS_DATABASE_URL)");
  return options;
}

export function main(argv = process.argv.slice(2)) {
  const options = parseArgs(argv);
  let inventory;
  try {
    inventory = collectInventory({ databaseUrl: options.databaseUrl, psqlBinary: options.psql });
  } catch (error) {
    fail(error.message);
  }
  if (options.check) {
    const committed = JSON.parse(readFileSync(resolve(root, INVENTORY_PATH), "utf8"));
    const problems = diffInventories(committed, inventory);
    if (problems.length > 0) {
      process.stderr.write(`tenant isolation inventory: ${INVENTORY_PATH} drifted from the database\n`);
      for (const problem of problems) process.stderr.write(`  - ${problem}\n`);
      process.stderr.write(`regenerate with: node scripts/company-os-tenant-isolation-inventory.mjs --database-url <url> --write ${INVENTORY_PATH}\n`);
      process.exit(1);
    }
    process.stdout.write(`tenant isolation inventory: ${INVENTORY_PATH} matches the database at ${inventory.source.migration_head}\n`);
    return;
  }
  if (options.write) {
    writeFileSync(resolve(root, options.write), `${JSON.stringify(inventory, null, 2)}\n`);
    process.stdout.write(`wrote ${options.write} (${inventory.tables.length} scoped tables at ${inventory.source.migration_head})\n`);
  }
  if (options.summary || !options.write) {
    process.stdout.write(`${JSON.stringify({ source: inventory.source, summary: inventory.summary }, null, 2)}\n`);
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
