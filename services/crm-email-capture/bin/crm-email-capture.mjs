#!/usr/bin/env node
// Capture suggested CRM deals from a synced mailbox.
//
// Dry run (default): prints what would be suggested; writes nothing.
// --apply: writes capture records to Company OS. Needs a Company OS principal
// token with `company_os:tasks`, read from HSM_CRM_CAPTURE_TOKEN or --token-file.

import { readFileSync } from "node:fs";
import { parseArgs } from "node:util";

import { captureDeals } from "../src/capture.mjs";
import { assertLoopbackApi, createCompanyOsClient, syncCaptures } from "../src/company-os-client.mjs";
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
    "allow-remote": { type: "boolean", default: false },
    json: { type: "boolean", default: false },
    help: { type: "boolean", default: false },
  },
});

function usage(message) {
  if (message) console.error(`crm-email-capture: ${message}\n`);
  console.error(`Usage: crm-email-capture --mailops-db <path> --own-address <addr> [--own-address <addr>...]
                         [--since 2026-06-01] [--currency CAD] [--json]
                         [--apply --company-id <uuid> [--api http://127.0.0.1:3847] [--token-file <path>]]`);
  process.exit(message ? 2 : 0);
}

if (values.help) usage();
if (!values["mailops-db"]) usage("--mailops-db is required");
if (values["own-address"].length === 0) usage("at least one --own-address is required (the company's own mailbox)");

const since = values.since || new Date(Date.now() - 180 * 86_400_000).toISOString().slice(0, 10);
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

if (!values["company-id"]) usage("--apply needs --company-id");
if (!values["allow-remote"]) assertLoopbackApi(values.api);
const token = (values["token-file"] ? readFileSync(values["token-file"], "utf8") : (process.env.HSM_CRM_CAPTURE_TOKEN ?? "")).trim();
if (!token) usage("--apply needs a token in HSM_CRM_CAPTURE_TOKEN or --token-file");

const client = createCompanyOsClient({ apiUrl: values.api, token, companyId: values["company-id"] });
const results = await syncCaptures(client, records);
const failed = results.filter((result) => result.outcome === "error" || result.outcome === "conflict");
for (const result of results) console.log(`${result.outcome.padEnd(10)} ${result.ref}${result.detail ? ` (${result.detail})` : ""}`);
console.log(`\n${results.length - failed.length} ok, ${failed.length} failed.`);
process.exit(failed.length ? 1 : 0);
