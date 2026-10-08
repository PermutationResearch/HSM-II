#!/usr/bin/env node
// Host-owned polling; installed functions execute without a model/provider.
import { setTimeout as delay } from "node:timers/promises";
import { CompanyOsMcpClient } from "../services/company-os-mcp-server/dist/client.js";
import { applicationOperation } from "../services/company-os-mcp-server/dist/application-client.js";

const [namespace, applicationId, mode] = process.argv.slice(2);
if (!namespace || !applicationId || (mode && mode !== "--once")
    || !/^[A-Za-z0-9_.:-]{1,128}$/.test(namespace) || !/^[A-Za-z0-9_.:-]{1,256}$/.test(applicationId)) {
  console.error("Usage: node scripts/company-os-application-worker.mjs NAMESPACE APPLICATION_ID [--once]");
  process.exit(2);
}
// Explicitly starting this worker authorizes ticking this one application's
// installed schedules. Upstream principal, grants, revocation and CAS still gate it.
const client = new CompanyOsMcpClient({ approvalMode: "strict" });
const controller = new AbortController();
process.once("SIGINT", () => controller.abort());
process.once("SIGTERM", () => controller.abort());
try {
  do {
    const inspected = await applicationOperation(client, { namespace, application_id: applicationId, action: { action: "inspect" } });
    const version = inspected?.entry?.valueVersion;
    if (!Number.isInteger(version)) throw new Error("Application is not installed");
    const result = await applicationOperation(client, { namespace, application_id: applicationId, expected_version: version, action: { action: "tick" }, confirm: true });
    console.log(JSON.stringify({ applicationId, valueVersion: result?.entry?.valueVersion ?? result?.valueVersion, mutated: result?.mutated === true }));
    if (mode === "--once") break;
    await delay(1000, undefined, { signal: controller.signal });
  } while (!controller.signal.aborted);
} catch (error) {
  if (!controller.signal.aborted) {
    // Stop on expired/revoked authority, conflict or failed function. Never
    // silently retry a refused effect or downgrade host admission.
    console.error(error instanceof Error ? error.message : "Application worker failed");
    process.exitCode = 1;
  }
}
