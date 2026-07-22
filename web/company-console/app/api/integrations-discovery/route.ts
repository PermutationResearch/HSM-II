import { NextRequest, NextResponse } from "next/server";

import {
  INTEGRATION_DISCOVERY_CATALOG,
  discoverCompanyIntegrations,
  type IntegrationDiscoveryRequest,
  type IntegrationSurfaceKind,
} from "@/app/lib/integration-discovery";
import { declaredBodyTooLarge, readBoundedUtf8Body } from "@/app/lib/integration-import";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const MAX_REQUEST_BYTES = 64 * 1024;

export async function GET(req: NextRequest) {
  const params = req.nextUrl.searchParams;
  const request: IntegrationDiscoveryRequest = {
    query: params.get("q") ?? params.get("query") ?? undefined,
    domain: params.get("domain") ?? undefined,
    url: params.get("url") ?? undefined,
    declaredName: params.get("name") ?? undefined,
    category: params.get("category") ?? undefined,
    desiredSurfaces: parseSurfaces(params.get("surface") ?? params.get("surfaces") ?? undefined),
    limit: parseLimit(params.get("limit")),
  };
  return NextResponse.json(responseFor(request), { headers: { "Cache-Control": "no-store" } });
}

export async function POST(req: NextRequest) {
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
  let parsed: unknown = {};
  if (raw.trim()) {
    try {
      parsed = JSON.parse(raw);
    } catch {
      return NextResponse.json({ error: "invalid JSON body" }, { status: 400 });
    }
  }
  if (!isRecord(parsed)) {
    return NextResponse.json({ error: "JSON body must be an object" }, { status: 400 });
  }
  const request: IntegrationDiscoveryRequest = {
    query: asString(parsed.query),
    domain: asString(parsed.domain),
    url: asString(parsed.url),
    declaredName: asString(parsed.declaredName) ?? asString(parsed.name),
    category: asString(parsed.category),
    desiredSurfaces: asSurfaceArray(parsed.desiredSurfaces ?? parsed.surfaces),
    limit: typeof parsed.limit === "number" ? parsed.limit : undefined,
  };
  return NextResponse.json(responseFor(request), { headers: { "Cache-Control": "no-store" } });
}

function responseFor(request: IntegrationDiscoveryRequest) {
  const results = discoverCompanyIntegrations(request);
  return {
    schema: "hsm.company_os.integration_discovery_response.v1",
    request,
    catalog_size: INTEGRATION_DISCOVERY_CATALOG.length,
    results,
    next_actions: [
      "Review the discovery document and choose the needed surface.",
      "Create or select a connector account without pasting secrets into prompts.",
      "Import OpenAPI/HTTP surfaces into the tool catalog or install MCP/adapter surfaces.",
      "Run an integration health check and attach receipts before giving it to production agents.",
    ],
  };
}

function parseLimit(value: string | null): number | undefined {
  if (!value) return undefined;
  const parsed = Number.parseInt(value, 10);
  return Number.isFinite(parsed) ? parsed : undefined;
}

function parseSurfaces(value?: string): IntegrationSurfaceKind[] {
  if (!value) return [];
  return value
    .split(",")
    .map((item) => item.trim())
    .filter((item): item is IntegrationSurfaceKind => SURFACE_KINDS.has(item as IntegrationSurfaceKind));
}

function asSurfaceArray(value: unknown): IntegrationSurfaceKind[] {
  if (Array.isArray(value)) {
    return value.filter((item): item is IntegrationSurfaceKind =>
      typeof item === "string" && SURFACE_KINDS.has(item as IntegrationSurfaceKind),
    );
  }
  return typeof value === "string" ? parseSurfaces(value) : [];
}

function asString(value: unknown): string | undefined {
  return typeof value === "string" && value.trim() ? value.trim() : undefined;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return Boolean(value && typeof value === "object" && !Array.isArray(value));
}

const SURFACE_KINDS = new Set<IntegrationSurfaceKind>([
  "http",
  "openapi",
  "graphql",
  "mcp",
  "cli",
  "webhook",
  "rss",
  "browser",
]);
