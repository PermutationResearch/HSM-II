#!/usr/bin/env node
/**
 * eval_principal.mjs — a dedicated Company OS CLI session for the live eval runner.
 *
 * The eval runner (evaluate_turn.py, golden_loop.py) creates tasks and drives
 * agent-chat for one company. It gets its own CLI device session, separate
 * from your `companyos` login, so refresh-token rotation in one never revokes
 * the other. A human approves the device code once; after that the session
 * refreshes itself: 1-hour access tokens, rotating refresh tokens.
 *
 *   node scripts/meta-harness/eval_principal.mjs login --company <uuid|slug>
 *   node scripts/meta-harness/eval_principal.mjs status
 *   node scripts/meta-harness/eval_principal.mjs access    # JSON for company_os_eval_auth.py
 *   node scripts/meta-harness/eval_principal.mjs logout
 *
 * Store: $HSM_EVAL_PRINCIPAL_HOME/cli-refresh.json, default
 * ${HSMII_HOME:-~/.hsmii}/eval-runner (directory 0700, file 0600).
 * Uses the built Company OS MCP server CLI auth
 * (npm --prefix services/company-os-mcp-server run build), or the dist
 * directory named by HSM_COMPANY_OS_MCP_DIST.
 */
import { mkdirSync, readFileSync, statSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const repoRoot = resolve(fileURLToPath(new URL("../..", import.meta.url)));
const authHome = process.env.HSMII_HOME || join(homedir(), ".hsmii");
const storeDir = process.env.HSM_EVAL_PRINCIPAL_HOME || join(authHome, "eval-runner");
const distDir = process.env.HSM_COMPANY_OS_MCP_DIST || join(repoRoot, "services/company-os-mcp-server/dist");
const hsmBase = (process.env.HSM_URL || process.env.HSM_CONSOLE_URL || "http://127.0.0.1:3847").replace(/\/+$/, "");
const bearerFile = process.env.HSM_COMPANY_API_BEARER_FILE || join(authHome, "company-os-api.bearer");

function fail(message) {
  process.stderr.write(`eval_principal: ${message}\n`);
  process.exit(2);
}

function readPrivate(path) {
  let stat;
  try {
    stat = statSync(path);
  } catch {
    fail(`missing ${path}; start Company OS (bash scripts/company-os-up.sh) so it writes the host bearer`);
  }
  if (!stat.isFile() || (stat.mode & 0o077) !== 0) fail(`${path} must be a regular file with mode 0600`);
  return readFileSync(path, "utf8").trim();
}

function flag(args, name) {
  const i = args.indexOf(`--${name}`);
  return i >= 0 ? args[i + 1] : undefined;
}

let cliAuth;
try {
  cliAuth = await import(pathToFileURL(join(distDir, "cli-auth.js")).href);
} catch (error) {
  fail(`cannot load ${distDir}/cli-auth.js (${error.message}); run npm --prefix services/company-os-mcp-server run build`);
}

const auth = new cliAuth.CompanyOsCliAuth({
  credentialStore: new cliAuth.PrivateFileCredentialStore(join(storeDir, "cli-refresh.json")),
  browserAuthorization: {
    authorize() {
      throw new Error("the eval principal signs in with the device flow only");
    },
  },
  onDeviceCode: (url, code) => {
    process.stderr.write(`Approve the eval runner as an owner or admin:\n  ${url}\n  code: ${code}\n`);
  },
});

const [command, ...args] = process.argv.slice(2);
try {
  let result;
  if (command === "login") {
    const company = flag(args, "company");
    if (!company) fail("login needs --company <uuid|slug>");
    mkdirSync(storeDir, { recursive: true, mode: 0o700 });
    result = await auth.loginDevice({ company, consoleUrl: flag(args, "console-url"), force: args.includes("--force") });
  } else if (command === "status") {
    result = await auth.status();
  } else if (command === "logout") {
    result = await auth.logout();
  } else if (command === "access") {
    const access = await auth.access({
      requireLocal: true,
      localHost: () => ({ apiBase: hsmBase, bearerToken: readPrivate(bearerFile) }),
    });
    result = {
      access_token: access.accessToken,
      company_id: access.companyId,
      principal: access.principal,
      scopes: access.scopes,
    };
  } else {
    fail("usage: eval_principal.mjs login --company <uuid|slug> | status | access | logout");
  }
  process.stdout.write(`${JSON.stringify(result)}\n`);
} catch (error) {
  fail(error instanceof Error ? error.message : String(error));
}
