import { randomUUID } from "node:crypto";
import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import { Server } from "@modelcontextprotocol/sdk/server/index.js";
import { StreamableHTTPServerTransport } from "@modelcontextprotocol/sdk/server/streamableHttp.js";
import { CallToolRequestSchema, ListToolsRequestSchema, isInitializeRequest } from "@modelcontextprotocol/sdk/types.js";
import type { AuthInfo } from "@modelcontextprotocol/sdk/server/auth/types.js";
import { loadCompanyOsAuthFiles } from "./auth-files.js";
import { CompanyOsMcpApiError } from "./client.js";
import { outsideToolAllowed, outsideUrl, resolveOutsideAgentConfig, type OutsideAgentConfig, type OutsideAgentGrant } from "./outside-agent-config.js";
import { createOutsideAgentHost, type OutsideAgentHost } from "./outside-agent-host.js";
import { connectOutsideAgentDesktop, discoverOutsideAgentDevice, type OutsideAgentDesktop } from "./outside-agent-desktop.js";

class HttpError extends Error {
  constructor(readonly status: number, readonly code: string, message: string) { super(message); }
}
function json(res: ServerResponse, status: number, value: unknown): void {
  res.writeHead(status, { "content-type": "application/json", "cache-control": "no-store", "x-content-type-options": "nosniff" });
  res.end(JSON.stringify(value));
}
function singleHeader(req: IncomingMessage, name: string): string | undefined {
  const value = req.headers[name];
  return typeof value === "string" ? value : undefined;
}
async function body(req: IncomingMessage): Promise<string> {
  const chunks: Buffer[] = [];
  let size = 0;
  for await (const chunk of req) {
    const bytes = Buffer.from(chunk);
    size += bytes.length;
    if (size > 64 * 1024) throw new HttpError(413, "invalid_request", "Request body is too large");
    chunks.push(bytes);
  }
  return Buffer.concat(chunks).toString("utf8");
}
function required(params: URLSearchParams, key: string): string {
  const values = params.getAll(key);
  if (values.length !== 1 || !values[0] || values[0].length > 4096) throw new HttpError(400, "invalid_request", `Invalid ${key}`);
  return values[0];
}
export function validateOutsideRedirect(value: string): string {
  const url = new URL(value);
  // OAuth redirects may contain a registered fixed query, unlike resource URLs.
  if (url.username || url.password || url.hash || value.length > 2048
    || ["code", "state", "error", "error_description"].some((key) => url.searchParams.has(key))
    || (url.protocol !== "https:" && !(url.protocol === "http:" && ["127.0.0.1", "localhost", "[::1]"].includes(url.hostname)))) {
    throw new HttpError(400, "invalid_redirect_uri", "Redirect must use HTTPS or loopback HTTP");
  }
  return url.href;
}
type Session = {
  grant: OutsideAgentGrant;
  transport: StreamableHTTPServerTransport;
  server: Server;
  desktop: OutsideAgentDesktop;
  touched: number;
  close(): Promise<void>;
};
export type OutsideAgentServerOptions = {
  config: OutsideAgentConfig;
  host?: OutsideAgentHost;
  connectDesktop?: (grant: OutsideAgentGrant) => Promise<OutsideAgentDesktop>;
};

