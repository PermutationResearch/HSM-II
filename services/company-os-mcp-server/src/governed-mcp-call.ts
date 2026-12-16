import { createHash, randomUUID } from "node:crypto";
import type { CompanyOsMcpClient } from "./client.js";
import { beginOmpTransport } from "./omp-transport-guard.js";
import { readRenewedRunGrant } from "./run-grant-file.js";

const ACTION_SCHEMA = "hsm.company_os.run_capability_action.v1";
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;

function digest(value: unknown): string {
  return (
    "sha256:" +
    createHash("sha256")
      .update(JSON.stringify(value) ?? "null")
      .digest("hex")
  );
}

function governedEnvironment(): {
  companyId: string;
  runId: string;
  payload: string;
  signature: string;
} | null {
  const payload = process.env.HSM_COMPANY_OS_MCP_RUN_GRANT?.trim();
  const signature = process.env.HSM_COMPANY_OS_MCP_RUN_GRANT_SIGNATURE?.trim();
  const runId = process.env.COMPANY_OS_BROKER_RUN_ID?.trim();
  const companyId = process.env.HSM_COMPANY_ID?.trim();
  if (!payload && !signature && process.env.HSM_COMPANY_OS_RUN_GRANT_REQUIRED !== "1") return null;
  if (
    !payload ||
    !signature ||
    !runId ||
    !UUID.test(runId) ||
    !companyId ||
    !UUID.test(companyId)
  ) {
    throw new Error("governed MCP call requires a complete signed run binding");
  }
  // The admission grant expires; the parent session renews it into this file.
  const renewed = readRenewedRunGrant(process.env.HSM_COMPANY_OS_RUN_GRANT_FILE, companyId, runId);
  return renewed
    ? { companyId, runId, payload: renewed.payload, signature: renewed.signature }
    : { companyId, runId, payload, signature };
}

async function postAction(
  client: CompanyOsMcpClient,
  path: string,
  binding: NonNullable<ReturnType<typeof governedEnvironment>>,
  body: unknown,
): Promise<{
  status: number;
  value: Record<string, unknown>;
}> {
  const base = new URL(client.apiBase);
  if (base.origin !== "http://127.0.0.1:3847" || base.pathname !== "/") {
    throw new Error("governed MCP calls require the local Company OS host origin");
  }
  const response = await fetch(new URL(path, base), {
    method: "POST",
    headers: {
      "content-type": "application/json",
      "x-hsm-run-capability-grant": binding.payload,
      "x-hsm-run-capability-signature": binding.signature,
    },
    body: JSON.stringify(body),
    signal: AbortSignal.timeout(15_000),
  });
  const value: unknown = await response.json();
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    throw new Error("Company OS returned an invalid run action response");
  }
  return { status: response.status, value: value as Record<string, unknown> };
}

/** Host-authorize and receipt every governed MCP invocation before execution. */
export async function withGovernedMcpCall<T>(
  client: CompanyOsMcpClient,
  tool: string,
  input: unknown,
  authority: "read_only" | "governed" | "contextual",
  run: () => Promise<T>,
  declaredRisk?: number,
): Promise<T> {
  const binding = governedEnvironment();
  const bridge = process.env.HSM_COMPANY_OS_OMP_TRANSPORT_GUARD === "1";
  if (!binding) {
    if (bridge) throw new Error("OMP transport requires a signed run binding");
    return run();
  }
  if (client.defaultCompanyId !== binding.companyId) {
    throw new Error("governed MCP client company differs from the signed run company");
  }
  const report = bridge ? await beginOmpTransport(tool, input) : undefined;
  let value: T;
  try {
    value = await executeHostAction(
      client,
      tool,
      input,
      authority,
      run,
      declaredRisk,
      binding,
      bridge,
    );
  } catch (error) {
    // A denied admission or an unconfirmed host receipt also fails the outer call.
    if (report) await report("error", digest({ error: String(error) }));
    throw error;
  }
  // Never retry a failed success report as a second (contradictory) settlement.
  if (report) await report("success", digest(value));
  return value;
}

function matchesHostReceipt(value: Record<string, unknown>, actionId: string): boolean {
  return (
    value.action_id === actionId &&
    typeof value.receipt_event_id === "string" &&
    UUID.test(value.receipt_event_id)
  );
}

async function executeHostAction<T>(
  client: CompanyOsMcpClient,
  tool: string,
  input: unknown,
  authority: "read_only" | "governed" | "contextual",
  run: () => Promise<T>,
  declaredRisk: number | undefined,
  binding: NonNullable<ReturnType<typeof governedEnvironment>>,
  bridge: boolean,
): Promise<T> {
  const actionId = randomUUID();
  const root =
    "/api/company/companies/" +
    binding.companyId +
    "/agent-runs/" +
    binding.runId +
    "/capability-actions";
  const authorized = await postAction(client, root + "/authorize", binding, {
    schema: ACTION_SCHEMA,
    action_id: actionId,
    grant_payload: binding.payload,
    grant_signature: binding.signature,
    kind: "mcp",
    tool_name: tool,
    targets: ["company:" + binding.companyId],
    command: digest(input),
    risk_score: authority === "read_only" ? 0 : (declaredRisk ?? 0.7),
  });
  const decision = authorized.value.decision;
  if (
    authorized.status !== 200 ||
    decision !== "allow" ||
    typeof authorized.value.binding_digest !== "string" ||
    (bridge && !matchesHostReceipt(authorized.value, actionId))
  ) {
    const receipt =
      typeof authorized.value.receipt_event_id === "string"
        ? " receipt " + authorized.value.receipt_event_id
        : "";
    throw new Error(
      "Company OS refused " +
        tool +
        ": " +
        String(authorized.value.reason ?? authorized.value.error ?? authorized.status) +
        receipt,
    );
  }
  const bindingDigest = authorized.value.binding_digest;
  let result: T | undefined;
  let failure: { error: unknown } | undefined;
  client.bindGovernedRunAction({
    grant: binding.payload,
    signature: binding.signature,
    actionId,
    toolName: tool,
  });
  try {
    result = await run();
  } catch (error) {
    failure = { error };
  } finally {
    client.bindGovernedRunAction();
  }
  const outcome = failure ? "error" : "success";
  const settled = await postAction(client, root + "/" + actionId + "/settle", binding, {
    schema: ACTION_SCHEMA,
    grant_payload: binding.payload,
    grant_signature: binding.signature,
    binding_digest: bindingDigest,
    outcome,
    result_digest: digest(failure ? { error: String(failure.error) } : result),
  });
  // A host replay returns the original receipt without repeating its outcome.
  const matchesOutcome =
    settled.value.outcome === outcome ||
    (settled.value.idempotent === true && settled.value.outcome === undefined);
  if (
    settled.status !== 200 ||
    settled.value.settled !== true ||
    (bridge && (!matchesOutcome || !matchesHostReceipt(settled.value, actionId)))
  ) {
    throw new Error("Company OS could not settle the host MCP receipt for " + tool);
  }
  if (failure) throw failure.error;
  return result as T;
}
