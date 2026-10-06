/** Shared proxy boundary. Implementations are exercised by security regression tests. */
import { isRecordValue, isStringValue, type JsonValue } from "@/app/lib/json-value";

export function sanitizeProxyRequestHeaders(input: Headers): Headers {
  const headers = new Headers(input);
  headers.delete("authorization");
  headers.delete("cookie");
  headers.delete("x-hsm-principal-token");
  return headers;
}

export function sanitizeProxyResponseHeaders(input: Headers): Headers {
  const headers = new Headers(input);
  headers.delete("set-cookie");
  headers.delete("transfer-encoding");
  return headers;
}

const COMPANY_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

export function normalizeCompanyId(value: string | null | undefined): string | null {
  const trimmed = value?.trim() ?? "";
  return COMPANY_ID.test(trimmed) ? trimmed.toLowerCase() : null;
}

/** Email sessions see only the workspace reads the human Console needs at entry. */
export function humanSessionProxyReadAllowed(
  method: string,
  segments: string[],
  selectedCompanyId: string | null,
): boolean {
  if (method !== "GET" && method !== "HEAD") return false;
  if (segments.length === 1 && segments[0] === "health") return true;
  if (segments.length !== 3 || segments[0] !== "companies") return false;
  const selected = normalizeCompanyId(selectedCompanyId);
  return selected !== null
    && normalizeCompanyId(segments[1]) === selected
    && new Set(["agents", "setup-readiness", "tasks"]).has(segments[2]);
}

export function upstreamSharesOrigin(upstream: string, requestOrigin: string): boolean {
  try {
    return new URL(upstream).origin === new URL(requestOrigin).origin;
  } catch {
    return true;
  }
}

export async function resolveProxyPrincipalCompany(
  pathSegments: string[],
  boundCompanyId: string | null | undefined,
  resolveTaskCompany: (taskId: string) => Promise<string | null>,
): Promise<string | null> {
  const bound = normalizeCompanyId(boundCompanyId);
  if (!bound) return null;

  if (pathSegments[0] === "companies") {
    return normalizeCompanyId(pathSegments[1]) === bound ? bound : null;
  }
  if (pathSegments[0] !== "tasks") return null;

  const taskId = normalizeCompanyId(pathSegments[1]);
  if (!taskId) return null;
  const resolved = normalizeCompanyId(await resolveTaskCompany(taskId));
  return resolved === bound ? bound : null;
}

export function parseWorkspaceDeleteBody(
  value: JsonValue | null | undefined,
): { companyId: string; path: string } | null {
  const object = isRecordValue(value) ? value : null;
  if (!object) return null;
  const companyId = normalizeCompanyId(isStringValue(object.companyId) ? object.companyId : null);
  const path = isStringValue(object.path) ? object.path.trim() : "";
  return companyId && path ? { companyId, path } : null;
}

export function buildScopedUpstreamUrl(
  upstream: string,
  prefix: string,
  pathSegments: string[],
  search: string,
): string {
  const base = new URL(upstream);
  const cleanPrefix = `/${prefix.split("/").filter(Boolean).join("/")}`;
  const encodedSegments = pathSegments.map((segment) => {
    let decoded = segment;
    const encodedOctet = /%[0-9a-f]{2}/i;
    for (let depth = 0; depth < 4; depth += 1) {
      if (
        decoded === "." ||
        decoded === ".." ||
        [...decoded].some((character) => {
          const code = character.charCodeAt(0);
          return character === "\\" || character === "/" || code <= 0x1f || code === 0x7f;
        })
      ) {
        throw new Error("unsafe proxy path segment");
      }
      // Next catch-all params are already decoded, so a literal percent sign
      // (for example "100%") is safe and must not be treated as malformed
      // URI syntax. Re-decode only when an actual encoded octet remains.
      if (!encodedOctet.test(decoded)) break;
      try {
        const next = decodeURIComponent(decoded);
        if (next === decoded) break;
        decoded = next;
      } catch {
        throw new Error("unsafe proxy path encoding");
      }
    }
    if (encodedOctet.test(decoded)) throw new Error("unsafe proxy path encoding depth");
    return encodeURIComponent(segment);
  });
  const path = encodedSegments.length ? `${cleanPrefix}/${encodedSegments.join("/")}` : cleanPrefix;
  const url = new URL(path, base);
  if (url.origin !== base.origin || (url.pathname !== cleanPrefix && !url.pathname.startsWith(`${cleanPrefix}/`))) {
    throw new Error("unsafe proxy path destination");
  }
  url.search = search;
  return url.toString();
}
