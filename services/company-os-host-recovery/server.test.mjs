import test from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { once, EventEmitter } from "node:events";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import {
  HOST_RECOVERY_SCHEMA,
  RECOVERY_ACTION,
  capabilityDocument,
  createHostRecoveryController,
  createHostRecoveryServer,
  recoveryLaunchSpec,
} from "./server.mjs";

async function withServer(server, callback) {
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const address = server.address();
  try {
    return await callback(`http://127.0.0.1:${address.port}`);
  } finally {
    server.close();
    await once(server, "close");
  }
}

function responseBody(response) {
  return response.json();
}

test("the capability document exposes one fixed recovery action", () => {
  const document = capabilityDocument({ recoveryPort: 3070 });
  assert.equal(document.schema, HOST_RECOVERY_SCHEMA);
  assert.equal(document.actions.length, 1);
  assert.equal(document.actions[0].name, RECOVERY_ACTION);
  assert.equal(document.actions[0].method, "POST");
  assert.deepEqual(document.actions[0].input_schema, {
    type: "object",
    additionalProperties: false,
  });
  assert.match(document.actions[0].operator_equivalent, /company-os-agentchat\.sh/);
  assert.match(document.actions[0].effect, /no caller-supplied command/);
});

test("the recovery launch spec cannot be changed by request input", () => {
  const spec = recoveryLaunchSpec("/repo");
  assert.deepEqual(spec, {
    executable: "bash",
    args: ["/repo/scripts/company-os-agentchat.sh", "--no-open"],
    environment: {
      HSM_AGENTCHAT_STAY_RESIDENT: "0",
      HSM_AGENTCHAT_WAIT_SECS: "180",
    },
  });
});

test("capabilities, health, and status are readable without exposing the recovery token", async () => {
  const controller = {
    localStatus: async () => ({ healthy: false }),
    serveStatus: async () => ({ available: true, configured: true, ports: [3050, 3847, 3070] }),
    recover: async () => ({ status: "already_healthy" }),
  };
  const server = createHostRecoveryServer({ token: "secret-token", controller });
  await withServer(server, async (origin) => {
    const capabilities = await fetch(`${origin}/capabilities`);
    assert.equal(capabilities.status, 200);
    const capabilityPayload = await responseBody(capabilities);
    assert.equal(capabilityPayload.schema, HOST_RECOVERY_SCHEMA);
    assert.equal(JSON.stringify(capabilityPayload).includes("secret-token"), false);

    const health = await fetch(`${origin}/healthz`);
    assert.equal(health.status, 200);
    assert.equal((await responseBody(health)).ok, true);

    const status = await fetch(`${origin}/status`);
    assert.equal(status.status, 200);
    assert.equal((await responseBody(status)).tailnet.configured, true);
  });
});

test("recovery requires its separate bearer and refuses caller-supplied commands", async () => {
  let recoverCalls = 0;
  const controller = {
    localStatus: async () => ({ healthy: false }),
    serveStatus: async () => ({ available: false, configured: false, ports: [] }),
    recover: async () => {
      recoverCalls += 1;
      return { status: "recovered" };
    },
  };
  const server = createHostRecoveryServer({ token: "secret-token", controller });
  await withServer(server, async (origin) => {
    const unauthorized = await fetch(`${origin}/recover`, { method: "POST", body: "{}" });
    assert.equal(unauthorized.status, 401);

    const wrongBody = await fetch(`${origin}/recover`, {
      method: "POST",
      headers: { authorization: "Bearer secret-token", "content-type": "application/json" },
      body: JSON.stringify({ command: "rm -rf /" }),
    });
    assert.equal(wrongBody.status, 400);
    assert.equal(recoverCalls, 0);

    const authorized = await fetch(`${origin}/recover`, {
      method: "POST",
      headers: { authorization: "Bearer secret-token", "content-type": "application/json" },
      body: "{}",
    });
    assert.equal(authorized.status, 200);
    assert.equal((await responseBody(authorized)).status, "recovered");
    assert.equal(recoverCalls, 1);
  });
});

test("a healthy local workspace is not restarted", async () => {
  const calls = [];
  const controller = createHostRecoveryController({
    consolePort: 3050,
    apiPort: 3847,
    recoveryPort: 3070,
    serveRepair: false,
    fetchImpl: async (url) => ({ ok: true, status: 200, url }),
    serveStatusImpl: async () => ({ available: true, configured: true, ports: [3050, 3847, 3070] }),
    spawnImpl: (...args) => calls.push(args),
  });
  const result = await controller.recover();
  assert.equal(result.status, "already_healthy");
  assert.equal(calls.length, 0);
});

