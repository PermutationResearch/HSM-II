/**
 * Replay protection for AgentChat turns: an identical request from the same
 * bound principal within the derived-key window, or any request reusing an
 * explicit Idempotency-Key, must not start a second billed turn.
 *
 * Run: node --disable-warning=ExperimentalWarning --experimental-strip-types \
 *        --import ./scripts/register-tsconfig-paths.mjs --test scripts/agent-chat-turn-idempotency.test.mjs
 */
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import test from "node:test";

import {
  DERIVED_TTL_MS,
  EXPLICIT_TTL_MS,
  claimTurn,
  deriveTurnKey,
  explicitIdempotencyKey,
  releaseTurn,
  resetTurnClaimsForTests,
} from "../app/lib/agent-chat-turn-idempotency.ts";

const COMPANY_A = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const identity = (overrides = {}) => ({
  principal: "hsmp_principal-a",
  companyId: COMPANY_A,
  taskId: "task-1",
  persona: "Nova",
  lastOperatorText: "summarise the pipeline",
  ...overrides,
});

test("an identical message from the same principal is a duplicate inside the derived window and not after it", async () => {
  resetTurnClaimsForTests();
  const now = 1_000_000;
  const first = await claimTurn({
    explicitKey: null,
    identity: identity(),
    now,
    claimShared: null,
  });
  const replay = await claimTurn({
    explicitKey: null,
    identity: identity(),
    now: now + 500,
    claimShared: null,
  });
  const later = await claimTurn({
    explicitKey: null,
    identity: identity(),
    now: now + DERIVED_TTL_MS + 1,
    claimShared: null,
  });
  assert.equal(first.duplicate, false);
  assert.equal(first.source, "derived");
  assert.equal(replay.duplicate, true, "a double send within the window is refused");
  assert.equal(later.duplicate, false, "a deliberate repeat after the window still runs");
});

test("derived keys separate principals, tasks, personas, and message text", () => {
  const base = deriveTurnKey(identity());
  assert.notEqual(base, deriveTurnKey(identity({ principal: "hsmp_principal-b" })));
  assert.notEqual(base, deriveTurnKey(identity({ taskId: "task-2" })));
  assert.notEqual(base, deriveTurnKey(identity({ persona: "Atlas" })));
  assert.notEqual(
    base,
    deriveTurnKey(identity({ lastOperatorText: "summarise the pipeline again" })),
  );
  assert.equal(
    base,
    deriveTurnKey(identity({ lastOperatorText: "  summarise the pipeline  " })),
    "whitespace does not defeat the key",
  );
  assert.doesNotMatch(base, /hsmp_principal-a/, "the raw credential never appears in a key");
});

test("an explicit Idempotency-Key is honoured for the long window and scoped to the principal", async () => {
  resetTurnClaimsForTests();
  const now = 2_000_000;
  const key = randomUUID();
  const first = await claimTurn({ explicitKey: key, identity: identity(), now, claimShared: null });
  const replay = await claimTurn({
    explicitKey: key,
    identity: identity({ lastOperatorText: "different text" }),
    now: now + DERIVED_TTL_MS * 5,
    claimShared: null,
  });
  const otherPrincipal = await claimTurn({
    explicitKey: key,
    identity: identity({ principal: "hsmp_principal-b" }),
    now,
    claimShared: null,
  });
  const expired = await claimTurn({
    explicitKey: key,
    identity: identity(),
    now: now + EXPLICIT_TTL_MS + 1,
    claimShared: null,
  });
  assert.equal(first.source, "explicit");
  assert.equal(replay.duplicate, true, "the explicit key wins even when the text differs");
  assert.equal(otherPrincipal.duplicate, false, "another principal cannot collide on the same key");
  assert.equal(expired.duplicate, false);
  assert.equal(
    explicitIdempotencyKey("  hdr-key ", "body-key"),
    "hdr-key",
    "the header wins over the body",
  );
  assert.equal(explicitIdempotencyKey(null, "body-key"), "body-key");
  assert.equal(explicitIdempotencyKey(null, undefined), null);
  assert.equal(
    explicitIdempotencyKey("x".repeat(201), undefined),
    null,
    "oversized keys are ignored",
  );
});

test("an acknowledged shared claim still blocks replay during an outage", async (t) => {
  const params = { explicitKey: randomUUID(), identity: identity() };
  const claim = await claimTurn({ ...params, claimShared: async () => true });
  t.after(() => releaseTurn(claim.key));
  assert.doesNotMatch(claim.key, /hsmp_principal-a/);
  const replay = await claimTurn({
    ...params,
    claimShared: async () => {
      throw new Error("offline");
    },
  });
  assert.equal(replay.duplicate, true);
});

test("a shared store decides when present and a failing store never blocks the turn", async () => {
  resetTurnClaimsForTests();
  const seen = [];
  const shared = async (key, ttlMs) => {
    seen.push({ key, ttlMs });
    return seen.length === 1;
  };
  const first = await claimTurn({ explicitKey: null, identity: identity(), claimShared: shared });
  const second = await claimTurn({ explicitKey: null, identity: identity(), claimShared: shared });
  assert.equal(first.duplicate, false);
  assert.equal(second.duplicate, true, "the shared store's answer is authoritative");
  assert.equal(seen[0].ttlMs, DERIVED_TTL_MS);

  resetTurnClaimsForTests();
  const broken = async () => {
    throw new Error("redis down");
  };
  const fallback = await claimTurn({
    explicitKey: null,
    identity: identity(),
    claimShared: broken,
  });
  assert.equal(fallback.duplicate, false, "a store failure falls back to the local claim");
  const fallbackReplay = await claimTurn({
    explicitKey: null,
    identity: identity(),
    claimShared: broken,
  });
  assert.equal(fallbackReplay.duplicate, true, "the local claim still protects the replay");
  releaseTurn(fallbackReplay.key);
  const released = await claimTurn({
    explicitKey: null,
    identity: identity(),
    claimShared: broken,
  });
  assert.equal(released.duplicate, false, "a released claim can be retried at once");
});

test("a local claim remains a duplicate when the shared store recovers", async (t) => {
  const params = { explicitKey: randomUUID(), identity: identity() };
  const first = await claimTurn({
    ...params,
    claimShared: async () => {
      throw new Error("offline");
    },
  });
  t.after(() => releaseTurn(first.key));
  assert.equal(first.duplicate, false);
  const replay = await claimTurn({ ...params, claimShared: async () => true });
  assert.equal(replay.duplicate, true);
});

test("both chat routes claim before running the turn and answer 409 chat_turn_duplicate", async () => {
  const { readFileSync } = await import("node:fs");
  for (const file of [
    "app/api/agent-chat-reply/route.ts",
    "app/api/agent-chat-reply/stream/route.ts",
  ]) {
    const source = readFileSync(new URL(`../${file}`, import.meta.url), "utf8");
    const claimAt = source.indexOf("await claimTurn(");
    const turnAt = source.indexOf("runAgentChatTurn(");
    assert.ok(claimAt > 0, `${file} must claim an idempotency key`);
    assert.ok(turnAt > claimAt, `${file} must claim before it runs the turn`);
    assert.match(
      source,
      /chat_turn_duplicate/,
      `${file} must refuse duplicates with a stable code`,
    );
    assert.match(source, /status: 409/, `${file} must answer 409 to a duplicate`);
  }
});
