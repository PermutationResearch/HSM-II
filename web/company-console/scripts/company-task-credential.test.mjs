import assert from "node:assert/strict";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { randomUUID } from "node:crypto";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test, { after } from "node:test";
import { NextRequest } from "next/server.js";

const originalConsoleUrl = process.env.HSM_CONSOLE_URL;
after(() => {
  if (originalConsoleUrl === undefined) delete process.env.HSM_CONSOLE_URL;
  else process.env.HSM_CONSOLE_URL = originalConsoleUrl;
});
process.env.HSM_CONSOLE_URL = "http://company-os.test";
const broker = await import("../app/lib/company-access-broker.ts");
const sessions = await import("../app/lib/human-session.ts");
const { createDeviceKeyMaterial, persistDeviceIdentity } =
  await import("../app/lib/device-key-store.ts");
const route = await import("../app/api/company/[[...path]]/route.ts");
const COMPANY = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const TASK = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
function credential(companyId, task = false) {
  const result = {
    company_id: companyId,
    credential: task ? "hsmp_task" : "hsmp_human",
    principal: task ? "console-worker" : "human-owner",
    role: task ? "worker" : "owner",
    scope: task ? "company_os:tasks" : "company_os:*",
    expires_at: new Date(Date.now() + 3_600_000).toISOString(),
  };
  if (task) result.scopes = ["company_os:tasks", "company_os:assignments"];
  return result;
}
async function withDevice(run) {
  const home = await mkdtemp(join(tmpdir(), "company-task-credential-"));
  const before = { ...process.env };
  const previousFetch = globalThis.fetch;
  Object.assign(process.env, {
    NODE_ENV: "development",
    HSM_DEVICE_IDENTITY_BACKEND: "file",
    HSM_COMPANY_OS_AUTH_HOME: home,
    HSM_OPERATOR_AUTH_OPEN: "1",
  });
  delete process.env.HSM_DEVICE_KEYCHAIN_REQUIRED;
  delete process.env.OPERATOR_SECRET;
  let identity;
  try {
    identity = {
      ...createDeviceKeyMaterial("Console test"),
      deviceId: randomUUID(),
      humanIdentityId: randomUUID(),
    };
    await persistDeviceIdentity(identity);
    await run(identity);
  } finally {
    if (identity) broker.clearCompanyCredential(identity);
    globalThis.fetch = previousFetch;
    for (const key of Object.keys(process.env)) if (!(key in before)) delete process.env[key];
    Object.assign(process.env, before);
    await rm(home, { recursive: true, force: true });
  }
}
function request(path, method = "POST", extraCookies = "") {
  return new NextRequest(`http://console.test/api/company/${path}`, {
    method,
    headers: { cookie: `hsm_human_company_id=${COMPANY}; ${extraCookies}` },
  });
}
test("task execution exchanges a signed credential separately and shares concurrent refreshes", async () => {
  await withDevice(async (identity) => {
    const exchanges = [];
    globalThis.fetch = async (input, init) => {
      const path = new URL(String(input)).pathname;
      exchanges.push(path);
      assert.equal(init.method, "POST");
      assert.equal(init.body, undefined, "exchange proof signs an empty body");
      const headers = new Headers(init.headers);
      assert.equal(headers.get("x-hsm-device-id"), identity.deviceId);
      assert.ok(headers.get("x-hsm-device-signature"));
      assert.equal(headers.get("x-hsm-principal-token"), null);
      return Response.json(credential(COMPANY, path.endsWith("desktop-agent-exchange")));
    };
    const human = await broker.companyCredential(identity, COMPANY);
    const tasks = await Promise.all([
      broker.companyTaskCredential(identity, COMPANY),
      broker.companyTaskCredential(identity, COMPANY),
    ]);
    assert.equal(human.credential, "hsmp_human");
    assert.deepEqual(
      tasks.map((entry) => entry.credential),
      ["hsmp_task", "hsmp_task"],
    );
    assert.equal((await broker.companyCredential(identity, COMPANY)).credential, "hsmp_human");
    assert.equal(exchanges.length, 2);
    broker.clearCompanyCredential(identity, COMPANY);
    await broker.companyTaskCredential(identity, COMPANY);
    assert.equal(exchanges.length, 3, "sign-out clears execution authority too");
  });
});
test("task exchange refuses mismatched company, broad scope, owner role and expired response", async () => {
  await withDevice(async (identity) => {
    for (const changes of [
      { company_id: TASK },
      { scope: "company_os:*" },
      { role: "owner" },
      { expires_at: new Date(0).toISOString() },
      { scopes: ["company_os:tasks", "company_os:assignments", "company_os:*"] },
      { scopes: ["company_os:tasks"] },
      { scopes: undefined },
    ]) {
      broker.clearCompanyCredential(identity);
      globalThis.fetch = async () => Response.json({ ...credential(COMPANY, true), ...changes });
      await assert.rejects(
        () => broker.companyTaskCredential(identity, COMPANY),
        /invalid.*credential/i,
      );
    }
  });
});
test("human task sessions fail closed without fallback to a legacy owner cookie", async () => {
  await withDevice(async () => {
    globalThis.fetch = async () => Response.json({ error: "membership revoked" }, { status: 403 });
    assert.equal(
      await sessions.resolveCompanyTaskSession(
        request(
          "",
          "POST",
          `hsm_principal_company_id=${COMPANY}; hsm_principal_token=legacy-owner`,
        ),
      ),
      null,
    );
  });
});
test("proxy chooses execution authority for tasks and human authority for reads and decisions", async () => {
  await withDevice(async () => {
    const forwarded = [];
    globalThis.fetch = async (input, init) => {
      const path = new URL(String(input)).pathname;
      if (path.endsWith("principal-exchange")) return Response.json(credential(COMPANY));
      if (path.endsWith("desktop-agent-exchange")) return Response.json(credential(COMPANY, true));
      if (path.endsWith(`/tasks/${TASK}/company`))
        return Response.json({ company_id: COMPANY, task_id: TASK });
      forwarded.push(new Headers(init.headers).get("x-hsm-principal-token"));
      return Response.json({ ok: true });
    };
    for (const [method, path, token] of [
      ["POST", `companies/${COMPANY}/tasks`, "hsmp_task"],
      ["PATCH", `companies/${COMPANY}/tasks/${TASK}`, "hsmp_task"],
      ["POST", `companies/${COMPANY}/agent-runs`, "hsmp_task"],
      ["PATCH", `companies/${COMPANY}/agent-runs/${TASK}`, "hsmp_task"],
      ["PATCH", `tasks/${TASK}/context`, "hsmp_task"],
      ["POST", `tasks/${TASK}/execute-worker`, "hsmp_task"],
      ["POST", `companies/${COMPANY}/agent-chat`, "hsmp_task"],
      ["POST", `companies/${COMPANY}/companion-history`, "hsmp_task"],
      ["GET", `companies/${COMPANY}/tasks`, "hsmp_human"],
      ["POST", `tasks/${TASK}/decision`, "hsmp_human"],
      ["GET", `companies/${COMPANY}/tool-call-approvals/pending`, "hsmp_human"],
      ["POST", `companies/${COMPANY}/tool-call-approvals/decision`, "hsmp_human"],
      ["POST", `companies/${COMPANY}/policies/rules`, "hsmp_human"],
    ]) {
      const response = await route[method](request(path, method), {
        params: Promise.resolve({ path: path.split("/") }),
      });
      assert.equal(response.status, 200, path);
      assert.equal(forwarded.at(-1), token, path);
    }
  });
});
test("execution exchange stays broker-only without forwarding credentials to the browser", async () => {
  await withDevice(async () => {
    let calls = 0;
    globalThis.fetch = async () => {
      calls += 1;
      return Response.json(credential(COMPANY, true));
    };
    const path = `companies/${COMPANY}/human-access/desktop-agent-exchange`;
    const response = await route.POST(request(path), {
      params: Promise.resolve({ path: path.split("/") }),
    });
    assert.equal(response.status, 404);
    assert.equal(calls, 0);
    assert.doesNotMatch(await response.text(), /hsmp_/);
  });
});

