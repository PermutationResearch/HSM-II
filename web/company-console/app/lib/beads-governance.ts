/**
 * Governance layer for the Console beads write lane.
 *
 * The beads ledger is authoritative work state, so mutating it follows the
 * same rule as every other mutating Company OS boundary: the acting identity
 * is derived from the authenticated principal session — never from the
 * request payload — and every mutation is preceded by a governance receipt
 * that fails closed (no receipt, no mutation).
 *
 * This module is dependency-free so the contract is unit-testable with
 * `node --test`; the route injects the actual session validation and receipt
 * transport.
 */

import { isRecordValue, isStringValue } from "./json-value";
import type { JsonObject, JsonValue } from "./json-value";

export const PRINCIPAL_COOKIE = "hsm_principal_token";
export const PRINCIPAL_COMPANY_COOKIE = "hsm_principal_company_id";

const COMPANY_ID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const MAX_PRINCIPAL_CHARS = 120;
const MAX_RECEIPT_ARG_CHARS = 200;
const MAX_RECEIPT_ARGS = 24;

/**
 * Identity-shaped payload keys the write lane refuses outright. Actor
 * identity comes from the authenticated session; accepting (or silently
 * ignoring) these keys would let callers believe they influenced the
 * recorded identity.
 */
const FORBIDDEN_IDENTITY_KEYS = ["actor", "principal", "created_by", "acting_as"] as const;

export type PrincipalSessionRef = { token: string; companyId: string };

export type SessionValidation =
  | { ok: true; principal: string }
  | { ok: false; status: number; error: string };

export type SessionValidator = (session: PrincipalSessionRef) => Promise<SessionValidation>;

export type ResolvedPrincipal =
  | { ok: true; principal: string; companyId: string; token: string }
  | { ok: false; status: number; error: string };

export function parseCookieHeader(header: string | null) {
  const entries: Array<[string, string]> = [];
  if (!header) return Object.fromEntries(entries);
  for (const part of header.split(";")) {
    const eq = part.indexOf("=");
    if (eq <= 0) continue;
    const name = part.slice(0, eq).trim();
    const raw = part.slice(eq + 1).trim();
    if (!name) continue;
    try {
      entries.push([name, decodeURIComponent(raw)]);
    } catch {
      entries.push([name, raw]);
    }
  }
  return Object.fromEntries(entries);
}

/** Extract the HttpOnly principal session, or null when absent/malformed. */
export function principalSessionFromCookies(cookieHeader: string | null): PrincipalSessionRef | null {
  const cookies = parseCookieHeader(cookieHeader);
  const token = (cookies[PRINCIPAL_COOKIE] ?? "").trim();
  const companyId = (cookies[PRINCIPAL_COMPANY_COOKIE] ?? "").trim().toLowerCase();
  if (!token || token.length > 512 || !COMPANY_ID_RE.test(companyId)) return null;
  return { token, companyId };
}

/**
 * Reject payload-supplied identities. Returns the offending key when the
 * payload attempts to claim an actor, or null when the payload is clean.
 */
export function forbiddenIdentityKey(payload: JsonObject): string | null {
  for (const key of FORBIDDEN_IDENTITY_KEYS) {
    if (key in payload) return key;
  }
  return null;
}

/**
 * Resolve the acting principal for a beads mutation, failing closed:
 * no session cookie → 401; upstream rejection → upstream status; upstream
 * unreachable → 503. The returned principal is the identity Company OS
 * authenticated — never anything the caller typed.
 */
export async function resolveBeadsPrincipal(
  cookieHeader: string | null,
  validate: SessionValidator,
): Promise<ResolvedPrincipal> {
  const session = principalSessionFromCookies(cookieHeader);
  return resolveBeadsPrincipalSession(session, validate);
}

/** Resolve a session already authenticated by the server-side company broker. */
export async function resolveBeadsPrincipalSession(
  session: PrincipalSessionRef | null,
  validate: SessionValidator,
): Promise<ResolvedPrincipal> {
  if (!session) {
    return {
      ok: false,
      status: 401,
      error: "beads mutations require an active Company OS principal session",
    };
  }
  let validation: SessionValidation;
  try {
    validation = await validate(session);
  } catch (error) {
    return {
      ok: false,
      status: 503,
      error: `principal session validation unavailable: ${error instanceof Error ? error.message : String(error)}`,
    };
  }
  if (!validation.ok) {
    return { ok: false, status: validation.status, error: validation.error };
  }
  const principal = validation.principal.trim();
  if (!principal || principal.length > MAX_PRINCIPAL_CHARS) {
    return { ok: false, status: 502, error: "Company OS returned an invalid principal identity" };
  }
  return { ok: true, principal, companyId: session.companyId, token: session.token };
}

export type GateResult = { gate?: JsonValue; passed?: JsonValue };

/**
 * Latest-verdict-per-gate over a `br gate list --robot` results array
 * (chronological append order: the last report for a gate wins). Returns the
 * gate names whose latest verdict is a failure — a non-empty result blocks
 * close through the governed lane unless the caller explicitly forces.
 */
export function failingGateNames(results: JsonValue | null | undefined): string[] {
  if (!Array.isArray(results)) return [];
  const latest = new Map<string, boolean>();
  for (const entry of results.filter(isRecordValue)) {
    const gate = isStringValue(entry.gate) ? entry.gate.trim() : "";
    if (!gate) continue;
    latest.set(gate, entry.passed === true);
  }
  return [...latest.entries()].filter(([, passed]) => !passed).map(([gate]) => gate);
}

export type BeadsMutationReceipt = {
  actor: string;
  action: string;
  subject_type: string;
  subject_id: string;
  payload: {
    schema: string;
    beads_action: string;
    command: string;
    args: string[];
    args_truncated: boolean;
  };
};

/**
 * Receipt posted to the Company OS governance ledger BEFORE the `br`
 * mutation runs. It records which authenticated principal authorized which
 * ledger mutation through the governed lane; the resulting bead state lives
 * in the beads ledger itself. Args are bounded — the Rust side additionally
 * redacts secret-shaped content.
 */
export function beadsMutationReceipt(
  principal: string,
  beadsAction: string,
  command: string,
  args: string[],
  beadId: string | null,
): BeadsMutationReceipt {
  const bounded = args.slice(0, MAX_RECEIPT_ARGS).map((arg) =>
    arg.length > MAX_RECEIPT_ARG_CHARS ? `${arg.slice(0, MAX_RECEIPT_ARG_CHARS)}…` : arg,
  );
  return {
    actor: principal,
    action: "beads_console_mutation",
    subject_type: "bead",
    subject_id: beadId ?? beadsAction,
    payload: {
      schema: "company_os.beads_console_mutation.v1",
      beads_action: beadsAction,
      command,
      args: bounded,
      args_truncated: bounded.length < args.length || bounded.some((arg, i) => arg !== args[i]),
    },
  };
}
