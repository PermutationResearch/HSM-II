import "server-only";

import { AsyncLocalStorage } from "node:async_hooks";
import { normalizeCompanyId } from "@/app/lib/proxy-safety";

const COMPANY_OS_UPSTREAM = (
  process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847"
).replace(/\/+$/, "");

type PrincipalSession = { token: string; companyId: string };

const principalSession = new AsyncLocalStorage<PrincipalSession | null>();

/**
 * One correlation id per inbound Console request, carried to every Company OS
 * call made while serving it. The Rust side (`event_provenance.rs`) reads
 * `X-Correlation-Id`, requires a UUID, and stamps it on every ledger row the
 * request produces, so a Console turn and its run events share one key.
 */
const correlationScope = new AsyncLocalStorage<string>();

const UUID_PATTERN = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

/** Keep a caller-supplied UUID; mint one for anything else (never fail closed on a trace id). */
export function resolveCorrelationId(header: string | null | undefined): string {
  const candidate = (header ?? "").trim();
  return UUID_PATTERN.test(candidate) ? candidate.toLowerCase() : crypto.randomUUID();
}

export function withCompanyOsCorrelation<T>(correlationId: string, operation: () => T): T {
  return correlationScope.run(resolveCorrelationId(correlationId), operation);
}

export function currentCompanyOsCorrelationId(): string | null {
  return correlationScope.getStore() ?? null;
}

function targetCompanyId(input: RequestInfo | URL): string | null {
  try {
    const target = new URL(input instanceof Request ? input.url : input.toString(), COMPANY_OS_UPSTREAM);
    const match = target.pathname.match(/^\/api\/company\/companies\/([^/]+)(?:\/|$)/);
    return match ? normalizeCompanyId(decodeURIComponent(match[1])) : null;
  } catch {
    return null;
  }
}

/**
 * Task routes do not repeat the company ID in their URL. They are still
 * tenant-scoped server-side by the task row, so an authenticated principal may
 * be forwarded to this narrowly defined route family. Do not generalize this
 * to arbitrary Company OS paths: company-addressed URLs must continue to
 * match the bound session company explicitly.
 */
function isTaskScopedCompanyRequest(input: RequestInfo | URL): boolean {
  try {
    const target = new URL(input instanceof Request ? input.url : input.toString(), COMPANY_OS_UPSTREAM);
    const upstream = new URL(COMPANY_OS_UPSTREAM);
    return (
      target.origin === upstream.origin &&
      /^\/api\/company\/tasks\/[^/]+(?:\/|$)/.test(target.pathname)
    );
  } catch {
    return false;
  }
}

function isCompanyOsRequest(input: RequestInfo | URL): boolean {
  try {
    const target = new URL(
      input instanceof Request ? input.url : input.toString(),
      COMPANY_OS_UPSTREAM,
    );
    const upstream = new URL(COMPANY_OS_UPSTREAM);
    return (
      target.origin === upstream.origin &&
      (target.pathname.startsWith("/api/company/") ||
        target.pathname.startsWith("/api/approvals/"))
    );
  } catch {
    return false;
  }
}

/**
 * Bind the HttpOnly principal session to every asynchronous Company OS call
 * made during one AgentChat request. AsyncLocalStorage keeps concurrent users'
 * credentials isolated while allowing the existing helper graph to share the
 * same authenticated fetch boundary.
 */
export function withCompanyOsPrincipal<T>(
  principalToken: string | null | undefined,
  operation: () => T,
  companyId?: string | null,
): T {
  const token = principalToken?.trim();
  const boundCompanyId = normalizeCompanyId(companyId);
  return principalSession.run(token && boundCompanyId ? { token, companyId: boundCompanyId } : null, operation);
}

/**
 * Server-only fetch wrapper. It adds credentials only for the exact configured
 * Company OS origin and path, so model/provider requests can safely pass
 * through without receiving the Rust bearer or principal token.
 */
export function companyOsServerFetch(
  input: RequestInfo | URL,
  init: RequestInit = {},
): Promise<Response> {
  if (!isCompanyOsRequest(input)) return globalThis.fetch(input, init);

  const headers = new Headers(input instanceof Request ? input.headers : undefined);
  new Headers(init.headers).forEach((value, key) => headers.set(key, value));
  headers.delete("authorization");
  headers.delete("cookie");
  headers.delete("x-hsm-principal-token");

  const bearer = (
    process.env.HSM_COMPANY_API_BEARER_TOKEN ?? process.env.HSM_COMPANY_API_TOKEN ?? ""
  ).trim();
  if (bearer) headers.set("authorization", `Bearer ${bearer}`);

  const session = principalSession.getStore();
  const companyId = targetCompanyId(input);
  const boundCompanyRequest = !!companyId && !!session && session.companyId === companyId;
  const taskScopedRequest = !companyId && isTaskScopedCompanyRequest(input);
  if (session && (boundCompanyRequest || taskScopedRequest)) {
    headers.set("x-hsm-principal-token", session.token);
  }
  if (!headers.has("x-correlation-id")) {
    headers.set("x-correlation-id", correlationScope.getStore() ?? crypto.randomUUID());
  }

  return globalThis.fetch(input, { ...init, headers });
}
