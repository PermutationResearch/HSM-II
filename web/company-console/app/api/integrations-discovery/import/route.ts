import { NextRequest, NextResponse } from "next/server";

import { discoverCompanyIntegrations } from "@/app/lib/integration-discovery";
import {
  executeIntegrationImport,
  declaredBodyTooLarge,
  findForbiddenSecretKey,
  INTEGRATION_IMPORT_RESPONSE_SCHEMA,
  readBoundedUtf8Body,
  selectImportPrincipalBinding,
  type ConnectorAccountDraft,
} from "@/app/lib/integration-import";
import { runBrJson } from "@/app/lib/beads-cli";
import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import { companyOsServerFetch, withCompanyOsPrincipal } from "@/app/lib/company-os-server-auth";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";
import type { JsonValue } from "@/app/lib/json-value";
import { resolveCompanyPrincipalSession } from "@/app/lib/human-session";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const MAX_REQUEST_BYTES = 64 * 1024;
const CONNECTOR_API_TIMEOUT_MS = 10_000;
const PRINCIPAL_COOKIE = "hsm_principal_token";
const PRINCIPAL_COMPANY_COOKIE = "hsm_principal_company_id";
function consoleUpstreamBase(): string {
  return (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/+$/, "");
}

export async function POST(req: NextRequest) {
  // Durable, cross-company writes (bead creation + connector-account drafts)
  // must not be reachable unauthenticated. Gate with the same operator token
  // as every other protected console route.
  if (!verifyOperatorToken(req)) {
    return unauthorizedResponse();
  }
  if (declaredBodyTooLarge(req.headers, MAX_REQUEST_BYTES)) {
    return NextResponse.json(
      { error: `request body exceeds maximum size (${MAX_REQUEST_BYTES} bytes)` },
      { status: 413 },
    );
  }
  const boundedBody = await readBoundedUtf8Body(req.body, MAX_REQUEST_BYTES);
  if (!boundedBody.ok) {
    return NextResponse.json(
      { error: `request body exceeds maximum size (${MAX_REQUEST_BYTES} bytes)` },
      { status: 413 },
    );
  }
  const raw = boundedBody.text;
  let parsed: JsonValue = {};
  if (raw.trim()) {
    try {
      parsed = JSON.parse(raw);
    } catch {
      return NextResponse.json({ error: "invalid JSON body" }, { status: 400 });
    }
  }
  if (!isRecordValue(parsed)) {
    return NextResponse.json({ error: "JSON body must be an object" }, { status: 400 });
  }

  const secretKey = findForbiddenSecretKey(parsed);
  if (secretKey) {
    return NextResponse.json(
      { error: `secrets are not accepted by the import lane (field: ${secretKey}); connect credentials via connector accounts/vault` },
      { status: 400 },
    );
  }

  if (parsed.reviewed !== true) {
    return NextResponse.json(
      { error: "reviewed=true is required — review the discovery document before importing" },
      { status: 400 },
    );
  }

  const providerKey = asString(parsed.providerKey) ?? asString(parsed.provider_key);
  if (!providerKey) {
    return NextResponse.json({ error: "providerKey is required" }, { status: 400 });
  }

  // A caller-supplied actor starting with "-" would be parsed by the `br` CLI as
  // a flag (argument injection), so reject it before it reaches the argv builder.
  const actor = asString(parsed.actor);
  if (actor && actor.startsWith("-")) {
    return NextResponse.json(
      { error: "actor must not begin with '-'" },
      { status: 400 },
    );
  }

  const document = discoverCompanyIntegrations({ query: providerKey, limit: 25 }).find(
    (candidate) => candidate.providerKey === providerKey,
  );
  if (!document) {
    return NextResponse.json(
      { error: `unknown providerKey: ${providerKey}; run /api/integrations-discovery first` },
      { status: 404 },
    );
  }

  const requestedCompanyId = asString(parsed.companyId) ?? asString(parsed.company_id);
  const humanBinding = await resolveCompanyPrincipalSession(req);
  const principalBinding = humanBinding ?? selectImportPrincipalBinding({
      cookieToken: req.cookies.get(PRINCIPAL_COOKIE)?.value,
      cookieCompanyId: req.cookies.get(PRINCIPAL_COMPANY_COOKIE)?.value,
      headerToken: req.headers.get("x-hsm-principal-token"),
      requestedCompanyId,
    });
  const result = await withCompanyOsPrincipal(
    principalBinding?.token,
    () => executeIntegrationImport(
      document,
      {
        companyId: requestedCompanyId,
        actor,
        dryRun: parsed.dryRun === true,
      },
      {
        runBr: (args) => runBrJson(args),
        putConnectorAccount: (companyId, draft) => putConnectorAccount(companyId, draft),
      },
    ),
    principalBinding?.companyId,
  );

  return NextResponse.json(
    {
      schema: INTEGRATION_IMPORT_RESPONSE_SCHEMA,
      generatedAt: new Date().toISOString(),
      providerKey: document.providerKey,
      label: document.label,
      result,
    },
    { status: result.ok ? 200 : 502, headers: { "Cache-Control": "no-store" } },
  );
}

async function putConnectorAccount(
  companyId: string,
  draft: ConnectorAccountDraft,
): Promise<{ ok: boolean; status: number; body?: unknown; error?: string }> {
  const url = `${consoleUpstreamBase()}/api/company/companies/${encodeURIComponent(companyId)}/connector-accounts`;
  try {
    const response = await companyOsServerFetch(url, {
      method: "PUT",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(draft),
      signal: AbortSignal.timeout(CONNECTOR_API_TIMEOUT_MS),
      cache: "no-store",
    });
    const body = await response.json().catch(() => null);
    if (!response.ok) {
      const detail = isRecordValue(body) && isStringValue(body.error) ? body.error : response.statusText;
      return { ok: false, status: response.status, body, error: detail };
    }
    return { ok: true, status: response.status, body };
  } catch (error) {
    return {
      ok: false,
      status: 0,
      error: error instanceof Error ? error.message : "connector-accounts request failed",
    };
  }
}

function asString(value: JsonValue | null | undefined): string | undefined {
  return isStringValue(value) && value.trim() ? value.trim() : undefined;
}