test("task sessions carry their verified worker principal and bind the executing actor without changing persona", async () => {
  const { companyOsServerFetch, withCompanyOsPrincipal } =
    await import("../app/lib/company-os-server-auth.ts");
  await withDevice(async () => {
    const forwarded = [];
    globalThis.fetch = async (input, init) => {
      const path = new URL(String(input)).pathname;
      if (path.endsWith("desktop-agent-exchange")) return Response.json(credential(COMPANY, true));
      forwarded.push({ path, body: JSON.parse(init.body), headers: new Headers(init.headers) });
      return Response.json({ ok: true });
    };
    const session = await sessions.resolveCompanyTaskSession(request(""));
    assert.equal(session.principal, "console-worker");
    for (const [path, expectedActor] of [
      [`tasks/${TASK}/execute-worker`, "console-worker"],
      [`tasks/${TASK}/stigmergic-note`, "console-worker"],
      [`tasks/${TASK}/requires-human`, "console-worker"],
      [`tasks/${TASK}/channel-decision-request`, "console-worker"],
      [`companies/${COMPANY}/agent-channels`, "console-worker"],
      [`tasks/${TASK}/decision`, "AgentBuilder"],
      [`companies/${COMPANY}/tool-call-approvals/${TASK}/decision`, "AgentBuilder"],
      [`companies/${COMPANY}/unrecognized-task-action`, "AgentBuilder"],
    ]) {
      await withCompanyOsPrincipal(
        session.token,
        () =>
          companyOsServerFetch(`http://company-os.test/api/company/${path}`, {
            method: "POST",
            headers: { "content-type": "application/json" },
            body: JSON.stringify({
              actor: "AgentBuilder",
              persona: "AgentBuilder",
              assignee: "AgentReviewer",
              nested: { actor: "operator" },
            }),
          }),
        session.companyId,
        session.principal,
      );
      assert.equal(forwarded.at(-1).body.actor, expectedActor, path);
      assert.equal(forwarded.at(-1).body.persona, "AgentBuilder", path);
      assert.equal(forwarded.at(-1).body.assignee, "AgentReviewer", path);
      assert.equal(forwarded.at(-1).body.nested.actor, "operator", path);
    }
    const external = "http://provider.test/api/company/tasks/example/execute-worker";
    await withCompanyOsPrincipal(
      session.token,
      () =>
        companyOsServerFetch(external, {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: '{"actor":"AgentBuilder"}',
        }),
      session.companyId,
      session.principal,
    );
    assert.equal(forwarded.at(-1).body.actor, "AgentBuilder");
    assert.equal(forwarded.at(-1).headers.get("x-hsm-principal-token"), null);
  });
});

