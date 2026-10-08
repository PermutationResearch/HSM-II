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
 * Open-mode is an explicit opt-in: when `OPERATOR_SECRET` is not set the check
 * fails closed unless `HSM_OPERATOR_AUTH_OPEN=1` is also set AND NODE_ENV is
 * not "production". Production never opens, whatever the opt-in says. The
 * active mode (open / closed / secret) is logged once per process so an
 * unexpected 401 storm can be traced to configuration.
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

type OperatorAuthMode = "secret" | "open" | "closed";

let _loggedAuthMode: OperatorAuthMode | null = null;

/**
 * Open mode requires an explicit opt-in outside production. Production is
 * never open: an unset secret there is a misconfiguration, not a convenience.
 */
export function operatorAuthOpenModeEnabled(): boolean {
  return (
    process.env.NODE_ENV !== "production" &&
    (process.env.HSM_OPERATOR_AUTH_OPEN ?? "").trim() === "1"
  );
}

function logOperatorAuthModeOnce(mode: OperatorAuthMode): void {
  if (_loggedAuthMode === mode) return;
  _loggedAuthMode = mode;
  if (mode === "open") {
    console.warn(
      "[auth] operator auth mode: OPEN — OPERATOR_SECRET is unset and HSM_OPERATOR_AUTH_OPEN=1; " +
        "every operator route accepts every request. Local development only.",
    );
  } else if (mode === "closed") {
    console.error(
      "[auth] operator auth mode: CLOSED — OPERATOR_SECRET is not set, so all operator routes are refused. " +
        "Set OPERATOR_SECRET=<random-secret>, or for local development only set HSM_OPERATOR_AUTH_OPEN=1.",
    );
  }
}

/** Constant-time string comparison to prevent timing side-channel attacks. */
function secureCompare(a: string, b: string): boolean {
  const enc = new TextEncoder();
  const left = enc.encode(a);
  const right = enc.encode(b);
  if (left.byteLength !== right.byteLength) return false;
  return timingSafeEqual(left, right);
}

/** Verify a candidate without exposing the configured server secret. */
export function verifyOperatorCandidate(candidate: string): boolean {
  const secret = (process.env.OPERATOR_SECRET ?? "").trim();
  const normalized = candidate.trim();
  return Boolean(secret && normalized) && secureCompare(normalized, secret);
}

/**
 * Return true when the request carries a valid operator token, or when
 * `OPERATOR_SECRET` is unset and open mode was explicitly opted into
 * (`HSM_OPERATOR_AUTH_OPEN=1` outside production). Otherwise fail closed.
 */
export function verifyOperatorToken(req: Request): boolean {
  const secret = (process.env.OPERATOR_SECRET ?? "").trim();

  if (!secret) {
    if (operatorAuthOpenModeEnabled()) {
      logOperatorAuthModeOnce("open");
      return true;
    }
    logOperatorAuthModeOnce("closed");
    return false;
  }
  logOperatorAuthModeOnce("secret");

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
