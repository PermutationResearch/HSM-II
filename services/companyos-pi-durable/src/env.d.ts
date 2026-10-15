// Bindings, vars and secrets. Secrets (set with `wrangler secret put`):
// OPERATOR_TOKEN, ANTHROPIC_API_KEY, COMPANY_OS_AGENT_TOKENS,
// COMPANY_OS_BEARER_TOKEN (optional), COMPANY_OS_PRINCIPAL_TOKEN (legacy only).
interface PiEnv {
  PI_AGENT: DurableObjectNamespace<import("./agent.ts").PiAgent>;
  LOADER?: WorkerLoader;
  AGENT_NAME?: string;
  MODEL_PROVIDER?: string;
  MODEL_ID?: string;
  COMPACTOR_MODEL_ID?: string;
  COMPANY_OS_API_BASE?: string;
  COMPANY_OS_BEARER_TOKEN?: string;
  /** The agent's Company OS principal token (secret); required for principal-scoped routes. */
  COMPANY_OS_PRINCIPAL_TOKEN?: string;
  /** Secret JSON map keyed by company UUID:agent UUID; no shared-token fallback. */
  COMPANY_OS_AGENT_TOKENS?: string;
  /** Explicitly allow the historical operator-owned agent namespace. */
  ALLOW_LEGACY_OPERATOR_AGENTS?: string;
  OPERATOR_TOKEN?: string;
  ANTHROPIC_API_KEY?: string;
  OPTCHAT_NODE_BYTES?: string;
  OPTCHAT_VIEW_BYTES?: string;
  WORLD_STEWARD_INTERVAL_MS?: string;
}

interface Env extends PiEnv {}
declare namespace Cloudflare {
  interface Env extends PiEnv {}
}
