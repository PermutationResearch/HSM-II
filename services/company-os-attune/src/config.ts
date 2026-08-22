/**
 * Environment resolution, deliberately identical to services/company-os-mcp-server/src/client.ts
 * so the sidecar reads the same credentials an operator has already configured.
 */

import type { BridgeConfig } from "./bridge.js";
import path from "node:path";

type Env = Record<string, string | undefined>;

function firstEnv(env: Env, keys: string[]): string | undefined {
  for (const key of keys) {
    const value = env[key];
    if (typeof value === "string" && value.trim()) return value.trim();
  }
  return undefined;
}

export function resolveBridgeConfig(env: Env = process.env): BridgeConfig {
  const defaultCompanyId = firstEnv(env, ["HSM_COMPANY_ID", "COMPANY_OS_COMPANY_ID"]);
  return {
    apiBase: (
      firstEnv(env, [
        "HSM_COMPANY_API_BASE",
        "HSM_COMPANY_API_URL",
        "HSM_API_URL",
        "HSM_HYPERGRAPH_URL",
      ]) ?? "http://127.0.0.1:3847"
    ).replace(/\/+$/, ""),
    bearerToken: firstEnv(env, [
      "HSM_COMPANY_API_BEARER_TOKEN",
      "HSM_COMPANY_API_BEARER",
      "HSM_COMPANY_API_TOKEN",
      "COMPANY_OS_API_TOKEN",
    ]),
    principalToken: firstEnv(env, ["HSM_COMPANY_PRINCIPAL_TOKEN", "HSM_PRINCIPAL_TOKEN"]),
    principalCompanyId:
      firstEnv(env, ["HSM_COMPANY_PRINCIPAL_COMPANY_ID", "COMPANY_OS_PRINCIPAL_COMPANY_ID"]) ??
      defaultCompanyId,
    defaultCompanyId,
    projectRoot:
      firstEnv(env, ["HSM_ATTUNE_PROJECT_ROOT"]) ?? path.resolve(import.meta.dirname, "../../.."),
    codexStateFile:
      firstEnv(env, ["HSM_CODEX_STATE_FILE"]) ??
      (env.HOME ? path.join(env.HOME, ".codex", ".codex-global-state.json") : undefined),
  };
}
