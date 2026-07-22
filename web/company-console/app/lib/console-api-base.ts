/**
 * Base URL for `hsm_console` (no trailing slash, no `/api/company` suffix).
 *
 * Browser Company OS traffic always uses the same-origin App Route proxy.
 * The proxy owns the Rust transport bearer and injects the HttpOnly principal
 * session, neither of which may be exposed to browser JavaScript. Configure
 * the Rust origin server-side with `HSM_CONSOLE_URL`.
 */
export function getConsoleApiBase(): string {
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
