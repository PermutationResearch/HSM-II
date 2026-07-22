/** Shared proxy boundary. Implementations are exercised by security regression tests. */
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
  value: unknown,
): { companyId: string; path: string } | null {
  if (!value || typeof value !== "object" || Array.isArray(value)) return null;
  const record = value as Record<string, unknown>;
  const companyId = normalizeCompanyId(
    typeof record.companyId === "string" ? record.companyId : null,
  );
  const path = typeof record.path === "string" ? record.path.trim() : "";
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
        /[\\/\u0000-\u001f\u007f]/.test(decoded)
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
