/**
 * Startup checks that run BEFORE a window is opened.
 *
 * The failure this exists to prevent: everything about the sidecar is fine, the panel opens,
 * and it renders an error card because something upstream — a stale `hsm_console` that cannot
 * read its own database, an unset company id, an API that is not running — cannot serve the
 * read. From inside the panel that is indistinguishable from "the attunement is broken", and
 * the operator has no way to tell which of the two it is.
 *
 * So the checks below deliberately go one step further than "is the API up": they perform a
 * real allowlisted read, because a Company OS that answers /health while failing every table
 * read is exactly the state that produces a blank board.
 */

import type { BridgeConfig, CompanyOsReadBridge } from "./bridge.js";

const MINIMUM_NODE_MAJOR = 22;

export interface PreflightCheck {
  name: string;
  ok: boolean;
  detail: string;
  /** Present when ok is false: what the operator should actually do. */
  remedy?: string;
}

export interface PreflightReport {
  ok: boolean;
  checks: PreflightCheck[];
}

export function nodeVersionCheck(version: string = process.versions.node): PreflightCheck {
  const major = Number.parseInt(version.split(".")[0] ?? "", 10);
  const ok = Number.isInteger(major) && major >= MINIMUM_NODE_MAJOR;
  return {
    name: "node",
    ok,
    detail: `v${version}`,
    remedy: ok
      ? undefined
      : `company-os-attune needs Node ${MINIMUM_NODE_MAJOR}+ for its global fetch and WebSocket; you are on v${version}.`,
  };
}

export function companyIdCheck(config: BridgeConfig): PreflightCheck {
  const value = config.defaultCompanyId;
  return {
    name: "company",
    ok: Boolean(value),
    detail: value ?? "unset",
    remedy: value
      ? undefined
      : "Set HSM_COMPANY_ID to the company whose work you want on the board.",
  };
}

export async function apiCheck(bridge: CompanyOsReadBridge, config: BridgeConfig): Promise<PreflightCheck> {
  try {
    await bridge.read("health");
    return { name: "api", ok: true, detail: `${config.apiBase} reachable` };
  } catch (error) {
    return {
      name: "api",
      ok: false,
      detail: `${config.apiBase} unreachable`,
      remedy:
        `Company OS is not answering at ${config.apiBase}. Start it (\`./target/debug/hsm_console\` ` +
        "from the repo root, with the repo .env loaded), or point HSM_COMPANY_API_BASE elsewhere.\n" +
        `  underlying error: ${error instanceof Error ? error.message : String(error)}`,
    };
  }
}

/**
 * A live read through the same allowlist an attunement uses. Reaching /health is not enough:
 * it touches no table, so it stays green while every real read fails.
 */
export async function readCheck(bridge: CompanyOsReadBridge, config: BridgeConfig): Promise<PreflightCheck> {
  if (!config.defaultCompanyId) {
    return { name: "read", ok: false, detail: "skipped — no company id" };
  }

  try {
    const response = await bridge.read("tasks", { limit: 1 });
    const tasks = Array.isArray(response) ? response : ((response as { tasks?: unknown[] })?.tasks ?? []);
    return { name: "read", ok: true, detail: `tasks readable (${tasks.length} returned with limit=1)` };
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    // A 500 carrying "permission denied" is the signature of a Company OS binary that predates
    // the database's capability-role separation: it queries as its bare LOGIN principal, which
    // holds no grants, so every table fails while /health stays green.
    const stale = /permission denied/i.test(message);
    return {
      name: "read",
      ok: false,
      detail: "tasks read failed",
      remedy: stale
        ? "Company OS answered /health but cannot read its own tables. That usually means the " +
          "running hsm_console binary is older than the database's role separation, so it never " +
          "assumes its capability role. Rebuild it (`cargo build --bin hsm_console`) and restart.\n" +
          `  underlying error: ${message}`
        : `Company OS refused an allowlisted read for company ${config.defaultCompanyId}. Check ` +
          "that the company id exists and that HSM_COMPANY_API_BEARER_TOKEN is set if the API " +
          `requires auth.\n  underlying error: ${message}`,
    };
  }
}

export async function preflight(
  bridge: CompanyOsReadBridge,
  config: BridgeConfig,
): Promise<PreflightReport> {
  const checks: PreflightCheck[] = [nodeVersionCheck(), companyIdCheck(config)];
  const api = await apiCheck(bridge, config);
  checks.push(api);
  // A read attempt against an unreachable API would only restate the same failure.
  if (api.ok) checks.push(await readCheck(bridge, config));
  return { ok: checks.every((check) => check.ok), checks };
}

/**
 * The company ids this API will serve, for when HSM_COMPANY_ID is unset or wrong. Returns an
 * empty list rather than throwing: this is a help affordance, not a check.
 */
export async function listCompanyIds(
  bridge: CompanyOsReadBridge,
  limit = 12,
): Promise<{ id: string; name: string }[]> {
  try {
    const response = await bridge.read("companies");
    const rows = Array.isArray(response)
      ? response
      : ((response as { companies?: unknown[] })?.companies ?? []);
    return rows
      .filter((row): row is Record<string, unknown> => typeof row === "object" && row !== null)
      .map((row) => ({ id: String(row.id ?? ""), name: String(row.name ?? row.slug ?? "") }))
      .filter((row) => row.id)
      .slice(0, limit);
  } catch {
    return [];
  }
}

export function formatReport(report: PreflightReport): string {
  const lines = report.checks.map(
    (check) => `  ${check.ok ? "ok  " : "FAIL"} ${check.name.padEnd(8)} ${check.detail}`,
  );
  const remedies = report.checks
    .filter((check) => !check.ok && check.remedy)
    .map((check) => `\n${check.remedy}`);
  return [...lines, ...remedies].join("\n");
}
