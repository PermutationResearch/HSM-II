import assert from "node:assert/strict";
import {
  chmodSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  renameSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { dirname, resolve } from "node:path";
import { spawn } from "node:child_process";
import { once } from "node:events";
import test from "node:test";

import { inspectBinding } from "./sync-br-bv-company-os.mjs";

const companyId = "11111111-1111-4111-8111-111111111111";
const ownerToken = "hsmp_old_owner_fixture";
const workerToken = "hsmp_worker_fixture";

function fixture(t) {
  const workspace = mkdtempSync(resolve(tmpdir(), "beads-binding-"));
  t.after(() => rmSync(workspace, { recursive: true, force: true }));
  const binding = resolve(workspace, "binding.env");
  const contents = `HSM_COMPANY_ID=${companyId}\nHSM_PRINCIPAL_TOKEN=${ownerToken}\nHSM_BEADS_OUTBOX_EXECUTOR_TOKEN=executor_fixture\nCUSTOM="kept"\n`;
  writeFileSync(binding, contents, { mode: 0o600 });
  return { workspace, binding, contents };
}

function enroll(f) {
  const store = resolve(f.workspace, "beads-outbox-worker", `${companyId}.json`);
  mkdirSync(dirname(store), { recursive: true, mode: 0o700 });
  writeFileSync(
    store,
    JSON.stringify({
      schema: "hsm.beads_outbox_worker_identity.v1",
      company_id: companyId,
      credentials: {
        principal: "beads-outbox-worker-fixture",
        access_token: workerToken,
        access_expires_at: new Date(Date.now() + 3_600_000).toISOString(),
        refresh_token: "hsmp_refresh_fixture",
        refresh_expires_at: new Date(Date.now() + 86_400_000).toISOString(),
      },
    }),
    { mode: 0o600 },
  );
}

/** Runs `--check-binding` against a server that answers from `reply(path)`. */
async function check(f, reply = () => ({})) {
  const requests = [];
  const server = createServer((request, response) => {
    requests.push({ method: request.method, path: request.url, headers: request.headers });
    const { status = 200, body } = reply(request.url);
    response.writeHead(status, { "content-type": "application/json" });
    response.end(
      JSON.stringify(
        body ??
          (request.url.endsWith("/principal-session")
            ? { ok: true, company_id: companyId, principal: "beads-outbox-worker-fixture" }
            : { company: { id: companyId, hsmii_home: f.workspace } }),
      ),
    );
  });
  await new Promise((listening) => server.listen(0, "127.0.0.1", listening));
  try {
    const inherited = Object.fromEntries(
      Object.entries(process.env).filter(([name]) => !name.startsWith("HSM")),
    );
    const child = spawn(
      process.execPath,
      [resolve(import.meta.dirname, "sync-br-bv-company-os.mjs"), "--check-binding"],
      {
        env: {
          ...inherited,
          HOME: f.workspace,
          HSM_COMPANY_OS_AUTH_HOME: f.workspace,
          HSM_BR_BV_BINDING_FILE: f.binding,
          HSM_COMPANY_OS_WORKSPACE_ROOT: f.workspace,
          HSM_COMPANY_API_BEARER_TOKEN: "transport_fixture",
          HSM_CONSOLE_URL: `http://127.0.0.1:${server.address().port}`,
        },
        stdio: ["ignore", "pipe", "pipe"],
      },
    );
    let stdout = "",
      stderr = "";
    child.stdout.on("data", (chunk) => {
      stdout += chunk;
    });
    child.stderr.on("data", (chunk) => {
      stderr += chunk;
    });
    const [code] = await once(child, "close");
    for (const secret of [ownerToken, workerToken, "executor_fixture", "transport_fixture"]) {
      assert.ok(!stdout.includes(secret) && !stderr.includes(secret), "a credential was printed");
    }
    assert.equal(readFileSync(f.binding, "utf8"), f.contents, "the binding is never written");
    return { code, stderr, requests, result: stdout ? JSON.parse(stdout) : null };
  } finally {
    await new Promise((closed) => server.close(closed));
  }
}

test("the check signs in as the enrolled worker and ignores an owner token left in the binding", async (t) => {
  const f = fixture(t);
  enroll(f);
  const { code, stderr, requests, result } = await check(f);
  assert.equal(code, 0, stderr);
  assert.equal(result.status, "verified");
  assert.equal(requests.length, 2);
  for (const { method, headers } of requests) {
    assert.equal(method, "GET");
    assert.equal(headers["x-hsm-principal-token"], workerToken);
  }
  assert.match(stderr, /HSM_PRINCIPAL_TOKEN .* is no longer used/);
});

test("a missing enrollment, wrong session and wrong workspace each name what failed", async (t) => {
  const pending = fixture(t);
  const unapproved = await check(pending);
  assert.deepEqual(
    [unapproved.code, unapproved.result.check, unapproved.result.code],
    [1, "principal", "enrollment_required"],
  );
  assert.deepEqual(unapproved.requests, [], "a check must not open an enrollment request");

  for (const [reply, failed] of [
    [
      (path) =>
        path.endsWith("/principal-session")
          ? { body: { ok: true, company_id: "other", principal: "x" } }
          : {},
      "principal",
    ],
    [
      (path) =>
        path.endsWith("/principal-session")
          ? {}
          : { body: { company: { id: companyId, hsmii_home: "/other" } } },
      "workspace",
    ],
    [(path) => (path.endsWith("/principal-session") ? {} : { status: 503, body: {} }), "workspace"],
  ]) {
    const f = fixture(t);
    enroll(f);
    const { code, result } = await check(f, reply);
    assert.deepEqual([code, result.status, result.check], [1, "failed", failed]);
  }
});

test("an unsafe or ambiguous binding is refused before any request", (t) => {
  assert.deepEqual(inspectBinding(fixture(t).binding), { ownerToken: true });
  assert.deepEqual(inspectBinding("/nonexistent/binding.env"), { ownerToken: false });
  for (const damage of [
    (f) => chmodSync(f.binding, 0o644),
    (f) => writeFileSync(f.binding, `${f.contents}HSM_COMPANY_ID=${companyId}\n`),
    (f) => writeFileSync(f.binding, f.contents.replace("executor_fixture", '"executor_fixture"')),
    (f) => {
      renameSync(f.binding, `${f.binding}.real`);
      symlinkSync(`${f.binding}.real`, f.binding);
    },
  ]) {
    const f = fixture(t);
    damage(f);
    assert.throws(() => inspectBinding(f.binding), /binding/);
  }
});
