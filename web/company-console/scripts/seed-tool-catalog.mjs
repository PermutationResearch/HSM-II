#!/usr/bin/env node
/**
 * seed-tool-catalog.mjs
 *
 * Bootstraps the company_tool_catalog Postgres table with all 70+ native HSM tools
 * for a given company by calling the Rust backend's seed-builtin endpoint.
 *
 * The Rust endpoint (`POST /api/company/companies/{id}/tools/seed-builtin`) instantiates
 * a live ToolRegistry, extracts real schemas from every registered tool, and upserts
 * them into company_tool_catalog. Fully idempotent — safe to run repeatedly.
 *
 * Usage:
 *   HSM_CONSOLE_URL=http://localhost:3847 HSM_COMPANY_ID=<uuid> node scripts/seed-tool-catalog.mjs
 *
 * Or via npm:
 *   npm run seed:tools
 *
 * Required env vars (also read from .env.local / shell):
 *   HSM_CONSOLE_URL   — Rust console API base URL (default: http://127.0.0.1:3847)
 *   HSM_COMPANY_ID    — UUID of the company to seed
 *
 * Optional:
 *   HSM_ALL_COMPANIES — Set to "1" to seed every company found via the companies API
 */

import { readFileSync, existsSync } from "node:fs";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";

// ---------------------------------------------------------------------------
// Load .env.local (best-effort, no hard dependency on dotenv)
// ---------------------------------------------------------------------------
const __dir = dirname(fileURLToPath(import.meta.url));
for (const envFile of [".env.local", ".env"]) {
  const p = join(__dir, "..", envFile);
  if (existsSync(p)) {
    for (const line of readFileSync(p, "utf8").split("\n")) {
      const m = line.match(/^([A-Z_][A-Z0-9_]*)=(.*)$/);
      if (m && !process.env[m[1]]) {
        process.env[m[1]] = m[2].replace(/^["']|["']$/g, "");
      }
    }
    break;
  }
}

// ---------------------------------------------------------------------------
// Config
// ---------------------------------------------------------------------------
const BASE = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/+$/, "");
const COMPANY_ID = process.env.HSM_COMPANY_ID ?? "";
const SEED_ALL = process.env.HSM_ALL_COMPANIES === "1";

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------
async function seedCompany(companyId) {
  const url = `${BASE}/api/company/companies/${companyId}/tools/seed-builtin`;
  console.log(`  → POST ${url}`);
  const res = await fetch(url, { method: "POST" });
  const body = await res.json().catch(() => ({}));
  if (!res.ok) {
    throw new Error(`HTTP ${res.status}: ${JSON.stringify(body)}`);
  }
  return body;
}

async function listCompanies() {
  const url = `${BASE}/api/company/companies`;
  const res = await fetch(url);
  if (!res.ok) throw new Error(`Failed to list companies: HTTP ${res.status}`);
  const body = await res.json();
  // shape: { companies: [{id, name, …}] }
  return (body.companies ?? []).map((c) => ({ id: c.id, name: c.name ?? c.slug ?? c.id }));
}

// ---------------------------------------------------------------------------
// Main
// ---------------------------------------------------------------------------
async function main() {
  console.log("HSM Tool Catalog Seed");
  console.log("  API base:", BASE);

  if (SEED_ALL) {
    // Seed every company
    console.log("  Mode: all companies");
    let companies;
    try {
      companies = await listCompanies();
    } catch (e) {
      console.error("✗ Could not list companies:", e.message);
      process.exit(1);
    }
    if (companies.length === 0) {
      console.warn("  No companies found.");
      return;
    }
    let ok = 0;
    let fail = 0;
    for (const { id, name } of companies) {
      try {
        const result = await seedCompany(id);
        console.log(`  ✓ ${name} (${id}): seeded ${result.seeded ?? "?"} tools`);
        ok++;
      } catch (e) {
        console.error(`  ✗ ${name} (${id}):`, e.message);
        fail++;
      }
    }
    console.log(`\nDone: ${ok} seeded, ${fail} failed`);
    if (fail > 0) process.exit(1);
  } else {
    // Single company
    if (!COMPANY_ID) {
      console.error(
        "✗ HSM_COMPANY_ID is not set.\n" +
          "  Set it in .env.local, export it, or run:\n" +
          "  HSM_COMPANY_ID=<uuid> npm run seed:tools"
      );
      process.exit(1);
    }
    console.log("  Company ID:", COMPANY_ID);
    try {
      const result = await seedCompany(COMPANY_ID);
      console.log(`\n✓ Seeded ${result.seeded ?? "?"} tools into company_tool_catalog`);
    } catch (e) {
      console.error("\n✗ Seed failed:", e.message);
      process.exit(1);
    }
  }
}

main().catch((e) => {
  console.error("Unexpected error:", e);
  process.exit(1);
});
