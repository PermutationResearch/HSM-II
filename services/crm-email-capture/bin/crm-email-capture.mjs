#!/usr/bin/env node
// Capture suggested CRM deals from a synced mailbox.
//
// Dry run (default): prints what would be suggested; writes nothing.
// --apply: writes capture records to Company OS. Needs a Company OS principal
// token with `company_os:tasks`, read from HSM_CRM_CAPTURE_TOKEN or --token-file.

import { existsSync, readFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { parseArgs } from "node:util";

import { captureDeals } from "../src/capture.mjs";
import { assertLoopbackApi, companyMatches, createCompanyOsClient, credentialProblem, parseEnvFile, syncCaptures } from "../src/company-os-client.mjs";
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
                         [--apply --expect-company <name> (--tenant-env <file> | --company-id <uuid> [--token-file <path>])
                          [--api http://127.0.0.1:3847]]

--tenant-env reads HSM_COMPANY_ID and HSM_PRINCIPAL_TOKEN from a Company OS tenant file
(~/.hsmii/company-os-tenants/<id>.env). The API bearer comes from --api-bearer-file,
HSM_COMPANY_API_BEARER_TOKEN, or ~/.hsmii/company-os-api.bearer. --apply refuses to write unless the company's
slug or name contains --expect-company.`);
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
const tenant = values["tenant-env"] ? parseEnvFile(readFileSync(values["tenant-env"], "utf8")) : {};
const companyId = values["company-id"] ?? tenant.HSM_COMPANY_ID ?? "";
if (!companyId) usage("--apply needs --company-id or --tenant-env");
if (!values["allow-remote"]) assertLoopbackApi(values.api);
const principalToken = (
  values["token-file"] ? readFileSync(values["token-file"], "utf8") : (tenant.HSM_PRINCIPAL_TOKEN ?? process.env.HSM_CRM_CAPTURE_TOKEN ?? "")
).trim();
if (!principalToken) usage("--apply needs a principal token: --tenant-env, --token-file, or HSM_CRM_CAPTURE_TOKEN");
const defaultBearerFile = join(homedir(), ".hsmii", "company-os-api.bearer");
// An explicit --api-bearer-file wins; an exported but empty variable does not mask the default file.
const envBearer = process.env.HSM_COMPANY_API_BEARER_TOKEN?.trim() || null;
const bearerFile = values["api-bearer-file"] ?? (envBearer || !existsSync(defaultBearerFile) ? null : defaultBearerFile);
const apiBearer = (bearerFile ? readFileSync(bearerFile, "utf8") : (envBearer ?? "")).trim();

// Never print a credential: report only what is wrong with its shape.
const principalProblem = credentialProblem(principalToken);
if (principalProblem) {
  usage(`the principal token does not look like a token (${principalProblem}). Nothing was written. Re-copy only the one-time token value.`);
}
const bearerProblem = apiBearer ? credentialProblem(apiBearer) : null;
if (bearerProblem) usage(`the API bearer does not look like a token (${bearerProblem}). Nothing was written.`);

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
  if (/company-agent principal/.test(message)) {
    console.error(
      "Deal records accept only a company-agent token. Register an agent (e.g. crm-email-capture), issue it a principal token,\n" +
        "delegate company_os:tasks to it, and pass that token with --token-file. See docs/company-os/CRM_EMAIL_CAPTURE.md.",
    );
  }
  process.exit(1);
}
const failed = results.filter((result) => result.outcome === "error" || result.outcome === "conflict");
for (const result of results) console.log(`${result.outcome.padEnd(10)} ${result.ref}${result.detail ? ` (${result.detail})` : ""}`);
console.log(`\n${results.length - failed.length} ok, ${failed.length} failed.`);
process.exit(failed.length ? 1 : 0);
