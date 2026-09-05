import {
  COMPANY_OS_EXECUTOR_REQUEST_SCHEMA,
  COMPANY_OS_EXECUTOR_RESPONSE_SCHEMA,
  type IntegrationDiscoveryDocument,
  type IntegrationExecutorAdapter,
} from "@/app/lib/integration-discovery";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";
import type { JsonObject, JsonValue } from "@/app/lib/json-value";

export const INTEGRATION_IMPORT_SCHEMA = "hsm.company_os.integration_import.v1";
export const INTEGRATION_IMPORT_RESPONSE_SCHEMA = "hsm.company_os.integration_import_response.v1";

export function utf8ByteLength(value: string): number {
  return new TextEncoder().encode(value).byteLength;
}

export function declaredBodyTooLarge(headers: Headers, maximumBytes: number): boolean {
  const raw = headers.get("content-length");
  if (raw === null) return false;
  const declared = Number(raw);
  return Number.isFinite(declared) && declared >= 0 && declared > maximumBytes;
}

export type BoundedBodyReadResult =
  | { ok: true; text: string }
  | { ok: false; reason: "too_large" };

export type BoundedRawBodyReadResult =
  | { ok: true; bytes: Uint8Array }
  | { ok: false; reason: "too_large" };

export async function readBoundedBody(
  body: ReadableStream<Uint8Array> | null,
  maximumBytes: number,
): Promise<BoundedRawBodyReadResult> {
  if (!body) return { ok: true, bytes: new Uint8Array() };

  const reader = body.getReader();
  const chunks: Uint8Array[] = [];
  let totalBytes = 0;
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      if (!value?.byteLength) continue;
      if (totalBytes + value.byteLength > maximumBytes) {
        await reader.cancel("request body too large");
        return { ok: false, reason: "too_large" };
      }
      chunks.push(value);
      totalBytes += value.byteLength;
    }
  } finally {
    reader.releaseLock();
  }

  const bytes = new Uint8Array(totalBytes);
  let offset = 0;
  for (const chunk of chunks) {
    bytes.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return { ok: true, bytes };
}

export async function readBoundedUtf8Body(
  body: ReadableStream<Uint8Array> | null,
  maximumBytes: number,
): Promise<BoundedBodyReadResult> {
  const result = await readBoundedBody(body, maximumBytes);
  return result.ok
    ? { ok: true, text: new TextDecoder().decode(result.bytes) }
    : result;
}

type ImportPrincipalInputs = {
  cookieToken?: string | null;
  cookieCompanyId?: string | null;
  headerToken?: string | null;
  requestedCompanyId?: string | null;
};

export function selectImportPrincipalBinding({
  cookieToken,
  cookieCompanyId,
  headerToken,
  requestedCompanyId,
}: ImportPrincipalInputs): { token: string; companyId: string } | null {
  const sessionToken = cookieToken?.trim();
  const sessionCompanyId = cookieCompanyId?.trim();
  if (sessionToken && sessionCompanyId) {
    return { token: sessionToken, companyId: sessionCompanyId };
  }

  const serverToken = headerToken?.trim();
  const targetCompanyId = requestedCompanyId?.trim();
  return serverToken && targetCompanyId
    ? { token: serverToken, companyId: targetCompanyId }
    : null;
}

const FORBIDDEN_CREDENTIAL_KEYS = new Set([
  "token",
  "secret",
  "password",
  "apikey",
  "accesstoken",
  "refreshtoken",
  "authstate",
  "clientsecret",
]);

export function findForbiddenSecretKey(value: JsonValue): string | undefined {
  if (Array.isArray(value)) {
    for (const item of value) {
      const found = findForbiddenSecretKey(item);
      if (found) return found;
    }
    return undefined;
  }
  if (isRecordValue(value)) {
    for (const [key, child] of Object.entries(value)) {
      const canonicalKey = key.toLowerCase().replace(/[^a-z0-9]/g, "");
      if (FORBIDDEN_CREDENTIAL_KEYS.has(canonicalKey)) return key;
      const found = findForbiddenSecretKey(child);
      if (found) return found;
    }
  }
  return undefined;
}

export type IntegrationImportReceiptStatus = "created" | "planned" | "skipped" | "failed";

export type IntegrationImportReceipt = {
  type: "health_check_bead" | "connector_account_draft" | "tool_candidates";
  status: IntegrationImportReceiptStatus;
  summary: string;
  payload?: JsonObject;
};

export type ConnectorAccountDraft = {
  provider: string;
  account_ref: string;
  status: "needs_credentials";
  account_label: string;
  scopes: string[];
  config_meta: {
    schema: typeof INTEGRATION_IMPORT_SCHEMA;
    source: "integration_discovery";
    executorRuntime: "executor";
    executorRequestSchema: typeof COMPANY_OS_EXECUTOR_REQUEST_SCHEMA;
    executorResponseSchema: typeof COMPANY_OS_EXECUTOR_RESPONSE_SCHEMA;
    modelAgnostic: true;
    basis: string[];
    envVars: string[];
    surfaces: string[];
    riskLevel: string;
    docsUrl?: string;
  };
};

