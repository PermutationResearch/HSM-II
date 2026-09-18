#!/usr/bin/env node
import { lstatSync, readFileSync, statSync } from "node:fs";
import { homedir } from "node:os";

const [command, ...argv] = process.argv.slice(2);
const supported = new Set(["claim", "progress", "complete", "reconcile"]);

function usage(message) {
  if (message) console.error(message);
  console.error("usage: company-os-external-runner <claim|progress|complete|reconcile> --company-id UUID [--run-id UUID --runner-id ID] [options]");
  process.exit(64);
}

if (!supported.has(command)) usage("unsupported or missing command");

const options = {};
for (let index = 0; index < argv.length; index += 2) {
  const name = argv[index];
  const value = argv[index + 1];
  if (!name?.startsWith("--") || value === undefined) usage(`invalid argument near ${name ?? "end of input"}`);
  options[name.slice(2)] = value;
}

const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-8][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/iu;
if (!uuid.test(options["company-id"] ?? "")) usage("--company-id must be a UUID");
if (command !== "reconcile") {
  if (!uuid.test(options["run-id"] ?? "")) usage("--run-id must be a UUID");
  if (!options["runner-id"] || options["runner-id"].length > 128 || /[\0\r\n]/u.test(options["runner-id"])) {
    usage("--runner-id must be a non-empty bounded identifier");
  }
}

function privateBearer() {
  const direct = process.env.HSM_COMPANY_API_BEARER_TOKEN?.trim();
  if (direct) return direct;
  const path = process.env.HSM_COMPANY_API_BEARER_FILE?.trim() || `${homedir()}/.hsmii/company-os-api.bearer`;
  const link = lstatSync(path);
  const metadata = statSync(path);
  if (link.isSymbolicLink() || !metadata.isFile() || (metadata.mode & 0o7777) !== 0o600) {
    throw new Error("Company OS bearer file must be a private regular non-symlink file (0600)");
  }
  const value = readFileSync(path, "utf8").split(/\r?\n/u)[0]?.trim();
  if (!value) throw new Error("Company OS bearer file is empty");
  return value;
}

const principal = process.env.HSM_COMPANY_PRINCIPAL_TOKEN?.trim();
if (!principal) {
  console.error("HSM_COMPANY_PRINCIPAL_TOKEN is required");
  process.exit(78);
}

function readPayloadFile(file) {
  const link = lstatSync(file);
  const metadata = statSync(file);
  if (link.isSymbolicLink() || !metadata.isFile()) {
    throw new Error("payload file must be a regular non-symlink file");
  }
  if (metadata.size > 64 * 1024) {
    throw new Error("payload file exceeds 64 KiB");
  }
  return JSON.parse(readFileSync(file, "utf8"));
}

let body = {};
if (command !== "reconcile") body.runnerId = options["runner-id"];
if (options.message) body.message = options.message;
if (options.summary) body.summary = options.summary;
if (options.error) body.error = options.error;
if (command === "progress") {
  const progress = Number(options.progress);
  if (!Number.isFinite(progress) || progress < 0 || progress > 1) usage("progress requires --progress between 0 and 1");
  body.progress = progress;
}
if (command === "complete") {
  const status = options.status?.toLowerCase();
  if (!new Set(["success", "error", "cancelled"]).has(status)) {
    usage("complete requires --status success, error, or cancelled");
  }
  body.status = status;
}
if (options["payload-file"]) {
  try {
    body.payload = readPayloadFile(options["payload-file"]);
  } catch (error) {
    console.error(`invalid --payload-file: ${error instanceof Error ? error.message : String(error)}`);
    process.exit(64);
  }
}

const baseUrl = (process.env.HSM_COMPANY_OS_URL?.trim() || "http://127.0.0.1:3847").replace(/\/$/u, "");
const companyId = options["company-id"];
const path = command === "reconcile"
  ? `/api/company/companies/${companyId}/external-adapter/reconcile`
  : `/api/company/companies/${companyId}/agent-runs/${options["run-id"]}/external-adapter/${command}`;

try {
  const response = await fetch(`${baseUrl}${path}`, {
    method: "POST",
    headers: {
      Authorization: `Bearer ${privateBearer()}`,
      "content-type": "application/json",
      "x-hsm-principal-token": principal,
    },
    body: JSON.stringify(body),
    signal: AbortSignal.timeout(15_000),
  });
  const text = (await response.text()).slice(0, 64 * 1024);
  if (!response.ok) {
    console.error(`Company OS runner ${command} failed: HTTP ${response.status}${text ? ` ${text}` : ""}`);
    process.exit(1);
  }
  console.log(text || JSON.stringify({ status: "ok" }));
} catch (error) {
  console.error(`Company OS runner ${command} failed: ${error instanceof Error ? error.message : String(error)}`);
  process.exit(1);
}