test("proxy binds top-level task actors to its device-authorized principal while preserving human decision claims", async () => {
  await withDevice(async () => {
    const forwarded = [];
    globalThis.fetch = async (input, init) => {
      const path = new URL(String(input)).pathname;
      if (path.endsWith("principal-exchange")) return Response.json(credential(COMPANY));
      if (path.endsWith("desktop-agent-exchange")) return Response.json(credential(COMPANY, true));
      if (path.endsWith(`/tasks/${TASK}/company`))
        return Response.json({ company_id: COMPANY, task_id: TASK });
      forwarded.push(JSON.parse(new TextDecoder().decode(init.body)));
      return Response.json({ ok: true });
    };
    for (const [path, actor] of [
      [`companies/${COMPANY}/tasks`, "console-worker"],
      [`tasks/${TASK}/decision`, "AgentBuilder"],
    ]) {
      const req = new NextRequest(`http://console.test/api/company/${path}`, {
        method: "POST",
        headers: { cookie: `hsm_human_company_id=${COMPANY}`, "content-type": "application/json" },
        body: JSON.stringify({
          title: "Test",
          actor: "AgentBuilder",
          owner_persona: "AgentReviewer",
        }),
      });
      const response = await route.POST(req, {
        params: Promise.resolve({ path: path.split("/") }),
      });
      assert.equal(response.status, 200);
      assert.equal(forwarded.at(-1).actor, actor);
      assert.equal(forwarded.at(-1).owner_persona, "AgentReviewer");
    }
  });
});

