/**
 * Base URL for `hsm_console` (no trailing slash, no `/api/company` suffix).
 *
 * - **Default (unset / empty):** `""` → browser uses same origin; App Route handlers proxy
 *   `/api/company/*` to `HSM_CONSOLE_URL` (default `http://127.0.0.1:3847`).
 * - **Override:** set `NEXT_PUBLIC_API_BASE` to the API **origin** only, e.g. `http://127.0.0.1:3847`.
 *   If the value ends with `/api/company`, that suffix is stripped so callers can keep using
 *   `${apiBase}/api/company/...` without doubling the path (which would 404).
 *   A trailing `/api` alone is also stripped (avoids `/api/api/company/...` when joining paths).
 */
export function getConsoleApiBase(): string {
  const raw = process.env.NEXT_PUBLIC_API_BASE;
  let v = (typeof raw === "string" ? raw : "").trim().replace(/\/+$/, "");
  const suffixCompany = "/api/company";
  if (v.endsWith(suffixCompany)) {
    v = v.slice(0, -suffixCompany.length).replace(/\/+$/, "");
  }
  // Common mistake: origin + `/api` then `${base}/api/company/...` → `/api/api/company/...` (404).
  if (v.endsWith("/api")) {
    v = v.slice(0, -4).replace(/\/+$/, "");
  }
  if (v.length > 0) return v;
  return "";
}

/**
 * POST target for operator NDJSON chat (`/api/agent-chat-reply/stream`).
 * Implemented only on the **Next.js** company-console server — not on `hsm_console`.
 *
 * - Default: same document origin as the page (works with `next dev`, standalone, desktop UI port).
 * - Override when the UI is opened from an origin that does not serve Next (rare): set
 *   `NEXT_PUBLIC_AGENT_CHAT_STREAM_URL` to the full stream URL, e.g. `http://127.0.0.1:3050/api/agent-chat-reply/stream`.
 */
/** Next.js origin (agent-chat stream lives here, not on hsm_console). */
export function resolveCompanyConsoleOrigin(): string {
  const explicit = (process.env.NEXT_PUBLIC_COMPANY_CONSOLE_ORIGIN ?? "").trim().replace(/\/+$/, "");
  if (explicit) return explicit;
  if (typeof window !== "undefined") {
    const pageOrigin = window.location.origin;
    const apiBase = getConsoleApiBase();
    if (!apiBase || apiBase.replace(/\/+$/, "") === pageOrigin) return pageOrigin;
    const port = (process.env.NEXT_PUBLIC_HSM_COMPANY_CONSOLE_PORT ?? "3050").trim() || "3050";
    const { protocol, hostname } = window.location;
    return `${protocol}//${hostname}:${port}`;
  }
  const port = (process.env.NEXT_PUBLIC_HSM_COMPANY_CONSOLE_PORT ?? "3050").trim() || "3050";
  return `http://127.0.0.1:${port}`;
}

export function getCompanyConsoleAppUrl(path: string): string {
  const p = path.startsWith("/") ? path : `/${path}`;
  return `${resolveCompanyConsoleOrigin().replace(/\/+$/, "")}${p}`;
}

export function getAgentChatReplyStreamUrl(): string {
  const raw = process.env.NEXT_PUBLIC_AGENT_CHAT_STREAM_URL;
  const o = (typeof raw === "string" ? raw : "").trim();
  if (o) return o;
  return getCompanyConsoleAppUrl("/api/agent-chat-reply/stream");
}