export function createOutsideAgentServer(options: OutsideAgentServerOptions) {
  const { config } = options;
  if (!config.deviceId) throw new Error("Outside-agent bridge requires the verified local desktop device");
  const host = options.host ?? createOutsideAgentHost(config);
  const sessions = new Map<string, Session>();
  const pending = new Set<Promise<void>>();
  const windows = new Map<string, { count: number; until: number }>();
  let creating = 0;
  let closed = false;
  const metadataUrl = `${config.issuer}/.well-known/oauth-protected-resource${config.path}`;
  const grantKey = (grant: OutsideAgentGrant): string => JSON.stringify(grant);
  const sessionCleanup = (session: Session): void => {
    const promise = session.close();
    pending.add(promise);
    void promise.finally(() => pending.delete(promise));
  };

  async function newSession(grant: OutsideAgentGrant): Promise<Session> {
    if (closed || sessions.size + creating >= 32) throw new HttpError(503, "temporarily_unavailable", "Desktop session limit reached");
    creating++;
    let desktop: OutsideAgentDesktop | undefined;
    try {
      desktop = await (options.connectDesktop?.(grant) ?? connectOutsideAgentDesktop(config, grant));
      if (closed) throw new HttpError(503, "temporarily_unavailable", "Bridge is stopping");
      const server = new Server({ name: "company-os-desktop", version: "1.0.0" }, { capabilities: { tools: {} } });
      let closePromise: Promise<void> | undefined;
      const transport = new StreamableHTTPServerTransport({
        sessionIdGenerator: randomUUID,
        onsessioninitialized(id) { sessions.set(id, session); },
      });
      const session: Session = {
        grant, desktop, server, transport, touched: Date.now(),
        close() {
          if (!closePromise) {
            if (transport.sessionId) sessions.delete(transport.sessionId);
            closePromise = Promise.resolve().then(async () => { await Promise.allSettled([server.close(), transport.close(), desktop!.close()]); });
          }
          return closePromise;
        },
      };
      server.setRequestHandler(ListToolsRequestSchema, async () => ({
        tools: (await desktop!.listTools()).filter((tool) => outsideToolAllowed(grant, tool.name)),
      }));
      server.setRequestHandler(CallToolRequestSchema, async (request, extra) => {
        if (!outsideToolAllowed(grant, request.params.name)) throw new Error("Tool is outside the approved chat access");
        const token = extra.authInfo?.token;
        if (!token) throw new Error("Missing outside-agent access token");
        const current = await host.introspect(token);
        if (!current || grantKey(current) !== grantKey(grant)) throw new Error("Outside-agent access was revoked or changed");
        const receipt = await host.request<{ action_id: string }>("POST", "/actions", {
          token, tool: request.params.name, outcome: "authorized",
        });
        if (typeof receipt.action_id !== "string" || !/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(receipt.action_id)) {
          throw new Error("Company OS did not issue a valid action receipt; desktop command was not dispatched");
        }
        let outcome: "succeeded" | "failed" = "failed";
        let settlementFailed = false;
        let result;
        try {
          result = await desktop!.callTool(request.params.name, request.params.arguments ?? {});
          outcome = result.isError ? "failed" : "succeeded";
        } catch {
          throw new Error(`Desktop command failed or its outcome is unknown. Do not retry automatically. Company OS action: ${receipt.action_id}`);
        } finally {
          // A receipt failure must never cause a desktop command to be dispatched twice.
          try {
            await host.request("POST", "/actions", { token, tool: request.params.name, action_id: receipt.action_id, outcome });
          } catch {
            settlementFailed = true;
            console.error(`[outside-agents] action receipt settlement failed: ${receipt.action_id}`);
          }
        }
        if (settlementFailed) result.content.push({ type: "text", text: `Desktop command returned, but Company OS could not settle action ${receipt.action_id}. Do not repeat the command to repair its receipt.` });
        return result;
      });
      await server.connect(transport);
      // Install after connect: the SDK installs its own close handler during connection.
      const onclose = transport.onclose;
      transport.onclose = () => { onclose?.(); sessionCleanup(session); };
      return session;
    } catch (error) {
      await desktop?.close();
      throw error;
    } finally { creating--; }
  }

  async function handle(req: IncomingMessage, res: ServerResponse): Promise<void> {
    if (closed) throw new HttpError(503, "temporarily_unavailable", "Bridge is stopping");
    // Never trust forwarded host headers. A reverse proxy must retain the configured public Host.
    if (singleHeader(req, "host") !== new URL(config.resource).host) throw new HttpError(403, "invalid_request", "Unexpected host");
    const origin = singleHeader(req, "origin");
    if (origin) {
      if (!config.origins.includes(origin)) throw new HttpError(403, "invalid_request", "Origin is not allowed");
      res.setHeader("access-control-allow-origin", origin);
      res.setHeader("vary", "Origin");
      res.setHeader("access-control-allow-headers", "Authorization, Content-Type, MCP-Protocol-Version, MCP-Session-Id, Last-Event-Id");
      res.setHeader("access-control-expose-headers", "MCP-Session-Id, WWW-Authenticate");
      res.setHeader("access-control-allow-methods", "GET, POST, DELETE, OPTIONS");
    }
    if (req.method === "OPTIONS") { res.writeHead(204); res.end(); return; }
    const now = Date.now();
    for (const [key, window] of windows) if (window.until < now) windows.delete(key);
    const key = req.socket.remoteAddress ?? "unknown";
    let window = windows.get(key);
    if (!window) {
      if (windows.size >= 4096) throw new HttpError(429, "temporarily_unavailable", "Rate limit reached");
      window = { count: 0, until: now + 60_000 };
      windows.set(key, window);
    }
    if (++window.count > 240) throw new HttpError(429, "temporarily_unavailable", "Rate limit reached");
    const url = new URL(req.url ?? "/", config.issuer);
    if (req.method === "GET" && ["/.well-known/oauth-protected-resource", `/.well-known/oauth-protected-resource${config.path}`].includes(url.pathname)) {
      json(res, 200, { resource: config.resource, authorization_servers: [config.issuer], bearer_methods_supported: ["header"] }); return;
    }
    if (req.method === "GET" && url.pathname === "/.well-known/oauth-authorization-server") {
      json(res, 200, { issuer: config.issuer, authorization_endpoint: `${config.issuer}/oauth/authorize`,
        token_endpoint: `${config.issuer}/oauth/token`, registration_endpoint: `${config.issuer}/oauth/register`,
        response_types_supported: ["code"], grant_types_supported: ["authorization_code", "refresh_token"],
        token_endpoint_auth_methods_supported: ["none"], code_challenge_methods_supported: ["S256"] }); return;
    }
    if (req.method === "POST" && url.pathname === "/oauth/register") {
      const value = JSON.parse(await body(req)) as Record<string, unknown>;
      if (value.token_endpoint_auth_method !== undefined && value.token_endpoint_auth_method !== "none") throw new HttpError(400, "invalid_client_metadata", "Only public PKCE clients are supported");
      const name = value.client_name === undefined ? "Outside agent" : value.client_name;
      if (typeof name !== "string" || !name.trim() || Buffer.byteLength(name) > 128
        || !Array.isArray(value.redirect_uris) || value.redirect_uris.length < 1 || value.redirect_uris.length > 8
        || !value.redirect_uris.every((uri) => typeof uri === "string")) throw new HttpError(400, "invalid_client_metadata", "Client name and redirect URIs are required");
      const redirect_uris = value.redirect_uris.map((uri) => validateOutsideRedirect(uri as string));
      json(res, 201, await host.request("POST", "/clients", { client_name: name.trim(), redirect_uris })); return;
    }
    if (req.method === "GET" && url.pathname === "/oauth/authorize") {
      const params = url.searchParams;
      if (required(params, "response_type") !== "code" || required(params, "code_challenge_method") !== "S256"
        || required(params, "resource") !== config.resource || !/^[A-Za-z0-9_-]{43}$/.test(required(params, "code_challenge"))) {
        throw new HttpError(400, "invalid_request", "Code, S256 PKCE, and the exact MCP resource are required");
      }
      const client_id = required(params, "client_id");
      if (!/^[A-Za-z0-9_-]{1,128}$/.test(client_id)) throw new HttpError(400, "invalid_client", "Invalid client");
      const client = await host.request<{ client_name: string; redirect_uris: string[] }>("GET", `/clients/${encodeURIComponent(client_id)}`);
      const redirect_uri = validateOutsideRedirect(required(params, "redirect_uri"));
      if (!client.redirect_uris.includes(redirect_uri)) throw new HttpError(400, "invalid_request", "Redirect URI is not registered");
      const result = await host.request<{ request_id: string }>("POST", "/requests", {
        client_id, client_name: client.client_name, redirect_uri, code_challenge: required(params, "code_challenge"),
        state: required(params, "state"), resource: config.resource, device_id: config.deviceId,
      });
      const consent = new URL("/outside-agents/authorize", config.consoleOrigin);
      consent.searchParams.set("company_id", config.companyId);
      consent.searchParams.set("request_id", result.request_id);
      res.writeHead(303, { location: consent.href, "cache-control": "no-store", "referrer-policy": "no-referrer" }); res.end(); return;
    }
    if (req.method === "POST" && url.pathname === "/oauth/token") {
      if (singleHeader(req, "content-type")?.split(";")[0] !== "application/x-www-form-urlencoded") throw new HttpError(400, "invalid_request", "Use form URL encoding");
      const params = new URLSearchParams(await body(req));
      const grant_type = required(params, "grant_type");
      if (required(params, "resource") !== config.resource) throw new HttpError(400, "invalid_target", "Wrong MCP resource");
      const value: Record<string, string> = { grant_type, client_id: required(params, "client_id"), resource: config.resource };
      if (grant_type === "authorization_code") {
        value.code = required(params, "code"); value.redirect_uri = required(params, "redirect_uri"); value.code_verifier = required(params, "code_verifier");
        if (!/^[A-Za-z0-9._~-]{43,128}$/.test(value.code_verifier)) throw new HttpError(400, "invalid_request", "Invalid PKCE verifier");
      } else if (grant_type === "refresh_token") value.refresh_token = required(params, "refresh_token");
      else throw new HttpError(400, "unsupported_grant_type", "Unsupported grant type");
      json(res, 200, await host.request("POST", "/token", value)); return;
    }
    if (url.pathname !== config.path || url.search) throw new HttpError(404, "not_found", "Unknown endpoint");
    const authorization = singleHeader(req, "authorization");
    const token = authorization?.match(/^Bearer ([A-Za-z0-9._~-]{1,4096})$/)?.[1];
    const grant = token ? await host.introspect(token) : undefined;
    if (!token || !grant) {
      res.setHeader("www-authenticate", `Bearer resource_metadata="${metadataUrl}", error="invalid_token"`);
      throw new HttpError(401, "invalid_token", "An approved outside-agent access token is required");
    }
    (req as IncomingMessage & { auth: AuthInfo }).auth = { token, clientId: grant.client_id, scopes: [grant.mode], resource: new URL(config.resource) };
    const id = singleHeader(req, "mcp-session-id");
    if (id) {
      const session = sessions.get(id);
      if (!session || grantKey(session.grant) !== grantKey(grant)) throw new HttpError(404, "not_found", "Unknown MCP session");
      session.touched = now;
      const parsed = req.method === "POST" ? JSON.parse(await body(req)) : undefined;
      await session.transport.handleRequest(req, res, parsed); return;
    }
    if (req.method !== "POST") throw new HttpError(400, "invalid_request", "Initialize an MCP session first");
    const parsed: unknown = JSON.parse(await body(req));
    if (!isInitializeRequest(parsed)) throw new HttpError(400, "invalid_request", "Initialize an MCP session first");
    const session = await newSession(grant);
    try { await session.transport.handleRequest(req, res, parsed); }
    catch (error) { await session.close(); throw error; }
    if (!session.transport.sessionId) await session.close();
  }

  const httpServer = createServer((req, res) => {
    const request = handle(req, res).catch((error: unknown) => {
      if (res.headersSent) { res.end(); return; }
      if (error instanceof HttpError) json(res, error.status, { error: error.code, error_description: error.message });
      else if (error instanceof CompanyOsMcpApiError && [400, 401, 403, 404, 409, 429].includes(error.status)) {
        const code = error.body && typeof error.body === "object" ? (error.body as { error?: unknown }).error : undefined;
        const permitted = ["invalid_grant", "invalid_client", "invalid_target", "invalid_request", "access_denied", "temporarily_unavailable"];
        json(res, error.status, { error: typeof code === "string" && permitted.includes(code) ? code : "invalid_request" });
      }
      else if (error instanceof SyntaxError || error instanceof TypeError) json(res, 400, { error: "invalid_request" });
      else json(res, 502, { error: "temporarily_unavailable", error_description: "Company OS or desktop bridge is unavailable" });
    });
    pending.add(request);
    void request.finally(() => pending.delete(request));
  });
  httpServer.requestTimeout = 30_000;
  httpServer.headersTimeout = 10_000;
  const sweep = setInterval(() => {
    for (const session of sessions.values()) if (session.touched < Date.now() - 30 * 60_000) sessionCleanup(session);
  }, 60_000);
  sweep.unref();
  let closePromise: Promise<void> | undefined;
  return { httpServer, config, sessions,
    close(): Promise<void> {
      return closePromise ??= (async () => {
        closed = true; clearInterval(sweep);
        const stopped = new Promise<void>((resolve) => { httpServer.close(() => resolve()); });
        await Promise.all([...sessions.values()].map((session) => session.close()));
        httpServer.closeAllConnections();
        await stopped;
        await Promise.allSettled([...pending]);
      })();
    },
  };
}

export async function startOutsideAgentServer() {
  loadCompanyOsAuthFiles();
  const config = resolveOutsideAgentConfig();
  config.deviceId = await discoverOutsideAgentDevice(config);
  const host = createOutsideAgentHost(config);
  const readiness = await host.request<{ mcp_url: string | null }>("GET", "/configuration");
  if (readiness.mcp_url !== config.resource) throw new Error("Host and outside-agent bridge MCP resource configuration must match");
  outsideUrl(config.resource);
  const runtime = createOutsideAgentServer({ config, host });
  await new Promise<void>((resolve, reject) => {
    runtime.httpServer.once("error", reject);
    runtime.httpServer.listen(config.port, config.host, () => { runtime.httpServer.off("error", reject); resolve(); });
  });
  return runtime;
}
