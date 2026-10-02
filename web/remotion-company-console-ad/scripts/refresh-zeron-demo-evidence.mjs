// ZERON's Home only leaves its guided first run while model evidence is under
// 15 minutes old (src/company_os/setup_readiness.rs). Re-post a provider
// snapshot for the seeded demo company right before recording.
import { readFileSync } from "node:fs";
import { randomUUID } from "node:crypto";
import os from "node:os";
const BASE = process.env.HSM_COMPANY_API_BASE;
if (!/^http:\/\/127\.0\.0\.1:3947$/.test(BASE ?? "")) throw new Error("refusing: not the demo backend on :3947");
const { companyId } = JSON.parse(readFileSync(`${os.homedir()}/.hsmii-video-demo/seed.json`, "utf8"));
const response = await fetch(`${BASE}/api/company/companies/${companyId}/intelligence/resilience/records`, {
  method: "POST",
  headers: { authorization: `Bearer ${process.env.HSM_COMPANY_API_BEARER_TOKEN}`, "x-hsm-principal-token": process.env.HSM_PRINCIPAL_TOKEN, "content-type": "application/json" },
  body: JSON.stringify({ command: "record_provider_snapshot", snapshotId: randomUUID(), evidenceAsOf: new Date().toISOString(), source: "video-demo-seed",
    observations: [{ providerKey: "openrouter", health: "healthy", quota: null, details: {} }], idempotencyKey: `video-demo-${Date.now()}` }),
});
console.log("model evidence refresh:", response.status, (await response.text()).slice(0, 120));
