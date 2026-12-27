/**
 * Idempotency for AgentChat turns.
 *
 * A turn is billed model work, so a replayed request (double-click, Enter
 * twice, client retry after a timeout, proxy replay) must not become a second
 * turn. Two keys cover the two cases:
 *
 *  - An explicit key from the client (`Idempotency-Key` header or
 *    `idempotency_key` in the body) is honoured for `EXPLICIT_TTL_MS`.
 *  - When the client sends none, a derived key is computed from the bound
 *    principal, task, persona, and the last operator text, and honoured for
 *    `DERIVED_TTL_MS`. That is long enough to absorb accidental double sends
 *    and short enough that a deliberate repeat of the same message still runs.
 *
 * The store is in-process by default. When Upstash Redis is configured
 * (UPSTASH_REDIS_REST_URL/TOKEN) the claim is `SET NX PX`, so replicas share
 * it. A store failure is treated as "not a duplicate": idempotency protects
 * spend, it must never take the product down.
 */

import { createHash } from "node:crypto";
import { EXPLICIT_TTL_MS } from "./agent-chat-turn-contract";

export { EXPLICIT_TTL_MS };
export const DERIVED_TTL_MS = 10_000;
const MAX_LOCAL_CLAIMS = 4096;

type Claim = { expiresAt: number };
const localClaims = new Map<string, Claim>();

export type TurnIdentity = {
  principal: string;
  companyId: string;
  taskId: string;
  persona: string;
  lastOperatorText: string;
};

export type IdempotencyClaim = { key: string; source: "explicit" | "derived"; duplicate: boolean };

export function explicitIdempotencyKey(
  headerValue: string | null,
  bodyValue: string | undefined,
): string | null {
  const raw = (headerValue ?? bodyValue ?? "").trim();
  if (!raw) return null;
  if (raw.length > 200) return null;
  return raw;
}

function explicitClaimKey(principal: string, companyId: string, key: string) {
  const digest = createHash("sha256")
    .update(JSON.stringify([principal, companyId, key]))
    .digest("hex");
  return `explicit:${digest}`;
}

export async function hasTurnClaim(principal: string, companyId: string, explicit: string) {
  const key = explicitClaimKey(principal, companyId, explicit);
  if (hasLocal(key, Date.now())) return true;
  const store = sharedStore();
  if (!store) return false;
  const result = await store(["GET", `agent-chat-turn:${key}`]);
  if (result !== null && result !== "1") throw new Error("Invalid turn lookup");
  return result === "1";
}

const SEPARATOR = "|";

export function deriveTurnKey(identity: TurnIdentity): string {
  const digest = createHash("sha256")
    .update(identity.principal)
    .update(SEPARATOR)
    .update(identity.companyId)
    .update(SEPARATOR)
    .update(identity.taskId)
    .update(SEPARATOR)
    .update(identity.persona)
    .update(SEPARATOR)
    .update(identity.lastOperatorText.trim())
    .digest("hex");
  return `derived:${digest.slice(0, 40)}`;
}

/**
 * Claim a key. Returns `duplicate: true` when the same key was claimed within
 * its TTL. `now` and `claimShared` are injectable for tests.
 */
export async function claimTurn(params: {
  explicitKey: string | null;
  identity: TurnIdentity;
  now?: number;
  claimShared?: ((key: string, ttlMs: number) => Promise<boolean>) | null;
}): Promise<IdempotencyClaim> {
  const now = params.now ?? Date.now();
  const source: IdempotencyClaim["source"] = params.explicitKey ? "explicit" : "derived";
  const key = params.explicitKey
    ? explicitClaimKey(params.identity.principal, params.identity.companyId, params.explicitKey)
    : deriveTurnKey(params.identity);
  const ttlMs = source === "explicit" ? EXPLICIT_TTL_MS : DERIVED_TTL_MS;

  if (hasLocal(key, now)) return { key, source, duplicate: true };
  const shared = params.claimShared === undefined ? defaultSharedClaim() : params.claimShared;
  if (shared) {
    try {
      const claimed = await shared(key, ttlMs);
      if (!claimed) return { key, source, duplicate: true };
      // Remember a successful shared admission through a subsequent outage.
      return { key, source, duplicate: !claimLocal(key, ttlMs, now) };
    } catch {
      // Fall through to the local store; never fail the turn on the store.
    }
  }
  return { key, source, duplicate: !claimLocal(key, ttlMs, now) };
}

/** Release a claim so a turn that failed before doing any work can be retried at once. */
export function releaseTurn(key: string): void {
  localClaims.delete(key);
}

function hasLocal(key: string, now: number): boolean {
  return (localClaims.get(key)?.expiresAt ?? 0) > now;
}

function claimLocal(key: string, ttlMs: number, now: number): boolean {
  if (hasLocal(key, now)) return false;
  sweep(now);
  localClaims.set(key, { expiresAt: now + ttlMs });
  return true;
}

function sweep(now: number): void {
  if (localClaims.size < MAX_LOCAL_CLAIMS) return;
  for (const [key, claim] of localClaims) {
    if (claim.expiresAt <= now) localClaims.delete(key);
  }
  while (localClaims.size >= MAX_LOCAL_CLAIMS) {
    const oldest = localClaims.keys().next().value;
    if (oldest === undefined) break;
    localClaims.delete(oldest);
  }
}

function defaultSharedClaim(): ((key: string, ttlMs: number) => Promise<boolean>) | null {
  const store = sharedStore();
  if (!store) return null;
  return async (key, ttlMs) => {
    const result = await store(["SET", `agent-chat-turn:${key}`, "1", "NX", "PX", ttlMs]);
    if (result !== null && result !== "OK") throw new Error("Invalid turn claim");
    return result === "OK";
  };
}

function sharedStore() {
  const base = (process.env.UPSTASH_REDIS_REST_URL ?? "").trim().replace(/\/+$/, "");
  const token = (process.env.UPSTASH_REDIS_REST_TOKEN ?? "").trim();
  if (!base || !token) return null;
  return async (command: (string | number)[]): Promise<string | null> => {
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), 1500);
    try {
      const res = await fetch(base, {
        method: "POST",
        headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json" },
        body: JSON.stringify(command),
        signal: controller.signal,
      });
      if (!res.ok) throw new Error(`idempotency store ${res.status}`);
      const payload: { result?: string | null } = await res.json();
      if (payload.result === undefined || "error" in payload)
        throw new Error("Invalid store reply");
      return payload.result;
    } finally {
      clearTimeout(timer);
    }
  };
}

/** Test-only: forget every local claim. */
export function resetTurnClaimsForTests(): void {
  localClaims.clear();
}
