import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { dirname, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const probeSource = resolve(
  dirname(fileURLToPath(import.meta.url)),
  "agent-chat-endpoint-check.sh",
);
const companyId = "22222222-2222-4222-8222-222222222222";
const taskId = "33333333-3333-4333-8333-333333333333";
const bearer = "fixture_transport_bearer";
const principal = "hsmp_fixture_principal";
const operator = "fixture_operator_token";
const staleId = "11111111-1111-4111-8111-111111111111";

// A fake Company OS API and Console on one port. It enforces the review R1
// rule the real API applies: the transport bearer alone may not list companies.
async function fakeCompanyOs(t, { tasksStatus = 200 } = {}) {
  const calls = [];
  const server = createServer((req, res) => {
    const url = new URL(req.url, "http://fixture");
    calls.push({ method: req.method, path: url.pathname, headers: req.headers });
    const json = (status, body) => {
      res.writeHead(status, { "content-type": "application/json" });
      res.end(JSON.stringify(body));
    };
    if (url.pathname === "/workspace/start" || url.pathname === "/api/company/health")
      return json(200, { ok: true });
    if (
      url.pathname === "/api/operator-session" ||
      url.pathname.startsWith("/api/agent-chat-reply")
    ) {
      if (req.headers.authorization !== `Bearer ${operator}`)
        return json(401, { error: "operator required" });
      if (url.pathname === "/api/operator-session")
        return json(200, { ok: true, authenticated: true });
    }
    if (
      req.headers.authorization !== `Bearer ${bearer}` &&
      url.pathname.startsWith("/api/company/")
    ) {
      return json(401, { error: "transport bearer required" });
    }
    if (url.pathname === "/api/company/companies") {
      return json(401, { code: "company_list_principal_required" });
    }
    if (url.pathname.endsWith("/work-packages/principal-session")) {
      if (
        url.pathname !== `/api/company/companies/${companyId}/work-packages/principal-session` ||
        req.headers["x-hsm-principal-token"] !== principal
      ) {
        return json(401, { code: "principal_token_invalid" });
      }
      return json(200, { company_id: companyId });
    }
    if (url.pathname === `/api/company/companies/${companyId}/tasks`) {
      if (tasksStatus !== 200) return json(tasksStatus, { error: "fixture tasks refusal" });
      return json(200, { tasks: [{ id: taskId, owner_persona: "operator" }] });
    }
    if (/^\/api\/company\/companies\/[^/]+\/tasks$/.test(url.pathname))
      return json(200, { tasks: [] });
    if (
      url.pathname === "/api/agent-chat-reply" ||
      url.pathname === "/api/agent-chat-reply/stream"
    ) {
      req.resume();
      if (!String(req.headers.cookie || "").includes(`hsm_principal_token=${principal}`)) {
        return json(401, { error: "principal session required" });
      }
      if (url.pathname === "/api/agent-chat-reply")
        return json(200, { ok: true, outcome: "final_answer", reply: "Hello." });
      res.writeHead(200, { "content-type": "application/x-ndjson" });
      res.end(
        `${JSON.stringify({ type: "phase", phase: "turn_router", route_worker: false })}\n` +
          `${JSON.stringify({ type: "done", ok: true, outcome: "final_answer", reply: "Hello." })}\n`,
      );
      return;
    }
    json(404, { error: "not found" });
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server.close());
  return { calls, url: `http://127.0.0.1:${server.address().port}` };
}

// The probe reads ROOT/.env.br-bv.local, so run a copy under a private root
// to keep a developer's own binding out of the result.
function workspace(t, { tenantBinding = true } = {}) {
  const root = mkdtempSync(resolve(tmpdir(), "agent-chat-probe-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(resolve(root, "scripts"));
  copyFileSync(probeSource, resolve(root, "scripts/agent-chat-endpoint-check.sh"));
  const authHome = resolve(root, "auth");
  mkdirSync(resolve(authHome, "company-os-tenants"), { recursive: true, mode: 0o700 });
  writeFileSync(resolve(authHome, "company-os-api.bearer"), `${bearer}\n`, { mode: 0o600 });
  writeFileSync(resolve(authHome, "company-os-operator.secret"), `${operator}\n`, { mode: 0o600 });
  if (tenantBinding) {
    writeFileSync(
      resolve(authHome, "company-os-tenants", `${companyId}.env`),
      `HSM_COMPANY_ID=${companyId}\nHSM_PRINCIPAL_TOKEN=${principal}\n`,
      { mode: 0o600 },
    );
  }
  return { root, authHome, report: resolve(root, "report.json") };
}

async function runProbe(ws, apiUrl, { args = [], overrides = {} } = {}) {
  const env = { ...process.env };
  for (const key of [
    "HSM_COMPANY_ID",
    "HSM_TASK_ID",
    "HSM_PERSONA",
    "HSM_PRINCIPAL_TOKEN",
    "HSM_E2E_PRINCIPAL_TOKEN",
    "HSM_E2E_OPERATOR_TOKEN",
    "HSM_COMPANY_API_BEARER_TOKEN",
    "HSM_COMPANY_API_BEARER_FILE",
    "HSMII_HOME",
    "HSM_OPERATOR_SECRET",
    "OPERATOR_SECRET",
  ])
    delete env[key];
  Object.assign(env, {
    HSM_CONSOLE_URL: apiUrl,
    HSM_COMPANY_CONSOLE_URL: apiUrl,
    HSM_COMPANY_OS_AUTH_HOME: ws.authHome,
    HSM_E2E_HOST_MODEL: "fixture/model",
    HSM_E2E_REPORT_PATH: ws.report,
    HSM_E2E_WEB_WAIT_SECS: "3",
    HSM_E2E_API_WAIT_SECS: "3",
    ...overrides,
  });
  const child = spawn("bash", [resolve(ws.root, "scripts/agent-chat-endpoint-check.sh"), ...args], {
    env,
  });
  let output = "";
  child.stdout.on("data", (chunk) => {
    output += chunk;
  });
  child.stderr.on("data", (chunk) => {
    output += chunk;
  });
  const [code] = await once(child, "close");
  return { code, output };
}

test("probe resolves context from company principal bindings without listing companies", async (t) => {
  const api = await fakeCompanyOs(t);
  const ws = workspace(t);
  const { code, output } = await runProbe(ws, api.url);
  assert.equal(code, 0, `probe should pass against an R1 API:\n${output}`);
  const report = JSON.parse(readFileSync(ws.report, "utf8"));
  assert.equal(report.company_id, companyId, "probe should choose the bound company");
  assert.equal(report.task_id, taskId, "probe should choose the bound company task");
  assert.equal(
    api.calls.filter((call) => call.path === "/api/company/companies").length,
    0,
    "the transport bearer cannot list companies, so the probe must not depend on that call",
  );
  assert.doesNotMatch(
    output + JSON.stringify(report),
    new RegExp(`${bearer}|${principal}|${operator}`),
  );
});

test("auth-only skips stale bindings using GETs without requiring a task or model", async (t) => {
  const api = await fakeCompanyOs(t);
  const ws = workspace(t);
  writeFileSync(
    resolve(ws.authHome, "company-os-tenants", `${staleId}.env`),
    "HSM_PRINCIPAL_TOKEN=old\n",
  );
  const { code, output } = await runProbe(ws, api.url, {
    args: ["--auth-only"],
    overrides: { HSM_E2E_HOST_MODEL: "" },
  });
  assert.equal(code, 0, output);
  assert.match(output, new RegExp(companyId));
  assert.doesNotMatch(output, new RegExp(`${bearer}|${principal}|${operator}`));
  assert.deepEqual(
    api.calls.map(({ method, path }) => `${method} ${path}`),
    [
      "GET /workspace/start",
      "GET /api/company/health",
      "GET /api/operator-session",
      `GET /api/company/companies/${staleId}/work-packages/principal-session`,
      `GET /api/company/companies/${companyId}/work-packages/principal-session`,
    ],
  );
  assert.equal(existsSync(ws.report), false);
});

test("a pinned company with an invalid principal cannot fall through to a different tenant", async (t) => {
  const api = await fakeCompanyOs(t);
  const ws = workspace(t);
  const { code, output } = await runProbe(ws, api.url, {
    overrides: {
      HSM_COMPANY_ID: staleId,
      HSM_TASK_ID: taskId,
      HSM_E2E_PRINCIPAL_TOKEN: "stale-principal",
    },
  });
  assert.notEqual(code, 0);
  assert.match(output, /principal-session returned HTTP 401/);
  assert.doesNotMatch(output, /stale-principal/);
  assert.ok(api.calls.every(({ method, path }) => method === "GET" && !path.includes(companyId)));
});

test("an explicit operator credential overrides local defaults and cannot silently fall back", async (t) => {
  const api = await fakeCompanyOs(t);
  const ws = workspace(t);
  const { code, output } = await runProbe(ws, api.url, {
    overrides: {
      HSM_E2E_OPERATOR_TOKEN: "expired-operator",
      OPERATOR_SECRET: operator,
    },
  });
  assert.notEqual(code, 0);
  assert.match(output, /operator-session returned HTTP 401/);
  assert.doesNotMatch(output, /expired-operator/);
  assert.ok(api.calls.every(({ method }) => method === "GET"));
});

test("probe names the missing company principal binding instead of a model hint", async (t) => {
  const api = await fakeCompanyOs(t);
  const ws = workspace(t, { tenantBinding: false });
  const { code, output } = await runProbe(ws, api.url);
  assert.notEqual(code, 0, "probe must fail without any company principal binding");
  assert.match(
    output,
    /no company principal binding found/,
    `probe should name the missing binding:\n${output}`,
  );
  assert.doesNotMatch(
    output,
    /Traceback/,
    "probe should report the failure, not a Python traceback",
  );
  assert.equal(existsSync(ws.report), false, "a failed probe must not write a passing report");
});

test("probe surfaces the HTTP status of a refused context read", async (t) => {
  const api = await fakeCompanyOs(t, { tasksStatus: 401 });
  const ws = workspace(t);
  const { code, output } = await runProbe(ws, api.url);
  assert.notEqual(code, 0, "probe must fail when the task read is refused");
  assert.match(
    output,
    new RegExp(`GET /api/company/companies/${companyId}/tasks returned HTTP 401`),
    `probe should name the refused read and its status:\n${output}`,
  );
  assert.doesNotMatch(
    output,
    /Traceback/,
    "probe should report the failure, not a Python traceback",
  );
});
