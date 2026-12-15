import assert from "node:assert/strict";
import { appendFileSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test, { type TestContext } from "node:test";

import { CompanyOsMcpClient } from "./client.js";
import { withGovernedMcpCall } from "./governed-mcp-call.js";

const companyId = "083b7e62-ff0b-47aa-9c89-bf9e09ffd883";
const runId = "e32d7547-027f-47a4-8560-e3c6c3eb2615";
const tool = "company_os_health";

function transport(t: TestContext, mode: string) {
  const root = mkdtempSync(join(tmpdir(), "omp-transport-"));
  const script = join(root, "guard.mjs");
  const trace = join(root, "trace");
  // Fake the external guard process, including its stdin and stdout protocol.
  writeFileSync(
    script,
    `
    import { appendFileSync, readFileSync } from "node:fs";
    const phase = process.argv[2], body = JSON.parse(readFileSync(0, "utf8"));
    const mode = process.env.TEST_MODE;
    appendFileSync(process.env.TEST_TRACE, JSON.stringify({phase,body}) + "\\n");
    const identity = {action_id: "wrapper-id", authorization_receipt_id: "wrapper-auth"};
    const pre = mode === "passthrough" ? {passthrough:true}
      : mode === "deny" ? {allowed:false} : {...identity,allowed:true};
    const post = {
      ...identity, tool_name:"company_os_health", outcome: body.is_error ? "error" : "success",
      nested_transport:true, server_transport:true, settled:true, receipt_event_id:"wrapper-receipt"
    };
    if (mode === "mismatch") post.action_id = "wrong";
    console.log(JSON.stringify(phase === "transport-pre" ? pre : post));
  `,
  );
  const saved = process.env;
  process.env = {
    HSM_COMPANY_OS_MCP_RUN_GRANT: "synthetic-payload",
    HSM_COMPANY_OS_MCP_RUN_GRANT_SIGNATURE: "synthetic-signature",
    COMPANY_OS_BROKER_RUN_ID: runId,
    HSM_COMPANY_ID: companyId,
    HSM_COMPANY_OS_OMP_TRANSPORT_GUARD: "1",
    HSM_COMPANY_OS_NATIVE_GUARD_PYTHON: process.execPath,
    HSM_COMPANY_OS_NATIVE_GUARD_HOOK: script,
    TEST_TRACE: trace,
    TEST_MODE: mode,
  };
  t.after(() => {
    process.env = saved;
  });
  const record = (phase: string) => appendFileSync(trace, JSON.stringify({ phase }) + "\n");
  t.mock.method(globalThis, "fetch", async (url: URL, init: RequestInit) => {
    const body = JSON.parse(String(init.body));
    if (url.pathname.endsWith("/authorize")) {
      record("authorize");
      return Response.json({
        decision: mode === "host-deny" ? "deny" : "allow",
        binding_digest: "sha256:" + "d".repeat(64),
        receipt_event_id: companyId,
        action_id: body.action_id,
      });
    }
    record("settle-" + body.outcome);
    return Response.json({
      settled: true,
      outcome: body.outcome,
      receipt_event_id: runId,
      action_id: mode === "bad-host" ? "wrong" : url.pathname.split("/").at(-2),
    });
  });
  const client = new CompanyOsMcpClient({
    apiBase: "http://127.0.0.1:3847",
    defaultCompanyId: companyId,
  });
  return {
    call: () =>
      withGovernedMcpCall(client, tool, {}, "read_only", async () => {
        record("execute");
        if (mode === "error") throw new Error("fixture rejected operation");
        return "private result";
      }),
    events: () =>
      readFileSync(trace, "utf8")
        .trim()
        .split("\n")
        .map((s) => JSON.parse(s)),
  };
}

test("OMP wrapper observes the same input and only a digest after successful host settlement", async (t) => {
  const { call, events } = transport(t, "ok");
  assert.equal(await call(), "private result");
  const log = events();
  assert.deepEqual(
    log.map((e) => e.phase),
    ["transport-pre", "authorize", "execute", "settle-success", "post"],
  );
  const pre = log[0].body,
    post = log[4].body;
  assert.match(pre.tool_use_id, /^mcp-transport:[a-f0-9-]{36}$/);
  assert.equal(pre.tool_name, "write");
  assert.deepEqual(pre.tool_input, { path: "xd://mcp__company_os_health", content: "{}" });
  assert.equal(post.tool_use_id, pre.tool_use_id);
  assert.deepEqual(post.tool_input, pre.tool_input);
  assert.equal(post.is_error, false);
  assert.match(post.tool_response.result_digest, /^sha256:[a-f0-9]{64}$/);
  assert.doesNotMatch(JSON.stringify(log), /private result|synthetic-payload|synthetic-signature/);
});

test("unmatched OMP transport still uses host permissions without a wrapper settlement", async (t) => {
  const { call, events } = transport(t, "passthrough");
  await call();
  assert.deepEqual(
    events().map((e) => e.phase),
    ["transport-pre", "authorize", "execute", "settle-success"],
  );
});

for (const [mode, expected] of [
  ["deny", ["transport-pre"]],
  ["host-deny", ["transport-pre", "authorize", "post"]],
  ["error", ["transport-pre", "authorize", "execute", "settle-error", "post"]],
  ["bad-host", ["transport-pre", "authorize", "execute", "settle-success", "post"]],
  ["mismatch", ["transport-pre", "authorize", "execute", "settle-success", "post"]],
] as const) {
  test("OMP transport refuses " + mode + " without a second settlement", async (t) => {
    const { call, events } = transport(t, mode);
    await assert.rejects(call());
    const log = events();
    assert.deepEqual(
      log.map((e) => e.phase),
      expected,
    );
    if (mode !== "deny") assert.equal(log.at(-1).body.is_error, mode !== "mismatch");
  });
}
