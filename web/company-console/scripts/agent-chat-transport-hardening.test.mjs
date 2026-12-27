/**
 * Transport hardening for the AgentChat routes:
 *  - the chat limiter is always on, keyed per principal, and tunable via
 *    HSM_CHAT_RATE_LIMIT_COUNT / HSM_CHAT_RATE_LIMIT_WINDOW_MS;
 *  - operator auth fails closed unless open mode is explicitly opted into;
 *  - a chat turn refuses (403 chat_principal_unbound) before any upstream call
 *    when the principal session is missing or bound to another company.
 *
 * Run: node --disable-warning=ExperimentalWarning --experimental-strip-types \
 *        --import ./scripts/register-tsconfig-paths.mjs --test scripts/agent-chat-transport-hardening.test.mjs
 */
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import test from "node:test";

import { verifyOperatorToken } from "../app/lib/auth.ts";
import {
  bindChatPrincipal,
  chatRateLimitFromRequest,
  rateLimitPrincipalId,
} from "../app/lib/strict-security.ts";

const COMPANY_A = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const COMPANY_B = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
const OPERATOR_SECRET = "transport-hardening-test-secret";
const ENV_KEYS = [
  "HSM_STRICT_SECURITY_MODE",
  "HSM_STRICT_RATE_LIMIT_COUNT",
  "HSM_STRICT_RATE_LIMIT_WINDOW_MS",
  "HSM_CHAT_RATE_LIMIT_COUNT",
  "HSM_CHAT_RATE_LIMIT_WINDOW_MS",
  "HSM_CHAT_RATE_LIMIT_DISABLED",
  "UPSTASH_REDIS_REST_URL",
  "UPSTASH_REDIS_REST_TOKEN",
  "HSM_TRUST_PROXY",
  "OPERATOR_SECRET",
  "HSM_OPERATOR_AUTH_OPEN",
  "NODE_ENV",
];