export type HealthCheckBeadPlan = {
  title: string;
  description: string;
  labels: string;
  priority: string;
  issue_type: "task";
};

export type IntegrationImportPlan = {
  schema: typeof INTEGRATION_IMPORT_SCHEMA;
  providerKey: string;
  connectorAccountDraft: ConnectorAccountDraft;
  execution: IntegrationDiscoveryDocument["execution"];
  toolCandidates: Array<{
    toolKey: string;
    displayName: string;
    surfaceKind: string;
    installTarget: string;
    executorAdapter: IntegrationExecutorAdapter;
    executorRequestSchema: typeof COMPANY_OS_EXECUTOR_REQUEST_SCHEMA;
    requiredPermissions: string[];
    approvalMode: string;
    expectedReceipts: string[];
  }>;
  healthCheckBead: HealthCheckBeadPlan;
};

export type IntegrationImportOptions = {
  companyId?: string | null;
  actor?: string;
  dryRun?: boolean;
};

export type IntegrationImportIo = {
  runBr: (args: string[]) => { ok: boolean; data?: JsonValue | null; error?: string; command: string };
  putConnectorAccount: (
    companyId: string,
    draft: ConnectorAccountDraft,
  ) => Promise<{ ok: boolean; status: number; body?: unknown; error?: string }>;
};

export type IntegrationImportResult = {
  schema: typeof INTEGRATION_IMPORT_SCHEMA;
  providerKey: string;
  label: string;
  dryRun: boolean;
  ok: boolean;
  plan: IntegrationImportPlan;
  createdBeadId: string | null;
  receipts: IntegrationImportReceipt[];
};

/** Pure planner: shape the executor-side records from a reviewed discovery document. No IO, no secrets. */
export function buildIntegrationImportPlan(document: IntegrationDiscoveryDocument): IntegrationImportPlan {
  const envVars = uniqueStrings(document.credentials.flatMap((cred) => cred.envVars));
  const scopes = uniqueStrings(document.credentials.flatMap((cred) => cred.scopes));
  const surfaceKinds = uniqueStrings(document.surfaces.map((surface) => surface.kind));

  const connectorAccountDraft: ConnectorAccountDraft = {
    provider: document.providerKey,
    account_ref: `discovery:${document.providerKey}`,
    status: "needs_credentials",
    account_label: document.label,
    scopes,
    config_meta: {
      schema: INTEGRATION_IMPORT_SCHEMA,
      source: "integration_discovery",
      executorRuntime: "executor",
      executorRequestSchema: COMPANY_OS_EXECUTOR_REQUEST_SCHEMA,
      executorResponseSchema: COMPANY_OS_EXECUTOR_RESPONSE_SCHEMA,
      modelAgnostic: true,
      basis: document.basis,
      envVars,
      surfaces: surfaceKinds,
      riskLevel: document.policy.riskLevel,
      docsUrl: document.docsUrl,
    },
  };

  const descriptionLines = [
    `Verify the ${document.label} integration end to end before agents rely on it.`,
    `Surfaces: ${surfaceKinds.join(", ") || "none discovered"}.`,
    "Route provider transport through the model-neutral Company OS Executor contract; model selection is owned by the runtime, not this integration record.",
    envVars.length ? `Credentials expected via env/vault: ${envVars.join(", ")} (never in prompts).` : "No credential env vars discovered.",
    document.docsUrl ? `Docs: ${document.docsUrl}` : "",
    "Close this bead only after a real health check call succeeds and receipts are attached.",
  ].filter(Boolean);

  const healthCheckBead: HealthCheckBeadPlan = {
    title: `Health check: connect ${document.label} integration`,
    description: descriptionLines.join("\n"),
    labels: uniqueStrings(["integration", "company-os", "discovery", document.providerKey]).join(","),
    priority: document.policy.riskLevel === "high" ? "1" : "2",
    issue_type: "task",
  };

  return {
    schema: INTEGRATION_IMPORT_SCHEMA,
    providerKey: document.providerKey,
    connectorAccountDraft,
    execution: document.execution,
    toolCandidates: document.toolBlueprints.map((blueprint) => ({
      toolKey: blueprint.toolKey,
      displayName: blueprint.displayName,
      surfaceKind: blueprint.surfaceKind,
      installTarget: blueprint.installTarget,
      executorAdapter: blueprint.executorAdapter,
      executorRequestSchema: blueprint.executorRequestSchema,
      requiredPermissions: blueprint.requiredPermissions,
      approvalMode: blueprint.approvalMode,
      expectedReceipts: blueprint.expectedReceipts,
    })),
    healthCheckBead,
  };
}

