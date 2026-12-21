#!/usr/bin/env node
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createPrivateKey, createPublicKey, timingSafeEqual } from "node:crypto";
import { existsSync, lstatSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import {verifyOperatingLedger} from './verify-ledger.mjs';
import {assertCandidateContract, assertFullVerification} from './verification-contract.mjs';

const ORIGINAL = "/Users/cno/hyper-stigmergic-morphogenesisII";
const CANDIDATE = "/Users/cno/.company-os-desktop/integration/zeron-admission-ui-01a13466-C5";
const CODE = path.join(CANDIDATE, "checkout");
const TREE = "b108ff48856cdc253a8b63774a7cf7fbe08f905b";
const USER_HOME = "/Users/cno";
const STATE = path.join(USER_HOME, ".hsmii");
const TARGET = path.join(USER_HOME, ".company-os-desktop/runtime-target");
const [mode = "--plan", ...extra] = process.argv.slice(2);
assert.ok(["--plan", "--apply"].includes(mode) && extra.length === 0, "usage: prepare-runtime-config.mjs [--plan|--apply]");
const DBS = ["HSM_COMPANY_OS_DATABASE_URL", "HSM_COMPANY_OS_EXECUTOR_DATABASE_URL", "HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL", "HSM_COMPANY_OS_READ_ONLY_DATABASE_URL"];
const FILES = {
  HSM_COMPANY_API_BEARER_FILE: "company-os-api.bearer",
  HSM_RUN_CAPABILITY_SIGNING_KEY_FILE: "company-os-run-capability-signing.key",
  HSM_RUN_CAPABILITY_VERIFYING_KEY_FILE: "company-os-run-capability-signing.pub",
  HSM_COMPANY_CREDENTIALS_KEY_FILE: "company-credentials.key",
};
const INLINE = ["HSM_COMPANY_API_BEARER_TOKEN", "HSM_COMPANY_API_TOKEN", "HSM_RUN_CAPABILITY_SIGNING_KEY", "HSM_RUN_CAPABILITY_VERIFYING_KEY", "HSM_COMPANY_CREDENTIALS_KEY"];
const NAMES = new Set([...DBS, ...Object.keys(FILES), ...INLINE, "HSMII_HOME", "HSM_COMPANY_OS_AUTH_HOME", "HSM_COMPANY_OS_STATE_HOME", "HSM_RTK_RECALL_DB"]);
const warnings = [];
const blockers = [];
function owned(file, kind, modes) {
  assert.ok(path.isAbsolute(file), "configured path must be absolute");
  const stat = lstatSync(file);
  assert.ok(!stat.isSymbolicLink() && stat.uid === process.getuid(), `configured ${kind} must be owned and not a symlink: ${file}`);
  assert.ok(kind === "directory" ? stat.isDirectory() : stat.isFile(), `configured ${kind} has wrong type: ${file}`);
  const mode = stat.mode & 0o777;
  if (modes) assert.ok(modes.includes(mode), `configured ${kind} has unsafe permissions: ${file}`);
  return { path: file, ownerMatches: true, mode: mode.toString(8), type: kind };
}
function literal(raw, key, env) {
  let value = raw.trim();
  if (value.startsWith("'")) {
    assert.ok(/^'[^']*'\s*(?:#.*)?$/.test(value), `unsupported shell expression for ${key}`);
    return value.slice(1, value.lastIndexOf("'"));
  }
  if (value.startsWith('"')) {
    assert.ok(/^"[^"`\\]*"\s*(?:#.*)?$/.test(value), `unsupported shell expression for ${key}`);
    value = value.slice(1, value.lastIndexOf('"'));
  } else {
    value = value.replace(/\s+#.*$/, "");
    assert.ok(!/[\s`\\;'"<>|&]/.test(value), `unsupported shell expression for ${key}`);
  }
  value = value.replace(/\$\{([A-Z][A-Z0-9_]*)\}|\$([A-Z][A-Z0-9_]*)/g, (_, a, b) => {
    const name = a || b;
    assert.ok(Object.hasOwn(env, name), `unresolved configuration reference for ${key}: ${name}`);
    return env[name];
  });
  assert.ok(!/[\x00\r\n$`]/.test(value), `unsupported dynamic value for ${key}`);
  return value;
}
const settings = { HOME: USER_HOME };
const sourceFiles = [];
for (const relative of [".env", "web/company-console/.env.local", ".env.br-bv.local"]) {
  const file = path.join(ORIGINAL, relative);
  if (!existsSync(file)) continue;
  sourceFiles.push(owned(file, "file", [0o400, 0o600]));
  for (const line of readFileSync(file, "utf8").split("\n")) {
    const match = line.match(/^\s*(?:export\s+)?([A-Z][A-Z0-9_]*)=(.*)$/);
    if (!match || !NAMES.has(match[1])) continue;
    settings[match[1]] = literal(match[2], match[1], settings);
  }
}
assert.equal(settings.HSMII_HOME, STATE, "existing API state home must match the reviewed ~/.hsmii selection");
for (const key of ["HSM_COMPANY_OS_AUTH_HOME", "HSM_COMPANY_OS_STATE_HOME"]) {
  assert.ok(!settings[key] || settings[key] === STATE, `existing ${key} differs from reviewed state home`);
}
const stateInfo = owned(STATE, "directory");
const files = {};
for (const [key, basename] of Object.entries(FILES)) {
  const file = settings[key] || path.join(STATE, basename);
  try { files[key] = owned(file, "file", [0o600]); }
  catch (error) { blockers.push(error.message); }
}
function material(value) {
  const text = value.trim();
  assert.ok(text.startsWith("base64:"), "issuer material must use base64 encoding");
  const bytes = Buffer.from(text.slice(7), "base64");
  assert.ok(bytes.length === 32 && bytes.toString("base64") === text.slice(7), "issuer material must contain exactly 32 bytes");
  return bytes;
}
let signingPair = false;
if (files.HSM_RUN_CAPABILITY_SIGNING_KEY_FILE && files.HSM_RUN_CAPABILITY_VERIFYING_KEY_FILE) {
  try {
    const seed = material(readFileSync(files.HSM_RUN_CAPABILITY_SIGNING_KEY_FILE.path, "utf8"));
    const pub = material(readFileSync(files.HSM_RUN_CAPABILITY_VERIFYING_KEY_FILE.path, "utf8"));
    const key = createPrivateKey({ key: Buffer.concat([Buffer.from("302e020100300506032b657004220420", "hex"), seed]), format: "der", type: "pkcs8" });
    const expected = Buffer.from(createPublicKey(key).export({ format: "jwk" }).x, "base64url");
    signingPair = timingSafeEqual(expected, pub);
    assert.ok(signingPair, "existing signing/public files do not match");
  } catch (error) { blockers.push(error.message); }
}
const inlineCorrespondence = {};
const fileForInline = {
  HSM_COMPANY_API_BEARER_TOKEN: "HSM_COMPANY_API_BEARER_FILE", HSM_COMPANY_API_TOKEN: "HSM_COMPANY_API_BEARER_FILE",
  HSM_RUN_CAPABILITY_SIGNING_KEY: "HSM_RUN_CAPABILITY_SIGNING_KEY_FILE", HSM_RUN_CAPABILITY_VERIFYING_KEY: "HSM_RUN_CAPABILITY_VERIFYING_KEY_FILE",
  HSM_COMPANY_CREDENTIALS_KEY: "HSM_COMPANY_CREDENTIALS_KEY_FILE",
};
for (const key of INLINE) {
  if (!settings[key]) { inlineCorrespondence[key] = "absent"; continue; }
  const file = files[fileForInline[key]]?.path;
  const matches = file && settings[key].trim() === readFileSync(file, "utf8").trim();
  const transport = ["HSM_COMPANY_API_BEARER_TOKEN", "HSM_COMPANY_API_TOKEN"].includes(key);
  inlineCorrespondence[key] = matches ? "matches existing file; omitted from new config"
    : transport ? "stale inline value; launcher replaces it from retained bearer file; omitted"
    : "BLOCKED: not matched to existing file";
  if (!matches && transport) warnings.push(`${key} differs from retained file; company-os-local-auth.sh overwrites it before launch; confirm effective live PID environment at cutover`);
  if (!matches && !transport) blockers.push(`${key} is inline and does not match the retained file`);
}
if (files.HSM_COMPANY_API_BEARER_FILE) {
  if (!readFileSync(files.HSM_COMPANY_API_BEARER_FILE.path, "utf8").trim()) blockers.push("existing transport bearer file is empty");
}
if (files.HSM_COMPANY_CREDENTIALS_KEY_FILE) {
  try { material(readFileSync(files.HSM_COMPANY_CREDENTIALS_KEY_FILE.path, "utf8")); } catch (error) { blockers.push(`credential envelope file: ${error.message}`); }
}
const dbFacts = {};
const logins = new Set();
const expectedLogins = ["company_runtime_login", "company_executor_login", "company_reconciler_login", "company_readonly_login"];
for (const key of DBS) {
  try {
    assert.ok(settings[key], `${key} is not configured in the reviewed source env files`);
    const url = new URL(settings[key]);
    assert.ok(["postgres:", "postgresql:"].includes(url.protocol), `${key} must be a PostgreSQL URL`);
    assert.equal(url.hostname, "127.0.0.1", `${key} must retain the reviewed local operating database`);
    assert.equal(url.port || "5432", "5432", `${key} operating port changed`);
    assert.equal(decodeURIComponent(url.pathname.slice(1)), "hsm_company_os", `${key} operating database changed`);
    assert.equal(decodeURIComponent(url.username), expectedLogins[DBS.indexOf(key)], `${key} operating lane login changed`);
    const identity = `${url.hostname}:${url.port || "5432"}${url.pathname}`;
    assert.ok(!Object.values(dbFacts).some(item => item.login === decodeURIComponent(url.username)), "runtime lane login identities must be distinct");
    dbFacts[key] = { configured: true, local: true, login: decodeURIComponent(url.username), identity, password: "redacted" };
    logins.add(url.username);
  } catch (error) { blockers.push(error.message); }
}
assert.ok(logins.size <= 4);
if (Object.keys(dbFacts).length === 4 && new Set(Object.values(dbFacts).map(item => item.identity)).size !== 1) blockers.push("runtime database lanes must point to the same database");
const runtimeBinary = path.join(TARGET, "debug/hsm_console");
let runtimeInfo;
try {
  owned(TARGET, "directory"); runtimeInfo = owned(runtimeBinary, "file");
  assert.ok((lstatSync(runtimeBinary).mode & 0o111) !== 0, "existing runtime target API binary must be executable");
} catch (error) { blockers.push(error.message); }
owned(path.join(CANDIDATE, "candidate.json"), "file", [0o400, 0o600]);
const manifest = JSON.parse(readFileSync(path.join(CANDIDATE, "candidate.json"), "utf8"));
assertCandidateContract(manifest);
assert.equal(manifest.schema, "hsm.integration_candidate.v1");
assert.equal(manifest.tree, TREE, "candidate must be the final reviewed C1–C9 tree");
// These comparisons are read-only: write-tree may need an index lock even
// when it leaves the tree unchanged. Prepared candidates have staged picks.
execFileSync("git", ["diff", "--quiet"], { cwd: CODE });
execFileSync("git", ["diff", "--cached", "--quiet", TREE], { cwd: CODE });
assert.equal(execFileSync("git", ["rev-parse", "HEAD"], { cwd: CODE, encoding: "utf8" }).trim(), manifest.base);
const cachedOrigin = "620af442047f0ec55d92662dff030c8c1ad85940";
const originEntries = execFileSync("git", ["ls-tree", "-r", cachedOrigin, "--", "migrations"], { cwd: CODE, encoding: "utf8" });
const indexEntries = execFileSync("git", ["ls-files", "--stage", "--", "migrations"], { cwd: CODE, encoding: "utf8" });
const originBlobs = new Map(originEntries.trim().split("\n").map(line => {
  const match = line.match(/^\d+ blob ([0-9a-f]+)\t(.+)$/); return match ? [match[2], match[1]] : ["", ""];
}));
const equality = { cachedOrigin, publicationRefreshed: false, sameSqlFiles: 0, changedSqlFiles: [], absentSqlFiles: [] };
for (const line of indexEntries.trim().split("\n")) {
  const match = line.match(/^\d+ ([0-9a-f]+) 0\t(migrations\/[0-9]+.*\.sql)$/);
  if (!match) continue;
  if (!originBlobs.has(match[2])) equality.absentSqlFiles.push(match[2]);
  else if (originBlobs.get(match[2]) !== match[1]) equality.changedSqlFiles.push(match[2]);
  else equality.sameSqlFiles++;
}
assert.equal(equality.sameSqlFiles, 492);
assert.deepEqual(equality.changedSqlFiles, []);
assert.deepEqual(equality.absentSqlFiles.map(file => path.basename(file).split("_")[0]).sort(), ["20261013010000", "20261013110000"]);
const migrationAllowlist = "20261013010000,20261013110000";
const configured = {
  ...Object.fromEntries(DBS.filter(key => settings[key]).map(key => [key, settings[key]])),
  HSM_COMPANY_OS_MIGRATION_DATABASE_URL: "", HSM_COMPANY_OS_AUTO_MIGRATE: "0",
  HSM_COMPANY_OS_AUTH_HOME: STATE, HSM_COMPANY_OS_STATE_HOME: STATE,
  ...Object.fromEntries(Object.entries(files).map(([key, info]) => [key, info.path])),
  HSM_COMPANY_OS_SKIP_BUILD: "1", HSM_COMPANY_OS_RUNTIME_TARGET_DIR: TARGET, CARGO_TARGET_DIR: TARGET,
  HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS: migrationAllowlist,
  COMPANY_OS_BROKER_ENV_FILE: path.join(ORIGINAL, ".env"),
};
if (settings.HSM_RTK_RECALL_DB) configured.HSM_RTK_RECALL_DB = settings.HSM_RTK_RECALL_DB;
const destination = path.join(CODE, ".env");
assert.equal(execFileSync("git", ["check-ignore", ".env"], { cwd: CODE, encoding: "utf8" }).trim(), ".env", "operational configuration must stay ignored, outside committed source");
for (const relative of ["web/company-console/.env.local", ".env.br-bv.local"]) {
  if (existsSync(path.join(CODE, relative))) blockers.push(`candidate has unexpected overriding environment file: ${relative}`);
}
const verificationPath = path.join(CANDIDATE, "verification.json");
let verification;
if (existsSync(verificationPath)) verification = JSON.parse(readFileSync(verificationPath, "utf8"));
const ledgerPath = path.join(path.dirname(new URL(import.meta.url).pathname), "operating-ledger-after.json");
const beforePath = path.join(path.dirname(new URL(import.meta.url).pathname), "operating-ledger-before.json");
let beforeProof;
if (existsSync(beforePath)) {
  owned(beforePath,"file",[0o400,0o600]);
  beforeProof=verifyOperatingLedger(JSON.parse(readFileSync(beforePath,"utf8")),manifest.baseline,493);
}
let operatingLedger;
let ledgerReady = false;
if (existsSync(ledgerPath)) {
  owned(ledgerPath, "file", [0o400, 0o600]);
  operatingLedger = JSON.parse(readFileSync(ledgerPath, "utf8"));
  verifyOperatingLedger(operatingLedger,manifest.migrations,494);
  ledgerReady = true;
}
const receipt = {
  schema: "zeron.private_rollout_config_plan.v1", action: mode, expectedTree: TREE,
  codeRoot: CODE, destination, destinationAbsent: !existsSync(destination),
  providerConfigReference: {path: path.join(ORIGINAL, ".env"), inlineProviderSecretsCopied: false, authorityImported: false},
  sourceFiles, stateHome: stateInfo, files, signingPairMatches: signingPair,
  inlineCorrespondence, databaseLanes: dbFacts, migrationOwnerUrl: "explicitly empty; never read or copied",
  autoMigrate: false, migrationAllowlist, cachedMigrationBlobEquality: equality,
  operatingLedgerReceipt: {before:{path:beforePath,proof:beforeProof},after:{path:ledgerPath,present:Boolean(operatingLedger),completeAndMatching:ledgerReady}}, runtimeBinary: runtimeInfo,
  configKeys: Object.keys(configured), verificationStatus: verification?.status ?? "absent",
  blockers, warnings, operatingStateModified: false,
};
if (mode === "--apply") {
  assert.equal(blockers.length, 0, "existing runtime settings have unresolved blockers; inspect --plan");
  owned(verificationPath, "file", [0o400, 0o600]);
  assertFullVerification(verification,manifest);
  assert.equal(verification.schema, "hsm.integration_verification.v1");
  assert.equal(verification.status, "integration_verified", "full final candidate integration verification is required");
  assert.equal(verification.tree, TREE, "verification receipt must match the final C1–C9 tree");
  assert.equal(verification.base, manifest.base);
  assert.deepEqual(verification.picks, manifest.picks);
  assert.ok(verification.finished_at && verification.gates.length > 0 && verification.gates.every(gate => gate.status === "passed"), "every recorded final integration gate must pass");
  assert.ok(ledgerReady, "matching post-forward operating migration ledger receipt is required");
  assert.ok(!existsSync(destination), "candidate .env already exists; refuse replacement");
  // Exclusive creation is the only mutation; no keys, history, DB or app edits.
  const quote = value => "'" + value.replaceAll("'", "'\\''") + "'";
  const content = "# Private matched-release runtime configuration. Generated after full integration verification.\n" + Object.entries(configured).map(([key, value]) => `${key}=${quote(value)}`).join("\n") + "\n";
  writeFileSync(destination, content, { mode: 0o600, flag: "wx" });
  receipt.destinationAbsent = false;
  receipt.operatingStateModified = true;
  receipt.writtenFile = owned(destination, "file", [0o600]);
}
console.log(JSON.stringify(receipt, null, 2));
