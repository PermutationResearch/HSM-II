import { createHash, randomUUID } from "node:crypto";
import { lstatSync, readFileSync } from "node:fs";
import { isAbsolute } from "node:path";
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";

const SCHEMA = "hsm.company_os.run_capability_event.v1";
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;

function required(name: string): string {
  const value = process.env[name]?.trim();
  if (!value) throw new Error(`governed OMP evidence requires ${name}`);
  return value;
}

function digest(value: unknown): string {
  return "sha256:" + createHash("sha256").update(JSON.stringify(value) ?? "null").digest("hex");
}

// Same contract as services/company-os-mcp-server/src/run-grant-file.ts: the
// parent session renews the run grant into this private file while OMP runs.
export function renewedRunGrant(
  path: string | undefined,
  companyId: string,
  runId: string,
): { payload: string; signature: string } | null {
  const filePath = path?.trim();
  if (!filePath) return null;
  if (!isAbsolute(filePath)) throw new Error("run grant file path must be absolute");
  const stat = lstatSync(filePath);
  if (!stat.isFile() || stat.isSymbolicLink() || (stat.mode & 0o077) !== 0
      || (typeof process.getuid === "function" && stat.uid !== process.getuid())
      || stat.size > 16 * 1024) {
    throw new Error("run grant file must be a private regular file owned by this user");
  }
  let grant: Record<string, unknown> | null;
  try {
    grant = JSON.parse(readFileSync(filePath, "utf8"));
  } catch {
    throw new Error("run grant file is not valid JSON");
  }
  if (!grant || grant.schema !== "hsm.company_os.run_grant_file.v1"
      || grant.company_id !== companyId || grant.run_id !== runId
      || typeof grant.payload !== "string" || !grant.payload
      || typeof grant.signature !== "string" || !grant.signature) {
    throw new Error("run grant file does not match this company and run");
  }
  return { payload: grant.payload, signature: grant.signature };
}

function binding() {
  const companyId = required("HSM_COMPANY_ID");
  const runId = required("HSM_COMPANY_OS_RUN_ID");
  if (!UUID.test(companyId) || !UUID.test(runId)) throw new Error("governed OMP evidence has invalid run identity");
  const renewed = renewedRunGrant(process.env.HSM_COMPANY_OS_RUN_GRANT_FILE, companyId, runId);
  return {
    companyId, runId,
    payload: renewed?.payload ?? required("HSM_COMPANY_OS_RUN_GRANT"),
    signature: renewed?.signature ?? required("HSM_COMPANY_OS_RUN_GRANT_SIGNATURE"),
  };
}

async function post(event: Record<string, unknown>): Promise<void> {
  const grant = binding();
  const response = await fetch(
    `http://127.0.0.1:3847/api/company/companies/${grant.companyId}/agent-runs/${grant.runId}/capability-actions/events`,
    {
      method: "POST",
      headers: {
        "content-type": "application/json",
        "x-hsm-run-capability-grant": grant.payload,
        "x-hsm-run-capability-signature": grant.signature,
      },
      body: JSON.stringify({
        schema: SCHEMA, grant_payload: grant.payload, grant_signature: grant.signature,
        event_id: randomUUID(), ...event,
      }),
      signal: AbortSignal.timeout(15_000),
    },
  );
  const result = await response.json().catch(() => ({}));
  if (!response.ok || !UUID.test(result.receipt_event_id ?? "")) {
    throw new Error(`Company OS did not record the OMP model step (HTTP ${response.status})`);
  }
}

export async function recordToolEvidence(input: {
  phase: "completed" | "failed" | "denied";
  name: string;
  actionId: string;
  authorizationReceiptId: string;
  settlementReceiptId?: string;
  toolInput: unknown;
  toolOutput?: unknown;
}): Promise<void> {
  if (process.env.HSM_COMPANY_OS_TUI_EVIDENCE !== "1") return;
  await post({
    kind: "tool", phase: input.phase, name: input.name,
    action_id: input.actionId,
    authorization_receipt_id: input.authorizationReceiptId,
    settlement_receipt_id: input.settlementReceiptId,
    input_digest: digest(input.toolInput),
    output_digest: input.toolOutput === undefined ? undefined : digest(input.toolOutput),
  });
}

/** A real OMP TUI turn writes a host model-step receipt before and after it. */
export default function companyOsRunEvidence(pi: ExtensionAPI) {
  const started = new Map<number, number>();
  pi.on("turn_start", async (event) => {
    started.set(event.turnIndex, Date.now());
    await post({ kind: "model", phase: "started", name: "omp", input_digest: digest({ turnIndex: event.turnIndex }) });
  });
  pi.on("turn_end", async (event) => {
    const message = event.message as unknown as Record<string, unknown>;
    const usage = message?.usage as Record<string, unknown> | undefined;
    const token = (key: string): number | undefined => {
      const value = usage?.[key];
      return typeof value === "number" && Number.isSafeInteger(value) && value >= 0 ? value : undefined;
    };
    await post({
      kind: "model", phase: message?.errorMessage ? "failed" : "completed", name: "omp",
      output_digest: digest(message),
      duration_ms: Math.max(0, Date.now() - (started.get(event.turnIndex) ?? Date.now())),
      prompt_tokens: token("input") ?? token("inputTokens"),
      completion_tokens: token("output") ?? token("outputTokens"),
    });
    started.delete(event.turnIndex);
  });
}
