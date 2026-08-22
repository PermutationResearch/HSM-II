/**
 * Operator token authentication for Company OS console routes.
 *
 * Threat model: this is a self-hosted internal tool. A single shared secret
 * (`OPERATOR_SECRET` env var) is sufficient — it is set by the operator on the
 * Next.js server and never shipped to the client.
 *
 * Token delivery: the browser must supply the secret as EITHER:
 *   • Authorization: Bearer <secret>   (preferred — XHR/fetch header)
 *   • Cookie: op_token=<secret>        (fallback — for pages that cannot set
 *                                       arbitrary request headers; set the
 *                                       cookie as HttpOnly + Secure to prevent
 *                                       XSS exfiltration)
 *
 * Open-mode: if `OPERATOR_SECRET` is not set AND NODE_ENV is not "production"
 * the check always passes so local development works with zero config. In
 * production the check fails closed when the secret is absent.
 *
 * Frontend integration note: the browser-side code must read the token and
 * attach it to every request that hits a protected route. The recommended
 * approach is:
 *   1. On first launch the operator copies their `OPERATOR_SECRET` value into
 *      the browser via a simple login form (which sets `op_token` as an
 *      HttpOnly cookie or stores it in sessionStorage).
 *   2. API helpers in the frontend read the cookie / sessionStorage and add
 *      `Authorization: Bearer <token>` to every fetch that targets a protected
 *      Next.js route.
 * No login flow is implemented here; only the server-side verification guard.
 */

import { timingSafeEqual } from "node:crypto";

let _warnedMissingSecret = false;

/** Constant-time string comparison to prevent timing side-channel attacks. */
function secureCompare(a: string, b: string): boolean {
  if (a.length !== b.length) return false;
  const enc = new TextEncoder();
  return timingSafeEqual(enc.encode(a), enc.encode(b));
}

/** Verify a candidate without exposing the configured server secret. */
export function verifyOperatorCandidate(candidate: string): boolean {
  const secret = (process.env.OPERATOR_SECRET ?? "").trim();
  const normalized = candidate.trim();
  return Boolean(secret && normalized) && secureCompare(normalized, secret);
}

/**
 * Return true when the request carries a valid operator token, or when
 * `OPERATOR_SECRET` is unset outside of production (open/dev mode).
 */
export function verifyOperatorToken(req: Request): boolean {
  const secret = (process.env.OPERATOR_SECRET ?? "").trim();

  if (!secret) {
    if (process.env.NODE_ENV === "production") {
      // Fail closed in production — unset secret is a misconfiguration, not open mode.
      console.error(
        "[auth] OPERATOR_SECRET is not set in production — all operator routes are blocked. " +
          "Set OPERATOR_SECRET=<random-secret> in the server environment.",
      );
      return false;
    }
    if (!_warnedMissingSecret) {
      _warnedMissingSecret = true;
      console.warn(
        "[auth] OPERATOR_SECRET is not set — operator routes are open (dev mode). " +
          "Set OPERATOR_SECRET=<random-secret> in the server environment to enable auth.",
      );
    }
    // Open mode: always pass in non-production.
    return true;
  }

  // 1. Authorization: Bearer <secret>
  const authHeader = req.headers.get("authorization") ?? "";
  if (authHeader.startsWith("Bearer ")) {
    const candidate = authHeader.slice("Bearer ".length).trim();
    return verifyOperatorCandidate(candidate);
  }

  // 2. Cookie: op_token=<secret>
  const cookieHeader = req.headers.get("cookie") ?? "";
  for (const pair of cookieHeader.split(";")) {
    const [name, ...rest] = pair.trim().split("=");
    if (name.trim() === "op_token") {
      const value = rest.join("=").trim();
      if (verifyOperatorCandidate(value)) return true;
    }
  }

  return false;
}

/** Build a standard 401 Response for unauthenticated operator requests. */
export function unauthorizedResponse(contentType: "json" | "ndjson" = "json"): Response {
  if (contentType === "ndjson") {
    return new Response(
      JSON.stringify({ type: "error", message: "Unauthorized: valid operator token required" }) + "\n",
      {
        status: 401,
        headers: { "Content-Type": "application/x-ndjson; charset=utf-8" },
      },
    );
  }
  return new Response(JSON.stringify({ error: "Unauthorized: valid operator token required" }), {
    status: 401,
    headers: { "Content-Type": "application/json" },
  });
}