/** `br create` argv for the health-check bead — same argument contract as the beads-viewer route. */
export function buildHealthCheckBeadArgs(bead: HealthCheckBeadPlan, actor: string): string[] {
  // Defense-in-depth against argv/flag injection: an actor beginning with "-"
  // would be consumed by `br` as a flag rather than a value. Callers should
  // reject such input upstream; here we fall back to a safe default.
  const safeActor = actor.startsWith("-") ? "company-os" : actor;
  return [
    "create",
    bead.title,
    "--actor",
    safeActor,
    "--json",
    "--type",
    bead.issue_type,
    "--description",
    bead.description,
    "--labels",
    bead.labels,
    "--priority",
    bead.priority,
  ];
}

/**
 * Execute the import plan with injectable IO so behavior tests can run it
 * without a live `br` binary or console API.
 * Boundaries: the connector account is a secret-free draft (`needs_credentials`);
 * tool candidates are planned, not installed — OpenAPI/adapter install stays a
 * governed follow-up lane.
 */
export async function executeIntegrationImport(
  document: IntegrationDiscoveryDocument,
  options: IntegrationImportOptions,
  io: IntegrationImportIo,
): Promise<IntegrationImportResult> {
  const plan = buildIntegrationImportPlan(document);
  const actor = options.actor?.trim() || "company-os";
  const dryRun = options.dryRun === true;
  const receipts: IntegrationImportReceipt[] = [];
  let createdBeadId: string | null = null;
  const companyId = options.companyId?.trim();
  let connectorReady = !companyId || dryRun;

  if (!companyId) {
    receipts.push({
      type: "connector_account_draft",
      status: "skipped",
      summary: "no companyId provided — connector-account draft not created",
      payload: { draft: plan.connectorAccountDraft },
    });
  } else if (dryRun) {
    receipts.push({
      type: "connector_account_draft",
      status: "planned",
      summary: `dry run: would create needs_credentials draft for ${plan.connectorAccountDraft.provider}`,
      payload: { draft: plan.connectorAccountDraft },
    });
  } else {
    const putResult = await io.putConnectorAccount(companyId, plan.connectorAccountDraft);
    connectorReady = putResult.ok;
    receipts.push({
      type: "connector_account_draft",
      status: putResult.ok ? "created" : "failed",
      summary: putResult.ok
        ? `connector-account draft upserted for ${plan.connectorAccountDraft.provider} (needs_credentials, no secrets)`
        : `connector-accounts API failed (HTTP ${putResult.status}): ${putResult.error ?? "unknown error"}`,
      payload: { draft: plan.connectorAccountDraft },
    });
  }

  if (dryRun) {
    receipts.push({
      type: "health_check_bead",
      status: "planned",
      summary: `dry run: would create bead "${plan.healthCheckBead.title}"`,
      payload: { ...plan.healthCheckBead },
    });
  } else if (!connectorReady) {
    receipts.push({
      type: "health_check_bead",
      status: "skipped",
      summary: "connector-account draft failed — bead was not created, preventing an orphan follow-up task",
    });
  } else {
    const beadResult = io.runBr(buildHealthCheckBeadArgs(plan.healthCheckBead, actor));
    if (beadResult.ok) {
      createdBeadId = extractBeadId(beadResult.data);
      receipts.push({
        type: "health_check_bead",
        status: "created",
        summary: createdBeadId
          ? `created health-check bead ${createdBeadId}`
          : "created health-check bead (id not returned by br)",
        payload: { command: beadResult.command, beadId: createdBeadId },
      });
    } else {
      receipts.push({
        type: "health_check_bead",
        status: "failed",
        summary: `br create failed: ${beadResult.error ?? "unknown error"} — install beads_rust br or set HSM_BR_BIN`,
        payload: { command: beadResult.command },
      });
    }
  }

  receipts.push({
    type: "tool_candidates",
    status: "planned",
    summary: `${plan.toolCandidates.length} tool candidate(s) ready for governed catalog/adapter install`,
    payload: { candidates: plan.toolCandidates },
  });

  return {
    schema: INTEGRATION_IMPORT_SCHEMA,
    providerKey: document.providerKey,
    label: document.label,
    dryRun,
    ok: !receipts.some((receipt) => receipt.status === "failed"),
    plan,
    createdBeadId,
    receipts,
  };
}

function extractBeadId(data: JsonValue | null | undefined): string | null {
  if (!data) return null;
  if (Array.isArray(data)) return extractBeadId(data[0]);
  if (isRecordValue(data)) {
    if (isStringValue(data.id) && data.id.trim()) return data.id.trim();
    if (data.issue) return extractBeadId(data.issue);
  }
  if (isStringValue(data) && data.trim()) return data.trim();
  return null;
}

function uniqueStrings(values: string[]): string[] {
  return [...new Set(values.map((value) => value.trim()).filter(Boolean))];
}