test("protected health probes use the existing operator secret without publishing it or restarting a healthy app", async () => {
  const requests = [],
    bearer = "existing-private-operator-secret";
  const controller = createHostRecoveryController({
    operatorSecret: bearer,
    serveRepair: false,
    fetchImpl: async (url, options) => {
      requests.push({ url, authorization: options.headers?.authorization });
      const ok = options.headers?.authorization === `Bearer ${bearer}`;
      return { ok, status: ok ? 200 : 401 };
    },
    serveStatusImpl: async () => ({ available: true, configured: true, ports: [3050, 3847, 3070] }),
    launcherOwnerImpl: async () => ({ active: false }),
    spawnImpl: () => {
      throw Error("a healthy authenticated app must not restart");
    },
  });
  const result = await controller.recover();
  assert.equal(result.status, "already_healthy");
  assert.equal(requests.length, 2);
  assert.ok(
    requests.every(
      (request) =>
        request.url.startsWith("http://127.0.0.1:3050/") &&
        request.authorization === `Bearer ${bearer}`,
    ),
  );
  assert.equal(JSON.stringify(result).includes(bearer), false);
  assert.equal(JSON.stringify(await controller.localStatus()).includes(bearer), false);
});

test("an existing repo-owned launcher is reused instead of raced", async () => {
  let fetchCalls = 0;
  let spawnCalls = 0;
  const controller = createHostRecoveryController({
    consolePort: 3050,
    apiPort: 3847,
    recoveryPort: 3070,
    startTimeoutMs: 100,
    pollIntervalMs: 1,
    fetchImpl: async (url) => {
      fetchCalls += 1;
      const healthy = fetchCalls > 2;
      return { ok: healthy, status: healthy ? 200 : 503, url };
    },
    serveStatusImpl: async () => ({ available: true, configured: true, ports: [3050, 3847, 3070] }),
    launcherOwnerImpl: async () => ({ active: true, pid: 1234, repo_owned: true }),
    spawnImpl: () => {
      spawnCalls += 1;
      throw new Error("a second launcher must not be started");
    },
  });

  const result = await controller.recover();
  assert.equal(result.status, "recovered");
  assert.equal(result.process.existing, true);
  assert.equal(result.process.pid, 1234);
  assert.equal(spawnCalls, 0);
});

test("a live existing launcher stays pending at the observation deadline and returns HTTP 202", async () => {
  let spawnCalls = 0;
  const controller = createHostRecoveryController({
    repositoryRoot: "/repo",
    startTimeoutMs: 1,
    pollIntervalMs: 1,
    fetchImpl: async () => ({ ok: false, status: 503 }),
    serveStatusImpl: async () => ({ available: true, configured: true, ports: [3050, 3847, 3070] }),
    launcherOwnerImpl: async () => ({ active: true, pid: 1234, repo_owned: true }),
    spawnImpl: () => {
      spawnCalls++;
      throw Error("must reuse the live launcher");
    },
  });
  await withServer(
    createHostRecoveryServer({ token: "test-token", controller }),
    async (origin) => {
      for (let attempt = 0; attempt < 2; attempt++) {
        const response = await fetch(`${origin}/recover`, {
          method: "POST",
          headers: { authorization: "Bearer test-token" },
          body: "{}",
        });
        assert.equal(response.status, 202);
        const result = await response.json();
        assert.equal(result.status, "in_progress");
        assert.equal(result.process.exited, false);
        assert.equal(result.local.after.healthy, false);
        assert.equal(result.verification.agent_chat, false);
        assert.equal(result.error, undefined);
      }
    },
  );
  assert.equal(spawnCalls, 0);
});

for (const exited of [false, true]) {
  test(`a newly started launcher ${exited ? "that exits fails" : "still alive stays pending"}`, async () => {
    const home = mkdtempSync(join(tmpdir(), "company-recovery-"));
    try {
      const controller = createHostRecoveryController({
        repositoryRoot: "/repo",
        logPath: join(home, "recovery.log"),
        startTimeoutMs: 1,
        pollIntervalMs: 1,
        fetchImpl: async () => ({ ok: false, status: 503 }),
        serveStatusImpl: async () => ({
          available: true,
          configured: true,
          ports: [3050, 3847, 3070],
        }),
        launcherOwnerImpl: async () => ({ active: false }),
        spawnImpl: () => {
          const child = new EventEmitter();
          child.pid = 1234;
          if (exited) queueMicrotask(() => child.emit("exit", 1, null));
          return child;
        },
      });
      const result = await controller.recover();
      assert.equal(result.status, exited ? "failed" : "in_progress");
      assert.equal(result.process.exited, exited);
      assert.equal(result.verification.agent_chat, false);
    } finally {
      rmSync(home, { recursive: true, force: true });
    }
  });
}