/** Apply env overrides for one test; `undefined` deletes the key. Restores afterwards. */
async function withEnv(overrides, run) {
  const previous = new Map(ENV_KEYS.map((key) => [key, process.env[key]]));
  for (const key of ENV_KEYS) delete process.env[key];
  for (const [key, value] of Object.entries(overrides)) {
    if (value !== undefined) process.env[key] = value;
  }
  try {
    return await run();
  } finally {
    for (const [key, value] of previous) {
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
  }
}

/** Replace global fetch with one that fails the test if any upstream call is attempted. */
async function withUpstreamForbidden(run) {
  const previousFetch = globalThis.fetch;
  const calls = [];
  globalThis.fetch = async (input) => {
    const url = String(input instanceof Request ? input.url : input);
    calls.push(url);
    throw new Error(`upstream fetch must not happen: ${url}`);
  };
  try {
    return await run(calls);
  } finally {
    globalThis.fetch = previousFetch;
  }
}

function chatRequest(path, body, extraHeaders = {}) {
  return new Request(`http://console.test${path}`, {
    method: "POST",
    headers: {
      "content-type": "application/json",
      authorization: `Bearer ${OPERATOR_SECRET}`,
      ...extraHeaders,
    },
    body: JSON.stringify(body),
  });
}

function turnBody(companyId) {
  return { companyId, taskId: "task-1", persona: "operator", notes: [] };
}

test("chat limiter is always on, per principal, and honours HSM_CHAT_RATE_LIMIT_COUNT", async () => {
  await withEnv(
    { HSM_STRICT_RATE_LIMIT_COUNT: "100", HSM_CHAT_RATE_LIMIT_COUNT: "3" },
    async () => {
      const scope = `agent-chat-test-${randomUUID()}`;
      const req = new Request("http://console.test/api/agent-chat-reply", { method: "POST" });
      const principalA = { companyId: COMPANY_A, token: "hsmp_principal-a-credential" };
      const principalB = { companyId: COMPANY_A, token: "hsmp_principal-b-credential" };

      const outcomes = [];
      for (let i = 0; i < 4; i += 1) {
        outcomes.push(await chatRateLimitFromRequest(req, scope, principalA));
      }
      assert.deepEqual(
        outcomes.map((r) => r.ok),
        [true, true, true, false],
        "4th call in the window must be refused",
      );
      assert.ok(outcomes[3].retryAfterMs > 0, "a refusal must tell the caller when to retry");

      const other = await chatRateLimitFromRequest(req, scope, principalB);
      assert.equal(other.ok, true, "a different principal in the same window has its own bucket");
    },
  );
});

test("chat limiter falls back to the strict values and never leaks the raw token into the key", async () => {
  await withEnv({ HSM_STRICT_RATE_LIMIT_COUNT: "2" }, async () => {
    const scope = `agent-chat-test-${randomUUID()}`;
    const req = new Request("http://console.test/api/agent-chat-reply", { method: "POST" });
    const principal = { companyId: COMPANY_A, token: "hsmp_secret-credential-value" };
    const results = [];
    for (let i = 0; i < 3; i += 1)
      results.push((await chatRateLimitFromRequest(req, scope, principal)).ok);
    assert.deepEqual(
      results,
      [true, true, false],
      "without a chat override the strict count applies",
    );
  });

  const id = rateLimitPrincipalId({ companyId: COMPANY_A, token: "hsmp_secret-credential-value" });
  assert.ok(id, "a bound principal always has a bucket identity");
  assert.doesNotMatch(
    id,
    /secret-credential-value/,
    "the raw credential must never be part of a limiter key",
  );
  assert.equal(rateLimitPrincipalId(null), null);
  assert.equal(rateLimitPrincipalId({ companyId: COMPANY_A, token: "  " }), null);
});

test("turn lookup is read-only, principal bound and distinguishes a missing claim", async (t) => {
  await withEnv({ NODE_ENV: "test", OPERATOR_SECRET }, async () => {
    const { GET } = await import("../app/api/agent-chat-reply/stream/route.ts");
    const { claimTurn, releaseTurn } = await import("../app/lib/agent-chat-turn-idempotency.ts");
    const key = randomUUID();
    const lookup = (principal, company = COMPANY_A) =>
      GET(
        new Request(`http://console.test/api/agent-chat-reply/stream?companyId=${company}`, {
          headers: {
            authorization: `Bearer ${OPERATOR_SECRET}`,
            cookie: `hsm_principal_token=${principal}; hsm_principal_company_id=${COMPANY_A}`,
            "Idempotency-Key": key,
          },
        }),
      );
    assert.equal((await lookup("fixture", COMPANY_B)).status, 403);
    assert.deepEqual(await (await lookup("fixture")).json(), { claimed: false });
    const claim = await claimTurn({
      explicitKey: key,
      identity: {
        principal: "fixture",
        companyId: COMPANY_A,
        taskId: "task-1",
        persona: "operator",
        lastOperatorText: "Hello",
      },
    });
    t.after(() => releaseTurn(claim.key));
    assert.equal(claim.duplicate, false);
    assert.deepEqual(await (await lookup("fixture")).json(), { claimed: true });
    assert.deepEqual(await (await lookup("other")).json(), { claimed: false });
  });
});

test("operator auth fails closed unless open mode is explicitly opted into outside production", async () => {
  const req = new Request("http://console.test/api/agent-chat-reply", { method: "POST" });

  await withEnv({ NODE_ENV: "test" }, () => {
    assert.equal(verifyOperatorToken(req), false, "no secret and no opt-in must refuse");
  });
  await withEnv({ NODE_ENV: "test", HSM_OPERATOR_AUTH_OPEN: "1" }, () => {
    assert.equal(
      verifyOperatorToken(req),
      true,
      "explicit opt-in outside production opens the routes",
    );
  });
  await withEnv({ NODE_ENV: "production", HSM_OPERATOR_AUTH_OPEN: "1" }, () => {
    assert.equal(verifyOperatorToken(req), false, "production never opens, even with the opt-in");
  });
  await withEnv(
    { NODE_ENV: "test", OPERATOR_SECRET: OPERATOR_SECRET, HSM_OPERATOR_AUTH_OPEN: "1" },
    () => {
      assert.equal(
        verifyOperatorToken(req),
        false,
        "a configured secret still requires a token even with the opt-in",
      );
      assert.equal(verifyOperatorToken(chatRequest("/api/agent-chat-reply", {})), true);
    },
  );
});

test("bindChatPrincipal only accepts a session bound to the requested company", () => {
  const session = { companyId: COMPANY_A, token: "hsmp_credential" };
  assert.equal(bindChatPrincipal(session, COMPANY_A).ok, true);
  assert.equal(
    bindChatPrincipal(session, COMPANY_A.toUpperCase()).ok,
    true,
    "company ids compare case-insensitively",
  );
  for (const [candidate, requested, why] of [
    [null, COMPANY_A, "no session"],
    [session, COMPANY_B, "session bound to another company"],
    [{ companyId: COMPANY_A, token: "" }, COMPANY_A, "session without a credential"],
    [session, "", "request without a company"],
  ]) {
    const result = bindChatPrincipal(candidate, requested);
    assert.equal(result.ok, false, why);
    assert.equal(result.status, 403, why);
    assert.equal(result.code, "chat_principal_unbound", why);
    assert.match(result.message, /Select a company and sign in on this device/, why);
  }
});

test(
  "JSON chat route refuses an unbound principal with 403 before any upstream call",
  { timeout: 20_000 },
  async () => {
    await withEnv({ NODE_ENV: "test", OPERATOR_SECRET }, async () => {
      await withUpstreamForbidden(async (calls) => {
        const { POST } = await import("../app/api/agent-chat-reply/route.ts");

        const noSession = await POST(chatRequest("/api/agent-chat-reply", turnBody(COMPANY_A)));
        assert.equal(noSession.status, 403, "no session cookies at all must be refused");
        const noSessionBody = await noSession.json();
        assert.equal(noSessionBody.code, "chat_principal_unbound");
        assert.equal(
          noSessionBody.error,
          "Select a company and sign in on this device before chatting.",
        );

        const mismatched = await POST(
          chatRequest("/api/agent-chat-reply", turnBody(COMPANY_A), {
            cookie: `hsm_principal_token=legacy-company-b-token; hsm_principal_company_id=${COMPANY_B}`,
          }),
        );
        assert.equal(mismatched.status, 403, "a session bound to another company must be refused");
        assert.equal((await mismatched.json()).code, "chat_principal_unbound");

        assert.deepEqual(calls, [], "the refused turn must never reach Company OS");
      });
    });
  },
);

test(
  "NDJSON chat route refuses an unbound principal with 403 before the stream opens",
  { timeout: 20_000 },
  async () => {
    await withEnv({ NODE_ENV: "test", OPERATOR_SECRET }, async () => {
      await withUpstreamForbidden(async (calls) => {
        const { POST } = await import("../app/api/agent-chat-reply/stream/route.ts");

        const response = await POST(
          chatRequest("/api/agent-chat-reply/stream", turnBody(COMPANY_A)),
        );
        assert.equal(response.status, 403);
        assert.match(response.headers.get("content-type") ?? "", /application\/x-ndjson/);
        const line = JSON.parse((await response.text()).trim());
        assert.equal(line.type, "error");
        assert.equal(line.code, "chat_principal_unbound");
        assert.equal(line.message, "Select a company and sign in on this device before chatting.");
        assert.deepEqual(calls, [], "the refused turn must never reach Company OS");
      });
    });
  },
);

test(
  "both chat routes rate limit without strict mode and answer 429 in plain language",
  { timeout: 20_000 },
  async () => {
    await withEnv(
      { NODE_ENV: "test", OPERATOR_SECRET, HSM_CHAT_RATE_LIMIT_COUNT: "1", HSM_TRUST_PROXY: "1" },
      async () => {
        await withUpstreamForbidden(async (calls) => {
          const json = await import("../app/api/agent-chat-reply/route.ts");
          const stream = await import("../app/api/agent-chat-reply/stream/route.ts");
          // A distinct forwarded address per run keeps the IP bucket isolated from
          // other tests sharing this process; HSM_TRUST_PROXY=1 makes it the key.
          const caller = {
            "x-forwarded-for": `10.0.${Math.floor(Math.random() * 250)}.${Math.floor(Math.random() * 250)}`,
          };

          const first = await json.POST(
            chatRequest("/api/agent-chat-reply", turnBody(COMPANY_A), caller),
          );
          assert.equal(
            first.status,
            403,
            "the first call passes the limiter and stops at principal binding",
          );
          const second = await json.POST(
            chatRequest("/api/agent-chat-reply", turnBody(COMPANY_A), caller),
          );
          assert.equal(
            second.status,
            429,
            "the second call in the window is rate limited even without strict mode",
          );
          assert.ok(Number.parseInt(second.headers.get("retry-after") ?? "0", 10) >= 1);
          const jsonBody = await second.json();
          assert.equal(jsonBody.code, "chat_rate_limited");
          assert.ok(jsonBody.retry_after_ms > 0);
          assert.match(jsonBody.error, /^Too many messages\. Try again in \d+ seconds\.$/);

          const streamFirst = await stream.POST(
            chatRequest("/api/agent-chat-reply/stream", turnBody(COMPANY_A), caller),
          );
          assert.equal(streamFirst.status, 403);
          const streamSecond = await stream.POST(
            chatRequest("/api/agent-chat-reply/stream", turnBody(COMPANY_A), caller),
          );
          assert.equal(streamSecond.status, 429);
          const line = JSON.parse((await streamSecond.text()).trim());
          assert.equal(line.type, "error");
          assert.equal(line.code, "chat_rate_limited");
          assert.ok(line.retry_after_ms > 0);
          assert.match(line.message, /^Too many messages\. Try again in \d+ seconds\.$/);

          assert.deepEqual(calls, []);
        });
      },
    );
  },
);

test("HSM_CHAT_RATE_LIMIT_DISABLED=1 is the only way to switch the chat limiter off", async () => {
  await withEnv({ HSM_CHAT_RATE_LIMIT_COUNT: "1", HSM_CHAT_RATE_LIMIT_DISABLED: "1" }, async () => {
    const scope = `agent-chat-test-${randomUUID()}`;
    const req = new Request("http://console.test/api/agent-chat-reply", { method: "POST" });
    const principal = { companyId: COMPANY_A, token: "hsmp_credential" };
    for (let i = 0; i < 3; i += 1) {
      assert.equal((await chatRateLimitFromRequest(req, scope, principal)).ok, true);
    }
  });
});