test("task actor binding ignores method case", async () => {
  const { bindCompanyTaskActor } = await import("../app/lib/company-task-authority.ts");
  const bound = JSON.parse(
    bindCompanyTaskActor(
      '{"actor":"AgentBuilder"}',
      "post",
      ["tasks", TASK, "execute-worker"],
      "console-worker",
    ),
  );
  assert.equal(bound.actor, "console-worker");
});

test("task credentials renew before a chat turn could outlive them", async () => {
  await withDevice(async (identity) => {
    let exchanges = 0;
    globalThis.fetch = async () => {
      exchanges += 1;
      return Response.json({
        ...credential(COMPANY, true),
        expires_at: new Date(Date.now() + 5 * 60_000).toISOString(),
      });
    };
    await broker.companyTaskCredential(identity, COMPANY);
    await broker.companyTaskCredential(identity, COMPANY);
    assert.equal(exchanges, 2, "a credential with 5 minutes left cannot cover a 360 s turn");
  });
});

test("chat fetch re-exchanges a rejected task credential once and keeps it for the rest of the turn", async () => {
  const { companyOsServerFetch, withCompanyOsPrincipal } =
    await import("../app/lib/company-os-server-auth.ts");
  await withDevice(async () => {
    let issued = 0;
    const seen = [];
    globalThis.fetch = async (input, init) => {
      const path = new URL(String(input)).pathname;
      if (path.endsWith("desktop-agent-exchange")) {
        issued += 1;
        return Response.json({
          ...credential(COMPANY, true),
          credential: `hsmp_task_${issued}`,
          principal: `worker-${issued}`,
        });
      }
      const token = new Headers(init.headers).get("x-hsm-principal-token");
      seen.push({ token, actor: JSON.parse(init.body).actor });
      return token === "hsmp_task_1"
        ? Response.json({ error: "revoked" }, { status: 401 })
        : Response.json({ ok: true });
    };
    const session = await sessions.resolveCompanyTaskSession(request(""));
    const call = () =>
      companyOsServerFetch(`http://company-os.test/api/company/tasks/${TASK}/execute-worker`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: '{"actor":"AgentBuilder"}',
      });
    const statuses = await withCompanyOsPrincipal(
      session.token,
      async () => [(await call()).status, (await call()).status],
      session.companyId,
      session.principal,
      session.refreshTask,
    );
    assert.deepEqual(statuses, [200, 200]);
    assert.deepEqual(seen, [
      { token: "hsmp_task_1", actor: "worker-1" },
      { token: "hsmp_task_2", actor: "worker-2" },
      { token: "hsmp_task_2", actor: "worker-2" },
    ]);
    assert.equal(issued, 2);
  });
});

test("proxy evicts a rejected task credential instead of serving it until expiry", async () => {
  await withDevice(async () => {
    let issued = 0;
    const forwarded = [];
    globalThis.fetch = async (input, init) => {
      const path = new URL(String(input)).pathname;
      if (path.endsWith("desktop-agent-exchange")) {
        issued += 1;
        return Response.json({ ...credential(COMPANY, true), credential: `hsmp_task_${issued}` });
      }
      const token = new Headers(init.headers).get("x-hsm-principal-token");
      forwarded.push(token);
      return token === "hsmp_task_1"
        ? Response.json({ error: "revoked" }, { status: 401 })
        : Response.json({ ok: true });
    };
    const path = `companies/${COMPANY}/tasks`;
    const first = await route.POST(request(path), {
      params: Promise.resolve({ path: path.split("/") }),
    });
    assert.equal(first.status, 401, "task mutations are not replayed by the proxy");
    await new Promise((resolve) => setTimeout(resolve, 10));
    const second = await route.POST(request(path), {
      params: Promise.resolve({ path: path.split("/") }),
    });
    assert.equal(second.status, 200);
    assert.deepEqual(forwarded, ["hsmp_task_1", "hsmp_task_2"]);
  });
});
