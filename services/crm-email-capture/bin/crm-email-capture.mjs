#!/usr/bin/env node
// Capture suggested CRM deals from a synced mailbox.
//
// Dry run (default): prints what would be suggested; writes nothing.
// --apply: writes capture records to Company OS as this Mac's capture worker.
// The worker identity comes from the Console device session an owner or admin
// signed in with; nobody issues or pastes a token. --token-file, --tenant-env
// and HSM_CRM_CAPTURE_TOKEN remain as a break-glass path only.

import { existsSync, readFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { parseArgs } from "node:util";

import { captureDeals } from "../src/capture.mjs";
import { assertLoopbackApi, companyMatches, createCompanyOsClient, credentialProblem, parseEnvFile, syncCaptures } from "../src/company-os-client.mjs";
import { exchangeCaptureAgent, readDeviceIdentity, resolveCaptureCompany } from "../src/device-enrollment.mjs";
import { readMailOpsMessages } from "../src/mailops-source.mjs";

const { values } = parseArgs({
  options: {
    "mailops-db": { type: "string" },
    "own-address": { type: "string", multiple: true, default: [] },
    since: { type: "string", default: "" },
    currency: { type: "string", default: "CAD" },
    apply: { type: "boolean", default: false },
    api: { type: "string", default: "http://127.0.0.1:3847" },
    "company-id": { type: "string" },
    "token-file": { type: "string" },
    "api-bearer-file": { type: "string" },
    "tenant-env": { type: "string" },
    "expect-company": { type: "string" },
    "allow-remote": { type: "boolean", default: false },
    json: { type: "boolean", default: false },
    help: { type: "boolean", default: false },
  },
});

function usage(message) {
  if (message) console.error(`crm-email-capture: ${message}\n`);
  console.error(`Usage: crm-email-capture --mailops-db <path> --own-address <addr> [--own-address <addr>...]
                         [--since 2026-06-01] [--currency CAD] [--json]
                         [--apply --expect-company <name> [--company-id <uuid>] [--api http://127.0.0.1:3847]]

--apply writes as this Mac's capture worker. An owner or admin must have signed in to the Console on this
Mac; capture exchanges that device session for a short-lived worker token, so there is no token to issue
or paste. --expect-company picks the company (part of its name) and must match exactly one. The API bearer
comes from --api-bearer-file, HSM_COMPANY_API_BEARER_TOKEN, or ~/.hsmii/company-os-api.bearer.

Break-glass only: --token-file <path>, --tenant-env <file>, or HSM_CRM_CAPTURE_TOKEN supply a principal
token directly instead of the device exchange.`);
  process.exit(message ? 2 : 0);
}

// Error text from fetch can echo header values; keep only the first sentence and cap it.
function safeMessage(error) {
  const raw = error instanceof Error ? error.message : String(error);
  if (/Headers|header value/i.test(raw)) return "A credential could not be sent as an HTTP header";
  return raw.split("\n")[0].slice(0, 300);
}

if (values.help) usage();
if (!values["mailops-db"]) usage("--mailops-db is required");
if (values["own-address"].length === 0) usage("at least one --own-address is required (the company's own mailbox)");

const since = values.since || new Date(Date.now() - 180 * 86_400_000).toISOString().slice(0, 10);
if (!existsSync(values["mailops-db"])) usage(`MailOps database not found: ${values["mailops-db"]}`);
const messages = readMailOpsMessages({ dbPath: values["mailops-db"], ownAddresses: values["own-address"], since });
const records = captureDeals(messages, { ownAddresses: values["own-address"], currency: values.currency });

if (values.json) {
  console.log(JSON.stringify(records, null, 2));
} else {
  console.log(`Scanned ${messages.length} messages since ${since}; ${records.length} suggested deal(s).\n`);
  for (const record of records) {
    const p = record.payload;
    const units = p.units ? ` · ${p.units} units` : "";
    const fee = p.monthly_fee_cents ? ` · quoted ${(p.monthly_fee_cents / 100).toFixed(2)} ${p.currency}/mo` : "";
    console.log(`${p.stage_label.padEnd(18)} ${p.title}${units}${fee}`);
    console.log(`${"".padEnd(18)} why: ${p.stage_reason} · next: ${p.next_action} · ${p.capture.message_count} message(s), last ${p.capture.last_at.slice(0, 10)}`);
  }
}

if (!values.apply) {
  if (!values.json) console.log("\nDry run: nothing written. Pass --apply to write these as suggestions in Company OS.");
  process.exit(0);
}

if (!values["expect-company"]) usage("--apply needs --expect-company (part of the company's name) so captures cannot land in the wrong company");
if (!values["allow-remote"]) assertLoopbackApi(values.api);
const defaultBearerFile = join(homedir(), ".hsmii", "company-os-api.bearer");
// An explicit --api-bearer-file wins; an exported but empty variable does not mask the default file.
const envBearer = process.env.HSM_COMPANY_API_BEARER_TOKEN?.trim() || null;
const bearerFile = values["api-bearer-file"] ?? (envBearer || !existsSync(defaultBearerFile) ? null : defaultBearerFile);
const apiBearer = (bearerFile ? readFileSync(bearerFile, "utf8") : (envBearer ?? "")).trim();
// Never print a credential: report only what is wrong with its shape.
const bearerProblem = apiBearer ? credentialProblem(apiBearer) : null;
if (bearerProblem) usage(`the API bearer does not look like a token (${bearerProblem}). Nothing was written.`);

const breakGlass = Boolean(values["token-file"] || values["tenant-env"] || process.env.HSM_CRM_CAPTURE_TOKEN?.trim());
let companyId;
let principalToken;
if (breakGlass) {
  const tenant = values["tenant-env"] ? parseEnvFile(readFileSync(values["tenant-env"], "utf8")) : {};
  companyId = values["company-id"] ?? tenant.HSM_COMPANY_ID ?? "";
  if (!companyId) usage("a break-glass token needs --company-id or --tenant-env");
  principalToken = (
    values["token-file"] ? readFileSync(values["token-file"], "utf8") : (tenant.HSM_PRINCIPAL_TOKEN ?? process.env.HSM_CRM_CAPTURE_TOKEN ?? "")
  ).trim();
  const principalProblem = credentialProblem(principalToken);
  if (principalProblem) usage(`the break-glass principal token does not look like a token (${principalProblem}). Nothing was written.`);
  console.log("\nUsing a break-glass principal token instead of this Mac's capture identity.");
} else {
  let device;
  try {
    device = await readDeviceIdentity();
  } catch (error) {
    console.error(`${safeMessage(error)}. Nothing was written.`);
    process.exit(1);
  }
  if (!device) {
    console.error("This Mac has no Company OS device session. Sign in to the Console here as an owner or admin, then run capture again. Nothing was written.");
    process.exit(1);
  }
  try {
    companyId =
      values["company-id"] ??
      (await resolveCaptureCompany({ apiUrl: values.api, apiBearer, identity: device, expected: values["expect-company"] })).id;
    const worker = await exchangeCaptureAgent({ apiUrl: values.api, apiBearer, identity: device, companyId });
    principalToken = worker.credential;
    console.log(`\nWriting as ${worker.principal} (this Mac's capture worker, token valid until ${worker.expiresAt})`);
  } catch (error) {
    console.error(`${safeMessage(error)}. Nothing was written.`);
    console.error("Capture needs an owner or admin signed in to the Console on this Mac, with this device authorized for the company.");
    process.exit(1);
  }
}

const client = createCompanyOsClient({ apiUrl: values.api, apiBearer, principalToken, companyId });
let identity;
try {
  identity = await client.companyIdentity();
} catch (error) {
  console.error(`${safeMessage(error)}. Nothing was written.`);
  console.error("401 means the API bearer or principal token was not accepted; 403 means the principal lacks access to this company.");
  process.exit(1);
}
if (!companyMatches(identity, values["expect-company"])) {
  console.error(`Refusing to write: company ${identity.displayName || identity.slug} (${identity.id}) does not match "${values["expect-company"]}".`);
  process.exit(3);
}
console.log(`\nWriting to ${identity.displayName} (${identity.slug}, ${identity.id})`);
let results;
try {
  results = await syncCaptures(client, records);
} catch (error) {
  const message = safeMessage(error);
  console.error(`${message}. Nothing was written.`);
  process.exit(1);
}
const failed = results.filter((result) => result.outcome === "error" || result.outcome === "conflict");
for (const result of results) console.log(`${result.outcome.padEnd(10)} ${result.ref}${result.detail ? ` (${result.detail})` : ""}`);
console.log(`\n${results.length - failed.length} ok, ${failed.length} failed.`);
process.exit(failed.length ? 1 : 0);
