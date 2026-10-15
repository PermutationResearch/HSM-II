import { GovernanceError, timedFetch, validateRunBinding, type RunBinding } from "./company-os.ts";

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
export type BotIdentity = { company_id: string; company_agent_id: string };
export type BotWake = BotIdentity & { run_id: string; task_id: string; prompt: string; run_binding: RunBinding; approval_continuation?: boolean };
export function botIdentity(company: unknown, agent: unknown): BotIdentity {
  if (typeof company !== "string" || typeof agent !== "string" || !UUID.test(company) || !UUID.test(agent)) throw new GovernanceError("invalid company or agent identity", 400);
  return { company_id: company.toLowerCase(), company_agent_id: agent.toLowerCase() };
}
/** Renames and new runs never change the storage address. */
export function botKey(identity: BotIdentity): string { return `bot:${identity.company_id}:${identity.company_agent_id}`; }
export function parseWake(value: unknown): BotWake {
  const v = value as Record<string, unknown> | null;
  if (!v || v.schema !== "hsm.company_os.external_adapter.wake.v1") throw new GovernanceError("invalid wake schema", 400);
  const identity = botIdentity(v.company_id, v.company_agent_id);
  if (typeof v.run_id !== "string" || !UUID.test(v.run_id) || typeof v.task_id !== "string" || !UUID.test(v.task_id) || typeof v.prompt !== "string" || !v.prompt.trim() || v.prompt.length > 100_000) throw new GovernanceError("invalid wake run, task or prompt", 400);
  const bundle = v.instructions_bundle as { run_binding?: unknown } | undefined;
  const binding = validateRunBinding(bundle?.run_binding);
  if (binding.company_id !== identity.company_id || binding.run_id !== v.run_id.toLowerCase()) throw new GovernanceError("wake and grant identities differ", 409);
  return { ...identity, run_id: v.run_id.toLowerCase(), task_id: v.task_id.toLowerCase(), prompt: v.prompt, run_binding: binding, approval_continuation: v.approval_continuation === true };
}
/** Secret values stay in Worker bindings; only the identity is persisted. */
export function agentToken(env: Env, identity: BotIdentity): string {
  try {
    const tokens: unknown = JSON.parse(env.COMPANY_OS_AGENT_TOKENS ?? "{}");
    const value = tokens && typeof tokens === "object" && !Array.isArray(tokens) ? (tokens as Record<string, unknown>)[`${identity.company_id}:${identity.company_agent_id}`] : undefined;
    if (typeof value === "string" && value.length >= 16) return value;
  } catch { /* Never include secret config or parse errors in output. */ }
  throw new GovernanceError("agent credential is not configured", 503);
}
export async function verifyWake(env: Env, wake: BotWake, options: { purpose?: "execution" | "result" } = {}): Promise<void> {
  const token = agentToken(env, wake);
  let base: URL;
  try { base = new URL(env.COMPANY_OS_API_BASE ?? ""); } catch { throw new GovernanceError("Company OS is not configured", 503); }
  if (base.protocol !== "https:" && !(base.protocol === "http:" && ["127.0.0.1", "localhost"].includes(base.hostname))) throw new GovernanceError("invalid Company OS origin", 503);
  const headers: Record<string, string> = { accept: "application/json", "x-hsm-principal-token": token, "x-hsm-principal-company-id": wake.company_id };
  if (env.COMPANY_OS_BEARER_TOKEN) headers.authorization = `Bearer ${env.COMPANY_OS_BEARER_TOKEN}`;
  const get = async (path: string, extra: Record<string,string> = {}) => {
    try {
      const response = await timedFetch(fetch, new URL(path, base.origin), { method: "GET", redirect: "manual", headers: { ...headers, ...extra } }, 15_000);
      if (!response.ok) throw new Error();
      return await response.json() as Record<string, unknown>;
    } catch { throw new GovernanceError("Company OS could not verify this bot run", 403); }
  };
  const session = await get(`/api/company/companies/${wake.company_id}/work-packages/principal-session`);
  if (session.ok !== true || session.principal_kind !== "company_agent" || session.principal_id !== wake.company_agent_id || session.company_id !== wake.company_id) throw new GovernanceError("agent principal identity differs", 403);
  const live = await get(`/api/company/companies/${wake.company_id}/agent-runs/${wake.run_id}/capability-actions/identity${options.purpose === "result" ? "?purpose=result" : ""}`, { "x-hsm-run-capability-grant": wake.run_binding.payload, "x-hsm-run-capability-signature": wake.run_binding.signature });
  if (options.purpose !== "result" && (live.provider !== env.MODEL_PROVIDER?.trim() || live.model !== env.MODEL_ID?.trim())) throw new GovernanceError("run model differs from this Worker", 403);
  if (live.verified !== true || live.company_id !== wake.company_id || live.company_agent_id !== wake.company_agent_id || live.task_id !== wake.task_id || live.run_id !== wake.run_id) throw new GovernanceError("signed run identity differs", 403);
}
