#!/usr/bin/env node
// Connect Grok (a grok.com custom connector or the xAI API remote MCP tool) to
// this Mac's Company OS: a dedicated `grok-remote` principal, the remote MCP
// bridge on loopback, and a Tailscale Funnel HTTPS address in front of it.
//
// Grok's principal holds no delegated scopes, so the host refuses its writes
// even if the bridge allowlist is widened. Secrets stay in a 0600 state file
// and are copied to the clipboard, never printed unless --print-token.
//
//   node scripts/company-os-grok.mjs connect     # set up or refresh, then probe
//   node scripts/company-os-grok.mjs status      # bridge, funnel, public probe
//   node scripts/company-os-grok.mjs token       # copy the connector token again
//   node scripts/company-os-grok.mjs rotate      # new connector token and credential
//   node scripts/company-os-grok.mjs disconnect [--revoke]
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { closeSync, existsSync, lstatSync, mkdirSync, openSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const ROOT = dirname(dirname(fileURLToPath(import.meta.url)));
const MCP_DIST = join(ROOT, "services/company-os-mcp-server/dist");
const AGENT = "grok-remote";
const PUBLIC_PATH = "/mcp";
const CREDENTIAL_HOURS = 720;
const RENEW_BEFORE_MS = 7 * 24 * 3600 * 1000;

const args = process.argv.slice(2);
const command = args.find((arg) => !arg.startsWith("--")) ?? "connect";
const flag = (name) => args.includes(`--${name}`);
const option = (name, fallback) => {
  const index = args.indexOf(`--${name}`);
  return index >= 0 && args[index + 1] ? args[index + 1] : fallback;
};
const port = Number(option("port", process.env.HSM_COMPANY_OS_REMOTE_MCP_PORT ?? "3850"));
const apiBase = (process.env.HSM_COMPANY_API_BASE ?? "http://127.0.0.1:3847").replace(/\/+$/, "");
const authRoot = process.env.HSM_COMPANY_OS_AUTH_HOME || process.env.HSMII_HOME || join(homedir(), ".hsmii");
const stateDir = join(authRoot, "remote-agents", "grok");
const pidFile = join(stateDir, "bridge.pid");
const logFile = join(stateDir, "bridge.log");

function fail(message) {
  console.error(`error: ${message}`);
  process.exit(1);
}

/** Read a credential file only if it is a regular, non-symlink, 0600 file. */
function readPrivate(path, label) {
  let stat;
  try {
    stat = lstatSync(path);
  } catch {
    fail(`${label} is missing: ${path}`);
  }
  if (!stat.isFile() || stat.isSymbolicLink()) fail(`${label} must be a regular file: ${path}`);
  if ((stat.mode & 0o077) !== 0) fail(`${label} must have mode 600: ${path}`);
  return readFileSync(path, "utf8");
}

function writePrivate(path, text) {
  mkdirSync(dirname(path), { recursive: true, mode: 0o700 });
  const temp = `${path}.${process.pid}.tmp`;
  writeFileSync(temp, text, { mode: 0o600, flag: "wx" });
  renameSync(temp, path);
}

function parseEnv(text) {
  const values = {};
  for (const line of text.split("\n")) {
    const at = line.indexOf("=");
    if (at > 0) values[line.slice(0, at).trim()] = line.slice(at + 1).trim();
  }
  return values;
}

/**
 * The active company's private binding. The TypeScript reader needs no Cargo
 * build, so it works while another session holds the build queue; the typed
 * resolver is the fallback when no active-company selection exists.
 */
async function ownerBinding() {
  requireDist("active-company-binding.js");
  const { readActiveCompanyBinding } = await import(
    pathToFileURL(join(MCP_DIST, "active-company-binding.js")).href
  );
  let active = readActiveCompanyBinding({ ...process.env, HSM_COMPANY_OS_AUTH_HOME: authRoot });
  if (!active) {
    const path = execFileSync("bash", [join(ROOT, "scripts/company-os-resolve-binding.sh")], {
      encoding: "utf8",
    }).trim();
    const binding = parseEnv(readPrivate(path, "Company OS company binding"));
    if (!/^[0-9a-f-]{36}$/i.test(binding.HSM_COMPANY_ID ?? "") || !binding.HSM_PRINCIPAL_TOKEN) {
      fail(`Company OS company binding is incomplete: ${path}`);
    }
    active = { companyId: binding.HSM_COMPANY_ID.toLowerCase(), principalToken: binding.HSM_PRINCIPAL_TOKEN };
  }
  const bearerPath = process.env.HSM_COMPANY_API_BEARER_FILE ?? join(authRoot, "company-os-api.bearer");
  const bearer = existsSync(bearerPath) ? readPrivate(bearerPath, "Company OS API bearer").trim() : undefined;
  return { companyId: active.companyId, ownerToken: active.principalToken, bearer };
}

function requireDist(file) {
  if (!existsSync(join(MCP_DIST, file))) {
    fail("build the MCP server first: npm --prefix services/company-os-mcp-server run build");
  }
}

const statePath = (companyId) => join(stateDir, `${companyId}.json`);

function loadState(companyId) {
  const path = statePath(companyId);
  return existsSync(path) ? JSON.parse(readPrivate(path, "Grok connector state")) : undefined;
}

async function ownerClient(owner) {
  requireDist("client.js");
  const { CompanyOsMcpClient, CompanyOsMcpApiError } = await import(pathToFileURL(join(MCP_DIST, "client.js")).href);
  const client = new CompanyOsMcpClient({
    apiBase,
    bearerToken: owner.bearer,
    principalToken: owner.ownerToken,
    principalCompanyId: owner.companyId,
    actor: "owner",
  });
  return { client, CompanyOsMcpApiError };
}

async function ensureAgent(client, companyId) {
  const base = `/api/company/companies/${companyId}`;
  const listed = await client.get(`${base}/agents`, { principalCompanyId: companyId });
  const agents = Array.isArray(listed) ? listed : listed?.agents ?? [];
  if (agents.some((agent) => agent?.name === AGENT)) return;
  await client.post(
    `${base}/agents`,
    {
      name: AGENT,
      role: "worker",
      title: "Grok (remote MCP connector)",
      capabilities: "company_os_mcp",
      adapter_type: "grok",
      adapter_config: { company_os: { transport: "remote_mcp", managed: true } },
    },
    { principalCompanyId: companyId },
  );
}

/** Mint (or renew) Grok's own credential and the connector token Grok presents. */
async function ensureCredentials(owner, { rotate = false } = {}) {
  const previous = loadState(owner.companyId);
  const fresh =
    previous?.principal_token &&
    Date.parse(previous.expires_at) - Date.now() > RENEW_BEFORE_MS &&
    !rotate;
  if (fresh) return previous;

  const { client } = await ownerClient(owner);
  await ensureAgent(client, owner.companyId);
  const issued = await client.post(
    `/api/company/companies/${owner.companyId}/work-packages/principal-tokens`,
    { principal: AGENT, expires_in_hours: CREDENTIAL_HOURS, actor: "owner" },
    { principalCompanyId: owner.companyId },
  );
  if (!issued?.token || !issued?.token_id) fail("Company OS did not return a credential for grok-remote");
  const state = {
    schema: "hsm.company_os.grok_connector.v1",
    company_id: owner.companyId,
    principal: AGENT,
    principal_token: issued.token,
    credential_id: issued.token_id,
    expires_at: issued.expires_at,
    connector_token:
      previous?.connector_token && !rotate ? previous.connector_token : randomBytes(32).toString("base64url"),
  };
  writePrivate(statePath(owner.companyId), `${JSON.stringify(state, null, 2)}\n`);
  if (previous?.credential_id) await revokeCredential(client, owner.companyId, previous.credential_id);
  return state;
}

async function revokeCredential(client, companyId, credentialId) {
  try {
    await client.post(
      `/api/company/companies/${companyId}/work-packages/principal-tokens/${encodeURIComponent(credentialId)}/revoke`,
      { actor: "owner", reason: "grok connector credential replaced" },
      { principalCompanyId: companyId },
    );
  } catch (error) {
    console.error(`warning: could not revoke old grok-remote credential ${credentialId}: ${error.message}`);
  }
}

function tailnetHost() {
  let status;
  try {
    status = JSON.parse(execFileSync("tailscale", ["status", "--json"], { encoding: "utf8" }));
  } catch {
    fail("Tailscale is not running. Install it, run `tailscale up`, then retry.");
  }
  const host = status?.Self?.DNSName?.replace(/\.$/, "");
  if (status?.BackendState !== "Running" || !host) fail("Tailscale is not connected; run `tailscale up`.");
  return host;
}

function bridgePid() {
  if (!existsSync(pidFile)) return undefined;
  const pid = Number(readFileSync(pidFile, "utf8").trim());
  try {
    process.kill(pid, 0);
    return pid;
  } catch {
    return undefined;
  }
}

function stopBridge() {
  const pid = bridgePid();
  if (pid) process.kill(pid, "SIGTERM");
  return pid;
}

async function localHealthy() {
  try {
    return (await fetch(`http://127.0.0.1:${port}/healthz`, { signal: AbortSignal.timeout(2000) })).ok;
  } catch {
    return false;
  }
}

async function startBridge(owner, state, host) {
  requireDist("http-mcp-server.js");
  const entry = join(MCP_DIST, "http-mcp-server.js");
  if (stopBridge()) await new Promise((done) => setTimeout(done, 500));
  if (await localHealthy()) fail(`port ${port} is already serving something else; pass --port N`);

  const env = Object.fromEntries(
    Object.entries(process.env).filter(
      ([key]) =>
        !key.startsWith("HSM_COMPANY_OS_REMOTE_MCP_") &&
        !key.startsWith("HSM_COMPANY_PRINCIPAL") &&
        key !== "HSM_PRINCIPAL_TOKEN" &&
        key !== "HSM_COMPANY_MCP_APPROVAL_MODE",
    ),
  );
  Object.assign(env, {
    HSM_COMPANY_API_BASE: apiBase,
    HSM_COMPANY_ID: owner.companyId,
    HSM_COMPANY_PRINCIPAL_COMPANY_ID: owner.companyId,
    HSM_COMPANY_PRINCIPAL_TOKEN: state.principal_token,
    HSM_COMPANY_TASK_ACTOR: AGENT,
    HSM_COMPANY_OS_REMOTE_MCP_TOKEN: state.connector_token,
    HSM_COMPANY_OS_REMOTE_MCP_HOST: "127.0.0.1",
    HSM_COMPANY_OS_REMOTE_MCP_PORT: String(port),
    HSM_COMPANY_OS_REMOTE_MCP_PATH: PUBLIC_PATH,
    HSM_COMPANY_OS_REMOTE_MCP_ALLOWED_HOSTS: [host, `127.0.0.1:${port}`, `localhost:${port}`].join(","),
  });
  if (owner.bearer) env.HSM_COMPANY_API_BEARER_TOKEN = owner.bearer;

  mkdirSync(stateDir, { recursive: true, mode: 0o700 });
  const log = openSync(logFile, "a", 0o600);
  const child = spawn(process.execPath, [entry], { detached: true, stdio: ["ignore", log, log], env });
  closeSync(log);
  child.unref();
  writePrivate(pidFile, `${child.pid}\n`);
  for (let attempt = 0; attempt < 30; attempt += 1) {
    if (await localHealthy()) return;
    if (!bridgePid()) break;
    await new Promise((done) => setTimeout(done, 500));
  }
  fail(`the bridge did not start; see ${logFile}`);
}

function funnel(on) {
  const target = on ? [`http://127.0.0.1:${port}${PUBLIC_PATH}`] : ["off"];
  const result = spawnSync(
    "tailscale",
    ["funnel", "--bg", "--yes", "--https=443", `--set-path=${PUBLIC_PATH}`, ...target],
    { encoding: "utf8" },
  );
  if (result.status !== 0 && on) {
    fail(`tailscale funnel failed: ${(result.stderr || result.stdout).trim()}`);
  }
}

/** One JSON-RPC exchange over Streamable HTTP; returns the parsed message. */
async function rpc(url, token, sessionId, message) {
  const response = await fetch(url, {
    method: "POST",
    headers: {
      accept: "application/json, text/event-stream",
      "content-type": "application/json",
      ...(token ? { authorization: `Bearer ${token}` } : {}),
      ...(sessionId ? { "mcp-session-id": sessionId } : {}),
    },
    body: JSON.stringify(message),
    signal: AbortSignal.timeout(30_000),
  });
  const text = await response.text();
  let body;
  if (response.headers.get("content-type")?.includes("text/event-stream")) {
    const data = text.split("\n").filter((line) => line.startsWith("data:")).pop();
    body = data ? JSON.parse(data.slice(5)) : undefined;
  } else if (text) {
    body = JSON.parse(text);
  }
  return { status: response.status, sessionId: response.headers.get("mcp-session-id") ?? sessionId, body };
}

/** What Grok does on connect: refuse no token, initialize, list tools, read health. */
async function probe(url, token) {
  const anonymous = await rpc(url, undefined, undefined, { jsonrpc: "2.0", id: 0, method: "ping" });
  if (anonymous.status !== 401) throw new Error(`a request without the token got HTTP ${anonymous.status}, not 401`);
  const init = await rpc(url, token, undefined, {
    jsonrpc: "2.0",
    id: 1,
    method: "initialize",
    params: {
      protocolVersion: "2025-06-18",
      capabilities: {},
      clientInfo: { name: "company-os-grok-probe", version: "1" },
    },
  });
  if (init.status !== 200 || !init.sessionId) throw new Error(`initialize failed with HTTP ${init.status}`);
  await rpc(url, token, init.sessionId, { jsonrpc: "2.0", method: "notifications/initialized" });
  const listed = await rpc(url, token, init.sessionId, { jsonrpc: "2.0", id: 2, method: "tools/list" });
  const tools = listed.body?.result?.tools?.map((tool) => tool.name) ?? [];
  const health = await rpc(url, token, init.sessionId, {
    jsonrpc: "2.0",
    id: 3,
    method: "tools/call",
    params: { name: "company_os_health", arguments: {} },
  });
  const healthy = health.status === 200 && health.body?.result && !health.body.result.isError;
  await fetch(url, {
    method: "DELETE",
    headers: { authorization: `Bearer ${token}`, "mcp-session-id": init.sessionId },
  }).catch(() => {});
  return { tools, healthy, healthText: health.body?.result?.content?.[0]?.text?.slice(0, 300) };
}

function copyToClipboard(text) {
  return spawnSync("pbcopy", { input: text }).status === 0;
}

function printConnection(url, state, tools) {
  const copied = copyToClipboard(state.connector_token);
  console.log(`
Grok can reach Company OS (read-only, as ${AGENT}).

  Server URL   ${url}
  Token        ${flag("print-token") ? state.connector_token : copied ? "copied to the clipboard" : "run with --print-token to show it"}
  Tools        ${tools.length} read-only: ${tools.join(", ")}
  Credential   expires ${state.expires_at}; rerun connect to renew

grok.com     Connectors > New Connector > Custom. Server URL above; send the token
             as the header  Authorization: Bearer <token>
xAI API      {"type": "mcp", "server_label": "company_os", "server_url": "${url}",
              "authorization": "Bearer <token>"}

Copy the token again:  node scripts/company-os-grok.mjs token
Turn it off:           node scripts/company-os-grok.mjs disconnect
This Mac must stay awake and online, with Company OS running, for Grok to connect.`);
}

async function connect({ rotate = false } = {}) {
  const owner = await ownerBinding();
  const state = await ensureCredentials(owner, { rotate });
  const host = tailnetHost();
  await startBridge(owner, state, host);
  funnel(true);
  const url = `https://${host}${PUBLIC_PATH}`;
  let result;
  try {
    result = await probe(url, state.connector_token);
  } catch (error) {
    fail(`the public endpoint did not answer like Grok expects: ${error.message}. Bridge log: ${logFile}`);
  }
  if (!result.healthy) {
    fail(`connected, but company_os_health failed through the bridge: ${result.healthText ?? "no result"}`);
  }
  printConnection(url, state, result.tools);
}

async function status() {
  const owner = await ownerBinding();
  const state = loadState(owner.companyId);
  const host = tailnetHost();
  const url = `https://${host}${PUBLIC_PATH}`;
  const funnelText = spawnSync("tailscale", ["funnel", "status"], { encoding: "utf8" }).stdout ?? "";
  console.log(`Credential   ${state ? `${AGENT}, expires ${state.expires_at}` : "none (run connect)"}`);
  console.log(`Bridge       ${bridgePid() ? `running (pid ${bridgePid()})` : "stopped"}, local health ${(await localHealthy()) ? "ok" : "down"}`);
  console.log(`Funnel       ${funnelText.includes(`${PUBLIC_PATH} proxy http://127.0.0.1:${port}`) ? url : "off"}`);
  if (state && bridgePid()) {
    try {
      const result = await probe(url, state.connector_token);
      console.log(`Public probe ${result.healthy ? "ok" : "health call failed"}, ${result.tools.length} tools`);
    } catch (error) {
      console.log(`Public probe failed: ${error.message}`);
      process.exitCode = 1;
    }
  }
}

async function disconnect() {
  funnel(false);
  const pid = stopBridge();
  console.log(`Funnel path ${PUBLIC_PATH} off; bridge ${pid ? `stopped (pid ${pid})` : "was not running"}.`);
  if (flag("revoke")) {
    const owner = await ownerBinding();
    const state = loadState(owner.companyId);
    if (state?.credential_id) {
      const { client } = await ownerClient(owner);
      await revokeCredential(client, owner.companyId, state.credential_id);
      writePrivate(statePath(owner.companyId), `${JSON.stringify({ ...state, principal_token: null, connector_token: null, revoked_at: new Date().toISOString() }, null, 2)}\n`);
      console.log(`Revoked ${AGENT} credential ${state.credential_id}; the old connector token no longer works.`);
    }
  }
}

async function token() {
  const owner = await ownerBinding();
  const state = loadState(owner.companyId);
  if (!state?.connector_token) fail("no connector token yet; run connect");
  if (flag("print-token")) console.log(state.connector_token);
  else console.log(copyToClipboard(state.connector_token) ? "Connector token copied to the clipboard." : "pbcopy failed; rerun with --print-token");
}

const commands = { connect: () => connect(), rotate: () => connect({ rotate: true }), status, disconnect, token };
if (!commands[command] || flag("help")) {
  console.log("usage: node scripts/company-os-grok.mjs connect|status|token|rotate|disconnect [--revoke] [--port N] [--print-token]");
  process.exit(commands[command] ? 0 : 2);
}
try {
  await commands[command]();
} catch (error) {
  fail(error?.message ?? String(error));
}
