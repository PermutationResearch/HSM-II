#!/usr/bin/env node
// Connect Grok (a grok.com custom connector or the xAI API remote MCP tool) to
// this Mac's Company OS: a dedicated `grok-remote` principal, the remote MCP
// bridge on loopback, and a Tailscale Funnel HTTPS address in front of it.
//
// Grok's principal holds no delegated scopes, so the host refuses its writes
// even if the bridge allowlist is widened. Secrets stay in a 0600 state file
// and are copied to the clipboard, never printed unless --print-token.
//
// grok.com custom connectors sign in with OAuth: the bridge is its own issuer
// and a person approves by typing a pairing code from `pair` (pairing-oauth.ts).
//
//   node scripts/company-os-grok.mjs connect     # set up or refresh, then probe
//   node scripts/company-os-grok.mjs pair        # one-time code for grok.com sign-in
//   node scripts/company-os-grok.mjs status      # bridge, funnel, connections, public probe
//   node scripts/company-os-grok.mjs token       # copy the connector token again
//   node scripts/company-os-grok.mjs rotate      # new connector token and credential
//   node scripts/company-os-grok.mjs grant-write [--days 30]  # scoped task writes (see WRITE_TOOLS)
//   node scripts/company-os-grok.mjs revoke-write             # back to read-only, in one command
//   node scripts/company-os-grok.mjs disconnect [--revoke]
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { closeSync, existsSync, lstatSync, mkdirSync, openSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const ROOT = dirname(dirname(fileURLToPath(import.meta.url)));
const MCP_DIST = join(ROOT, "services/company-os-mcp-server/dist");
const AGENT = "grok-remote";
const PUBLIC_PATH = "/mcp";
const CREDENTIAL_HOURS = 720;
/**
 * The owner-approved write scope (2026-10-15): these tools write on Grok's own
 * confirm=true, the bridge caps them (REMOTE_MCP_CONFIRMABLE_WRITE_TOOLS), and
 * the host admits them only under grok-remote's company_os:tasks delegation.
 */
const WRITE_TOOLS = [
  "company_os_create_task",
  "company_os_append_task_evidence",
  "company_os_execute_task",
  "company_os_steer",
  "company_os_set_task_state",
];
const WRITE_SCOPE = "company_os:tasks";
const READ_TOOLS = [
  "company_os_health",
  "company_os_list_companies",
  "company_os_get_company",
  "company_os_get_document_profile",
  "company_os_dashboard",
  "company_os_list_tasks",
  "company_os_get_task",
  "company_os_list_agent_runs",
  "company_os_run_story",
  "company_os_list_run_surfaces",
  "company_os_trace_query",
  "company_os_search_memory",
  "company_os_list_approvals",
  "company_os_show_approval",
  "company_os_verify_task",
  "company_os_verify_run",
];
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
  const ownerFile = option("owner-file", undefined);
  if (ownerFile) {
    // An explicit owner credential (e.g. a device-access recovery file), used
    // for this command only; never copied into the active binding.
    const parsed = JSON.parse(readPrivate(ownerFile, "owner credential file"));
    const companyId = String(parsed.company_id ?? parsed.companyId ?? "").toLowerCase();
    const ownerToken = parsed.principal_token ?? parsed.token;
    if (!/^[0-9a-f-]{36}$/.test(companyId) || typeof ownerToken !== "string" || !ownerToken) {
      fail(`owner credential file lacks a company id and token: ${ownerFile}`);
    }
    const bearerPath = process.env.HSM_COMPANY_API_BEARER_FILE ?? join(authRoot, "company-os-api.bearer");
    const bearer = existsSync(bearerPath) ? readPrivate(bearerPath, "Company OS API bearer").trim() : undefined;
    return { companyId, ownerToken, bearer };
  }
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
const pairingStatePath = (companyId) => join(stateDir, `${companyId}.pairing.json`);
/** grok.com sign-in needs a bridge build that includes pairing-oauth.js. */
const pairingSupported = () => existsSync(join(MCP_DIST, "pairing-oauth.js"));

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

/** A write grant counts only while its delegation has not expired. */
function writeGrantLive(state) {
  return Boolean(state?.write?.delegation_id && Date.parse(state.write.expires_at) > Date.now());
}

function saveState(companyId, state) {
  writePrivate(statePath(companyId), `${JSON.stringify(state, null, 2)}\n`);
}

/** grok-remote's live delegation for the write scope, if one exists. */
async function findWriteDelegation(client, companyId) {
  const listed = await client.get(`/api/company/companies/${companyId}/work-packages/delegations`, {
    principalCompanyId: companyId,
  });
  const rows = Array.isArray(listed) ? listed : listed?.delegations ?? listed?.items ?? [];
  return rows.find(
    (row) => row?.grantee === AGENT && row?.action_scope === WRITE_SCOPE && !row?.revoked_at && row?.status !== "revoked",
  );
}

async function grantWrite() {
  const owner = await ownerBinding();
  const state = loadState(owner.companyId);
  if (!state?.principal_token) fail("run connect first");
  const days = Number(option("days", "30"));
  if (!Number.isInteger(days) || days < 1 || days > 30) fail("--days must be a whole number from 1 to 30");
  const { client } = await ownerClient(owner);
  let delegation = await findWriteDelegation(client, owner.companyId);
  if (!delegation) {
    const created = await client.post(
      `/api/company/companies/${owner.companyId}/work-packages/delegations`,
      { grantor: "owner", grantee: AGENT, action_scope: WRITE_SCOPE, expires_in_hours: days * 24, actor: "owner" },
      { principalCompanyId: owner.companyId },
    );
    delegation = created?.delegation ?? created;
  }
  const delegationId = delegation?.id ?? delegation?.delegation_id;
  if (!delegationId) fail("Company OS did not return the delegation id");
  const expiresAt = delegation.expires_at ?? new Date(Date.now() + days * 86_400_000).toISOString();
  saveState(owner.companyId, { ...state, write: { delegation_id: delegationId, scope: WRITE_SCOPE, expires_at: expiresAt, tools: WRITE_TOOLS } });
  console.log(`Granted ${AGENT} ${WRITE_SCOPE} until ${expiresAt} (delegation ${delegationId}).
Write tools: ${WRITE_TOOLS.join(", ")}
Each write needs Grok's confirm=true; approvals, deletes, admin, policy and other companies stay refused.
Restarting the bridge so the tools appear (Grok keeps its sign-in)...`);
  await connect();
}

async function revokeWrite() {
  const owner = await ownerBinding();
  const state = loadState(owner.companyId);
  const { client } = await ownerClient(owner);
  const delegation = state?.write?.delegation_id ? { id: state.write.delegation_id } : await findWriteDelegation(client, owner.companyId);
  if (delegation?.id) {
    await client.post(
      `/api/company/companies/${owner.companyId}/work-packages/delegations/${encodeURIComponent(delegation.id)}/revoke`,
      { actor: "owner", reason: "grok-remote write access revoked" },
      { principalCompanyId: owner.companyId },
    );
    console.log(`Revoked ${AGENT} ${WRITE_SCOPE} delegation ${delegation.id}.`);
  } else {
    console.log(`${AGENT} holds no ${WRITE_SCOPE} delegation.`);
  }
  if (state) {
    const { write: _write, ...rest } = state;
    saveState(owner.companyId, rest);
  }
  if (bridgePid()) await connect();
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
  if (writeGrantLive(state)) {
    env.HSM_COMPANY_OS_REMOTE_MCP_TOOLS = [...READ_TOOLS, ...WRITE_TOOLS].join(",");
    env.HSM_COMPANY_OS_REMOTE_MCP_ALLOW_MUTATIONS = "1";
    env.HSM_COMPANY_OS_REMOTE_MCP_CONFIRM_TOOLS = WRITE_TOOLS.join(",");
  }
  if (pairingSupported()) {
    env.HSM_COMPANY_OS_REMOTE_MCP_PUBLIC_URL = `https://${host}`;
    env.HSM_COMPANY_OS_REMOTE_MCP_PAIRING_STATE_FILE = pairingStatePath(owner.companyId);
  }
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

/** Paths on https://<host>:443 that Tailscale currently sends to this bridge. */
function ourFunnelPaths(host) {
  const result = spawnSync("tailscale", ["serve", "status", "--json"], { encoding: "utf8" });
  let handlers = {};
  try {
    handlers = JSON.parse(result.stdout || "{}")?.Web?.[`${host}:443`]?.Handlers ?? {};
  } catch {
    return [];
  }
  return Object.entries(handlers)
    .filter(([, handler]) => handler?.Proxy?.startsWith(`http://127.0.0.1:${port}`))
    .map(([path]) => path);
}

function setFunnelPath(path, target) {
  return spawnSync("tailscale", ["funnel", "--bg", "--yes", "--https=443", `--set-path=${path}`, target], {
    encoding: "utf8",
  });
}

/**
 * With pairing sign-in the bridge serves /mcp, /.well-known and /oauth, so it
 * takes the whole :443 origin (it answers 404 elsewhere); otherwise only /mcp.
 * Other Serve and Funnel entries are never touched.
 */
function funnel(on, host) {
  const wanted = on ? (pairingSupported() ? "/" : PUBLIC_PATH) : undefined;
  for (const path of ourFunnelPaths(host)) if (path !== wanted) setFunnelPath(path, "off");
  if (!wanted) return;
  const target = wanted === "/" ? `http://127.0.0.1:${port}` : `http://127.0.0.1:${port}${PUBLIC_PATH}`;
  const result = setFunnelPath(wanted, target);
  if (result.status !== 0) fail(`tailscale funnel failed: ${(result.stderr || result.stdout).trim()}`);
}

/** Operator calls to the local bridge's pairing endpoints. */
async function bridgeAdmin(method, path, state) {
  const response = await fetch(`http://127.0.0.1:${port}${path}`, {
    method,
    headers: { authorization: `Bearer ${state.connector_token}` },
    signal: AbortSignal.timeout(5_000),
  });
  if (!response.ok) throw new Error(`bridge ${method} ${path} answered HTTP ${response.status}`);
  return response.json();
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

/** What Grok does on connect: discover sign-in, refuse no token, initialize, list tools, read health. */
async function probe(url, token) {
  const anonymous = await rpc(url, undefined, undefined, { jsonrpc: "2.0", id: 0, method: "ping" });
  if (anonymous.status !== 401) throw new Error(`a request without the token got HTTP ${anonymous.status}, not 401`);
  const origin = new URL(url).origin;
  let signIn = false;
  if (pairingSupported()) {
    const metadata = await fetch(`${origin}/.well-known/oauth-authorization-server`, {
      signal: AbortSignal.timeout(10_000),
    }).then((response) => (response.ok ? response.json() : undefined));
    if (metadata?.registration_endpoint !== `${origin}/oauth/register`) {
      throw new Error("the public sign-in metadata does not name this bridge's registration endpoint");
    }
    signIn = true;
  }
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
  return { tools, healthy, signIn, healthText: health.body?.result?.content?.[0]?.text?.slice(0, 300) };
}

function copyToClipboard(text) {
  return spawnSync("pbcopy", { input: text }).status === 0;
}

function printConnection(url, state, tools, signIn) {
  const copied = copyToClipboard(state.connector_token);
  const grokCom = signIn
    ? `Connectors > New Connector > Custom, paste the Server URL, Connect.
             Grok opens a Company OS page asking for a pairing code. Get one here:
               node scripts/company-os-grok.mjs pair`
    : `Needs OAuth sign-in, which this bridge build lacks. Build
             services/company-os-mcp-server from a checkout with pairing-oauth.ts.`;
  console.log(`
Grok can reach Company OS (${writeGrantLive(state) ? `reads + scoped task writes until ${state.write.expires_at}` : "read-only"}, as ${AGENT}).

  Server URL   ${url}
  Token        ${flag("print-token") ? state.connector_token : copied ? "copied to the clipboard" : "run with --print-token to show it"}
  Tools        ${tools.length}: ${tools.join(", ")}
  Credential   expires ${state.expires_at}; rerun connect to renew

grok.com     ${grokCom}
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
  funnel(true, host);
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
  printConnection(url, state, result.tools, result.signIn);
}

async function status() {
  const owner = await ownerBinding();
  const state = loadState(owner.companyId);
  const host = tailnetHost();
  const url = `https://${host}${PUBLIC_PATH}`;
  console.log(`Credential   ${state ? `${AGENT}, expires ${state.expires_at}` : "none (run connect)"}`);
  console.log(`Bridge       ${bridgePid() ? `running (pid ${bridgePid()})` : "stopped"}, local health ${(await localHealthy()) ? "ok" : "down"}`);
  console.log(`Funnel       ${ourFunnelPaths(host).length > 0 ? url : "off"}`);
  console.log(
    `Writes       ${writeGrantLive(state) ? `on until ${state.write.expires_at} (${state.write.scope}): ${WRITE_TOOLS.join(", ")}` : "off (read-only)"}`,
  );
  if (state?.connector_token && bridgePid() && pairingSupported()) {
    try {
      const { grants } = await bridgeAdmin("GET", "/oauth/grants", state);
      const names = grants.map((grant) => `${grant.client_name} (${grant.redirect_host})`).join(", ");
      console.log(`Sign-in      pairing on; ${grants.length} connected${names ? `: ${names}` : ""}`);
    } catch (error) {
      console.log(`Sign-in      unavailable: ${error.message}`);
    }
  }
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
  const owner = flag("revoke") ? await ownerBinding() : undefined;
  if (owner) {
    // Paired grok.com connections end first, while the bridge can still say so.
    const state = loadState(owner.companyId);
    if (state?.connector_token && bridgePid() && pairingSupported()) {
      const { revoked } = await bridgeAdmin("DELETE", "/oauth/grants", state).catch(() => ({ revoked: undefined }));
      if (revoked !== undefined) console.log(`Ended ${revoked} paired grok.com connection(s).`);
    }
    rmSync(pairingStatePath(owner.companyId), { force: true });
  }
  funnel(false, tailnetHost());
  const pid = stopBridge();
  console.log(`Funnel off; bridge ${pid ? `stopped (pid ${pid})` : "was not running"}.`);
  if (owner) {
    const state = loadState(owner.companyId);
    if (state?.credential_id) {
      const { client } = await ownerClient(owner);
      await revokeCredential(client, owner.companyId, state.credential_id);
      writePrivate(statePath(owner.companyId), `${JSON.stringify({ ...state, principal_token: null, connector_token: null, revoked_at: new Date().toISOString() }, null, 2)}\n`);
      console.log(`Revoked ${AGENT} credential ${state.credential_id}; the old connector token no longer works.`);
    }
  }
}

async function pair() {
  const owner = await ownerBinding();
  const state = loadState(owner.companyId);
  if (!state?.connector_token || !bridgePid()) fail("the bridge is not running; run connect first");
  if (!pairingSupported()) fail("this bridge build has no pairing sign-in; rebuild services/company-os-mcp-server");
  const { code, expires_at } = await bridgeAdmin("POST", "/oauth/pairing-codes", state);
  const minutes = Math.round((Date.parse(expires_at) - Date.now()) / 60_000);
  console.log(`Pairing code  ${code}
Type it into the Company OS page grok.com opened. It works once and expires in ${minutes} minutes.`);
}

async function token() {
  const owner = await ownerBinding();
  const state = loadState(owner.companyId);
  if (!state?.connector_token) fail("no connector token yet; run connect");
  if (flag("print-token")) console.log(state.connector_token);
  else console.log(copyToClipboard(state.connector_token) ? "Connector token copied to the clipboard." : "pbcopy failed; rerun with --print-token");
}

const commands = {
  connect: () => connect(),
  rotate: () => connect({ rotate: true }),
  pair,
  status,
  disconnect,
  token,
  "grant-write": grantWrite,
  "revoke-write": revokeWrite,
};
if (!commands[command] || flag("help")) {
  console.log(
    "usage: node scripts/company-os-grok.mjs connect|pair|status|token|rotate|grant-write|revoke-write|disconnect [--revoke] [--days N] [--owner-file PATH] [--port N] [--print-token]",
  );
  process.exit(commands[command] ? 0 : 2);
}
try {
  await commands[command]();
} catch (error) {
  fail(error?.message ?? String(error));
}
