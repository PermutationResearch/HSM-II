// Read-only Postgres access for Company OS scripts.
//
// The database URL comes from an explicit value, then the environment
// (HSM_COMPANY_OS_DATABASE_URL, DATABASE_URL), then the env files listed in
// config/env-files.txt, the same contract the launcher and hsm_console read.
// Queries run through psql with default_transaction_read_only forced on, so a
// script built on this module can never write.
import { spawnSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");

export const NO_DATABASE_URL =
  "no database URL: pass --database-url or set HSM_COMPANY_OS_DATABASE_URL (the launcher's env files are read too)";

function envFileValue(name) {
  const listPath = join(ROOT, "config", "env-files.txt");
  if (!existsSync(listPath)) return undefined;
  let value;
  for (const line of readFileSync(listPath, "utf8").split("\n")) {
    const relative = line.trim();
    if (!relative || relative.startsWith("#")) continue;
    const file = join(ROOT, relative);
    if (!existsSync(file)) continue;
    for (const raw of readFileSync(file, "utf8").split("\n")) {
      const match = raw.match(/^\s*(?:export\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.*)\s*$/);
      if (!match || match[1] !== name) continue;
      // Later files win, as in the launcher and hsm_console.
      value = match[2].replace(/^(['"])(.*)\1$/, "$2");
    }
  }
  return value || undefined;
}

const DEFAULT_URL_NAMES = ["HSM_COMPANY_OS_DATABASE_URL", "DATABASE_URL"];

// The database URL, or undefined when none is configured. Every name is looked
// up in the environment before any is looked up in the env files.
export function databaseUrl(explicit, names = DEFAULT_URL_NAMES) {
  return (
    explicit ||
    names.map((name) => process.env[name]).find(Boolean) ||
    names.map(envFileValue).find(Boolean) ||
    undefined
  );
}

function psqlBinary() {
  if (process.env.HSM_PSQL) return process.env.HSM_PSQL;
  for (const candidate of [
    "/opt/homebrew/opt/postgresql@16/bin/psql",
    "/usr/local/opt/postgresql@16/bin/psql",
  ]) {
    if (existsSync(candidate)) return candidate;
  }
  return "psql";
}

// Runs SQL in a READ ONLY transaction and returns trimmed unaligned output.
// psql variables are passed as -v name=value. Throws on any failure.
export function runPsqlReadOnly(url, sql, variables = {}) {
  const args = ["-X", "-q", "-A", "-t", "-v", "ON_ERROR_STOP=1"];
  for (const [name, value] of Object.entries(variables)) args.push("-v", `${name}=${value}`);
  args.push("-d", url, "-f", "-");
  const readOnly = "-c default_transaction_read_only=on";
  const result = spawnSync(psqlBinary(), args, {
    input: sql,
    encoding: "utf8",
    maxBuffer: 512 * 1024 * 1024,
    env: {
      ...process.env,
      PGOPTIONS: [process.env.PGOPTIONS, readOnly].filter(Boolean).join(" "),
    },
  });
  if (result.error) throw new Error(`could not run psql: ${result.error.message}`);
  if (result.status !== 0)
    throw new Error(`query failed: ${(result.stderr || "").trim() || `exit ${result.status}`}`);
  return result.stdout.trim();
}
