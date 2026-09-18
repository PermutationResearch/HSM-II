import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { resolve } from "node:path";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";

const cli = resolve(import.meta.dirname, "company-os-external-runner.mjs");
const companyId = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const runId = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
const transportSecret = "transport-secret-must-not-print";
const principalSecret = "principal-secret-must-not-print";
const requests = [];
const server = createServer((request, response) => {
  let body = "";
  request.on("data", (chunk) => { body += chunk; });
  request.on("end", () => {
    requests.push({ url: request.url, headers: request.headers, body: JSON.parse(body) });
    response.writeHead(200, { "content-type": "application/json" });
    response.end(JSON.stringify({ ok: true }));
  });
});
await new Promise((resolveListen) => server.listen(0, "127.0.0.1", resolveListen));
const { port } = server.address();

function run(args) {
  return new Promise((resolveRun, rejectRun) => {
    const child = spawn(process.execPath, [cli, ...args], {
      env: {
        PATH: process.env.PATH,
        HSM_COMPANY_OS_URL: `http://127.0.0.1:${port}`,
        HSM_COMPANY_API_BEARER_TOKEN: transportSecret,
        HSM_COMPANY_PRINCIPAL_TOKEN: principalSecret,
      },
      stdio: ["ignore", "pipe", "pipe"],
    });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk) => { stdout += chunk; });
    child.stderr.on("data", (chunk) => { stderr += chunk; });
    child.on("error", rejectRun);
    child.on("close", (status) => resolveRun({ status, stdout, stderr }));
  });
}

try {
  const claim = await run(["claim", "--company-id", companyId, "--run-id", runId, "--runner-id", "runner-01"]);
  assert.equal(claim.status, 0, claim.stderr);
  const progress = await run(["progress", "--company-id", companyId, "--run-id", runId, "--runner-id", "runner-01", "--progress", "0.5"]);
  assert.equal(progress.status, 0, progress.stderr);
  const complete = await run(["complete", "--company-id", companyId, "--run-id", runId, "--runner-id", "runner-01", "--status", "success"]);
  assert.equal(complete.status, 0, complete.stderr);
  const reconcile = await run(["reconcile", "--company-id", companyId]);
  assert.equal(reconcile.status, 0, reconcile.stderr);

  assert.deepEqual(requests.map((request) => request.url), [
    `/api/company/companies/${companyId}/agent-runs/${runId}/external-adapter/claim`,
    `/api/company/companies/${companyId}/agent-runs/${runId}/external-adapter/progress`,
    `/api/company/companies/${companyId}/agent-runs/${runId}/external-adapter/complete`,
    `/api/company/companies/${companyId}/external-adapter/reconcile`,
  ]);
  assert.equal(requests[0].headers.authorization, `Bearer ${transportSecret}`);
  assert.equal(requests[0].headers["x-hsm-principal-token"], principalSecret);
  assert.deepEqual(requests[0].body, { runnerId: "runner-01" });
  assert.deepEqual(requests[1].body, { runnerId: "runner-01", progress: 0.5 });
  assert.deepEqual(requests[2].body, { runnerId: "runner-01", status: "success" });
  const payloadDir = mkdtempSync(resolve(tmpdir(), "company-os-runner-payload-"));
  const payloadPath = resolve(payloadDir, "payload.json");
  writeFileSync(payloadPath, JSON.stringify({ artifact: { sha256: "abc123" }, score: 1 }));
  const completeWithEvidence = await run([
    "complete", "--company-id", companyId, "--run-id", runId,
    "--runner-id", "runner-02", "--status", "success", "--payload-file", payloadPath,
  ]);
  assert.equal(completeWithEvidence.status, 0, completeWithEvidence.stderr);
  assert.deepEqual(requests.at(-1).body, {
    runnerId: "runner-02",
    status: "success",
    payload: { artifact: { sha256: "abc123" }, score: 1 },
  });

  const output = [claim, progress, complete, reconcile, completeWithEvidence].map(({ stdout, stderr }) => `${stdout}${stderr}`).join("");
  assert.doesNotMatch(output, /transport-secret|principal-secret/);

  console.log("PASS: supported external runner CLI covers claim, heartbeat, completion, and reconciliation without leaking credentials");
} finally {
  await new Promise((resolveClose) => server.close(resolveClose));
}
