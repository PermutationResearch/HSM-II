#!/usr/bin/env node

import { randomUUID } from "node:crypto";
import { realpathSync } from "node:fs";
import {
  createServer,
  type IncomingMessage,
  type Server as NodeHttpServer,
  type ServerResponse,
} from "node:http";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { StreamableHTTPServerTransport } from "@modelcontextprotocol/sdk/server/streamableHttp.js";
import { isInitializeRequest } from "@modelcontextprotocol/sdk/types.js";

import {
  agentAppChallenge,
  agentAppMetadataPath,
  agentAppResourceMetadata,
  createAgentAppIntrospector,
  type AgentAppIntrospector,
  type AgentAppPrincipal,
} from "./agent-app-auth.js";
import { loadCompanyOsAuthFiles } from "./auth-files.js";
import { CompanyOsMcpClient, type RemoteMcpRefusalObservation } from "./client.js";
import {
  customerAgentMetadataPaths,
  handleCustomerAgentMcpRequest,
  writeCustomerAgentMetadata,
} from "./customer-agent-mcp.js";
import {
  createCompanyOsMcpServer,
  type CompanyOsMcpServer,
} from "./mcp-server.js";
import {
  COMPANY_OS_REMOTE_MCP_READ_ONLY_TOOLS,
  extractBearerToken,
  hasValidRemoteMcpBearer,
  resolveCompanyOsRemoteMcpConfig,
  type CompanyOsRemoteMcpConfig,
} from "./remote-mcp-config.js";
import { PairingOAuthServer } from "./pairing-oauth.js";

/** Who opened a session: the operator's shared bearer, or one agent-app session. */
type RemoteMcpCaller = { key: string; principal?: AgentAppPrincipal };

type RemoteMcpSession = {
  runtime: CompanyOsMcpServer;
  transport: StreamableHTTPServerTransport;
  initializedAt: string;
  lastActivityAt: number;
  sessionId?: string;
  /** Only the caller that opened the session may use it. */
  callerKey: string;
};

export type RecordRemoteMcpRefusal = (
  observation: RemoteMcpRefusalObservation,
) => void | Promise<void>;

export type RecordRemoteMcpRefusalFailure = (
  observation: RemoteMcpRefusalObservation,
  error: unknown,
) => void;

export type CompanyOsRemoteMcpHttpServer = {
  httpServer: NodeHttpServer;
  config: CompanyOsRemoteMcpConfig;
  sessions: Map<string, RemoteMcpSession>;
  refusalReceiptFailures: () => number;
  close: () => Promise<void>;
};

export type CompanyOsRemoteMcpHttpServerOptions = {
  config?: CompanyOsRemoteMcpConfig;
  /**
   * Test/integration seam; production uses the Company OS MCP factory below.
   * `principal` is set when an outside agent's OAuth token opened the session.
   */
  createRuntime?: (config: CompanyOsRemoteMcpConfig, principal?: AgentAppPrincipal) => CompanyOsMcpServer;
  /** Test seam replacing host introspection of agent-app access tokens. */
  agentAppIntrospect?: AgentAppIntrospector;
  /** Skip auth-file loading when a fully-resolved config is supplied by a caller. */
  loadAuthFiles?: boolean;
  /** Override the asynchronous refusal receipt sink in tests or an embedding host. */
  recordRefusal?: RecordRemoteMcpRefusal;
  /** Observe receipt failures; refusal responses remain authoritative and fail open. */
  onRefusalReceiptFailure?: RecordRemoteMcpRefusalFailure;
  /** Test seam for the customer-agent endpoint's calls to the Company OS host. */
  customerAgentFetch?: (input: string, init: RequestInit) => Promise<Response>;
};

class RemoteMcpHttpError extends Error {
  readonly status: number;
  readonly code: string;

  constructor(status: number, code: string, message: string) {
    super(message);
    this.name = "RemoteMcpHttpError";
    this.status = status;
    this.code = code;
  }
}

function headerValue(req: IncomingMessage, name: string): string | undefined {
  const value = req.headers[name.toLowerCase()];
  return typeof value === "string" ? value : undefined;
}

function sessionHeader(req: IncomingMessage): string | undefined {
  return headerValue(req, "mcp-session-id")?.trim() || undefined;
}

function writeJson(
  res: ServerResponse,
  status: number,
  payload: unknown,
  headers: Record<string, string> = {},
): void {
  if (res.writableEnded || res.headersSent) return;
  const body = JSON.stringify(payload);
  res.statusCode = status;
  res.setHeader("Content-Type", "application/json");
  res.setHeader("Cache-Control", "no-store");
  for (const [name, value] of Object.entries(headers)) res.setHeader(name, value);
  res.end(body);
}

function writeMcpError(res: ServerResponse, status: number, message: string): void {
  writeJson(res, status, {
    jsonrpc: "2.0",
    error: { code: -32000, message },
    id: null,
  });
}

function contentLength(req: IncomingMessage): number | undefined {
  const raw = headerValue(req, "content-length");
  if (raw === undefined || !/^\d+$/.test(raw)) return undefined;
  const value = Number(raw);
  return Number.isSafeInteger(value) ? value : undefined;
}

async function readJsonBody(req: IncomingMessage, maxBytes: number): Promise<unknown> {
  const length = contentLength(req);
  if (length !== undefined && length > maxBytes) {
    req.resume();
    throw new RemoteMcpHttpError(
      413,
      "remote_mcp_body_too_large",
      "MCP request body exceeds the configured size limit",
    );
  }

  return new Promise((resolveBody, reject) => {
    const chunks: Buffer[] = [];
    let bytes = 0;
    let settled = false;

    const fail = (error: Error): void => {
      if (settled) return;
      settled = true;
      req.resume();
      reject(error);
    };

    req.on("data", (chunk: Buffer | string) => {
      if (settled) return;
      const buffer = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
      bytes += buffer.byteLength;
      if (bytes > maxBytes) {
        fail(
          new RemoteMcpHttpError(
            413,
            "remote_mcp_body_too_large",
            "MCP request body exceeds the configured size limit",
          ),
        );
        return;
      }
      chunks.push(buffer);
    });
    req.on("end", () => {
      if (settled) return;
      settled = true;
      if (chunks.length === 0) {
        resolveBody(undefined);
        return;
      }
      const text = Buffer.concat(chunks).toString("utf8");
      try {
        resolveBody(JSON.parse(text));
      } catch {
        reject(new RemoteMcpHttpError(400, "remote_mcp_invalid_json", "MCP request body must be valid JSON"));
      }
    });
    req.on("error", (error) =>
      fail(
        new RemoteMcpHttpError(
          400,
          "remote_mcp_body_read_failed",
          `MCP request body could not be read: ${error.message}`,
        ),
      ));
    req.on("aborted", () =>
      fail(new RemoteMcpHttpError(400, "remote_mcp_body_aborted", "MCP request body was aborted")));
  });
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function normalizeCompanyId(value: string): string {
  return value.trim().toLowerCase();
}

/**
 * Enforce the tenant binding at the HTTP boundary as well as in the client.
 * The recursive check covers nested catalog-tool arguments too, so a remote
 * caller cannot smuggle a second company through `args` or metadata.
 */
function assertMessageCompanyBinding(message: unknown, companyId: string): void {
  const messages = Array.isArray(message) ? message : [message];
  for (const candidate of messages) {
    if (!isRecord(candidate) || candidate.method !== "tools/call") continue;
    const params = isRecord(candidate.params) ? candidate.params : undefined;
    const args = params && isRecord(params.arguments) ? params.arguments : undefined;
    if (!args) continue;

    const visit = (value: unknown): void => {
      if (Array.isArray(value)) {
        value.forEach(visit);
        return;
      }
      if (!isRecord(value)) return;
      for (const [key, child] of Object.entries(value)) {
        if (key === "company_id") {
          if (typeof child !== "string" || normalizeCompanyId(child) !== normalizeCompanyId(companyId)) {
            throw new RemoteMcpHttpError(
              403,
              "remote_mcp_cross_company",
              "requested company is outside the configured Company OS tenant",
            );
          }
          continue;
        }
        visit(child);
      }
    };
    visit(args);
  }
}

function defaultAllowedHosts(config: CompanyOsRemoteMcpConfig): string[] {
  if (config.allowedHosts.length > 0 || config.port === 0) return config.allowedHosts;
  const port = String(config.port);
  if (config.host === "127.0.0.1" || config.host === "localhost") {
    return [`127.0.0.1:${port}`, `localhost:${port}`, `[::1]:${port}`];
  }
  if (config.host === "::1") return [`[::1]:${port}`, `localhost:${port}`];
  return [];
}

function createDefaultRuntime(
  config: CompanyOsRemoteMcpConfig,
  principal?: AgentAppPrincipal,
): CompanyOsMcpServer {
  const client = new CompanyOsMcpClient({
    apiBase: config.apiBase,
    bearerToken: config.apiBearerToken,
    principalToken: principal?.accessToken ?? config.principalToken,
    principalCompanyId: config.principalCompanyId,
    defaultCompanyId: config.companyId,
    actor: principal?.subject ?? config.actor,
    approvalMode: config.approvalMode,
  });

  if (principal) {
    // The session acts as the person's agent-app principal. Never reload the
    // operator's credentials into it: the bridge sets the current access
    // token from each verified request instead.
    return createCompanyOsMcpServer({
      client,
      toolScope: config.toolScope,
      loadAuthFiles: false,
      protocol: "mcp_streamable_http",
      reloadAuth: () => undefined,
    });
  }

  // Only the bridge's own server-held principal gets confirm-gated writes;
  // a person's agent-app session keeps citing human approvals.
  client.remoteConfirmTools = config.confirmTools ?? new Set();
  return createCompanyOsMcpServer({
    client,
    toolScope: config.toolScope,
    loadAuthFiles: false,
    protocol: "mcp_streamable_http",
    reloadAuth: () => {
      // Credential files may rotate, but a rotation that changes the tenant
      // binding is never adopted by an existing remote session. Only an
      // explicit binding file (HSM_COMPANY_OS_BINDING_FILE) may rotate this
      // bridge's principal: the machine's active company selection belongs to
      // the person at the keyboard, and adopting it would let a remote caller
      // act as them (seen live on 2026-10-15: writes went out as the owner).
      const explicitBinding = Boolean(process.env.HSM_COMPANY_OS_BINDING_FILE?.trim());
      loadCompanyOsAuthFiles(process.env, { refreshHostBinding: explicitBinding });
      client.reloadAuthFromEnv();
      if (!explicitBinding && client.principalToken !== config.principalToken) {
        client.principalToken = config.principalToken;
        throw new Error("Company OS remote MCP principal changed outside its binding file; restart the bridge");
      }
      if (
        client.defaultCompanyId === undefined ||
        normalizeCompanyId(client.defaultCompanyId) !== normalizeCompanyId(config.companyId) ||
        client.principalCompanyId === undefined ||
        normalizeCompanyId(client.principalCompanyId) !== normalizeCompanyId(config.companyId) ||
        client.principalToken === undefined
      ) {
        throw new Error("Company OS remote MCP tenant binding changed; restart the bridge");
      }
    },
  });
}

function createDefaultRefusalRecorder(config: CompanyOsRemoteMcpConfig): RecordRemoteMcpRefusal {
  const client = new CompanyOsMcpClient({
    apiBase: config.apiBase,
    bearerToken: config.apiBearerToken,
    principalToken: config.principalToken,
    principalCompanyId: config.principalCompanyId,
    defaultCompanyId: config.companyId,
    actor: config.actor,
    // The bridge writes this receipt itself; no tool call and no model input
    // reach this client. Bound mode would demand a human approval for every
    // refusal receipt, so none could ever be recorded.
    approvalMode: "strict",
  });
  return async (observation) => {
    await client.recordRemoteMcpRefusal(observation);
  };
}

function rateLimitKey(req: IncomingMessage): string {
  return req.socket.remoteAddress ?? "unknown";
}

function toolNameFromMessage(message: unknown): string | undefined {
  const candidate = Array.isArray(message) ? message[0] : message;
  if (!isRecord(candidate) || candidate.method !== "tools/call") return undefined;
  const params = isRecord(candidate.params) ? candidate.params : undefined;
  const name = params?.name;
  return typeof name === "string" && /^[A-Za-z0-9_-]{1,128}$/.test(name) ? name : undefined;
}

export function createCompanyOsRemoteMcpHttpServer(
  options: CompanyOsRemoteMcpHttpServerOptions = {},
): CompanyOsRemoteMcpHttpServer {
  if (options.loadAuthFiles !== false && options.config === undefined) loadCompanyOsAuthFiles();
  const config = options.config ?? resolveCompanyOsRemoteMcpConfig();
  if (!config.inboundToken.trim() && !config.agentAppAuth) {
    throw new Error("Company OS remote MCP configuration requires a non-empty inbound token");
  }
  if (!config.principalToken.trim()) {
    throw new Error("Company OS remote MCP configuration requires a non-empty principal token");
  }
  if (normalizeCompanyId(config.companyId) !== normalizeCompanyId(config.principalCompanyId)) {
    throw new Error("Company OS remote MCP principal binding does not match the configured company");
  }
  const nonReadOnly = [...config.toolScope].filter((name) => !COMPANY_OS_REMOTE_MCP_READ_ONLY_TOOLS.has(name));
  if (nonReadOnly.length > 0 && !config.allowMutations) {
    throw new Error(
      `Remote MCP mutation tools require HSM_COMPANY_OS_REMOTE_MCP_ALLOW_MUTATIONS=1: ${nonReadOnly.join(", ")}`,
    );
  }
  const sessions = new Map<string, RemoteMcpSession>();
  const requestWindows = new Map<string, { startedAt: number; count: number; refusalRecorded: boolean }>();
  let pendingSessions = 0;
  let refusalReceiptFailureCount = 0;
  const createRuntime = options.createRuntime ?? createDefaultRuntime;
  const recordRefusal = options.recordRefusal ?? createDefaultRefusalRecorder(config);
  const allowedHosts = defaultAllowedHosts(config);
  const agentAppAuth = config.agentAppAuth;
  const introspectAgentApp: AgentAppIntrospector | undefined = agentAppAuth
    ? (options.agentAppIntrospect ??
      createAgentAppIntrospector({
        config: agentAppAuth,
        apiBase: config.apiBase,
        apiBearerToken: config.apiBearerToken,
        companyId: config.companyId,
      }))
    : undefined;
  const pairing = config.pairingOAuth ? new PairingOAuthServer(config.pairingOAuth) : undefined;
  console.error(
    `[company-os-mcp-http] auth: ${
      agentAppAuth
        ? `per-person OAuth (issuer ${agentAppAuth.issuer})${config.inboundToken ? " + shared operator token" : ""}`
        : pairing
          ? `pairing-code OAuth (issuer ${config.pairingOAuth?.issuer}) + shared operator token`
          : "shared operator token only"
    }`,
  );

  /** Resolve the caller from the Authorization header, or undefined. */
  const authenticate = async (authorization: string | undefined): Promise<RemoteMcpCaller | undefined> => {
    if (hasValidRemoteMcpBearer(authorization, config.inboundToken)) return { key: "shared" };
    const token = extractBearerToken(authorization);
    if (pairing) {
      // A paired connection acts as the bridge's own principal; only its
      // session key differs, so MCP sessions stay bound to one connection.
      const paired = token ? pairing.authenticate(token) : undefined;
      return paired ? { key: `pairing:${paired.grantId}` } : undefined;
    }
    if (!token || !introspectAgentApp) return undefined;
    const principal = await introspectAgentApp(token);
    return principal ? { key: `agent-app:${principal.sessionId}`, principal } : undefined;
  };

  /** Point an agent-app session's client at the caller's current (possibly refreshed) token. */
  const adoptCaller = (session: RemoteMcpSession, caller: RemoteMcpCaller): void => {
    if (!caller.principal) return;
    session.runtime.client.principalToken = caller.principal.accessToken;
    session.runtime.client.actor = caller.principal.subject;
  };

  if (config.host !== "127.0.0.1" && config.host !== "localhost" && config.host !== "::1" && allowedHosts.length === 0) {
    throw new Error(
      "Company OS remote MCP non-loopback binding requires HSM_COMPANY_OS_REMOTE_MCP_ALLOWED_HOSTS",
    );
  }

  const newTransport = (session: RemoteMcpSession): StreamableHTTPServerTransport => {
    const transport = new StreamableHTTPServerTransport({
      sessionIdGenerator: () => randomUUID(),
      allowedHosts: allowedHosts.length > 0 ? allowedHosts : undefined,
      allowedOrigins: config.allowedOrigins.length > 0 ? config.allowedOrigins : undefined,
      enableDnsRebindingProtection: allowedHosts.length > 0 || config.allowedOrigins.length > 0,
      onsessioninitialized: (sessionId) => {
        session.sessionId = sessionId;
        session.lastActivityAt = Date.now();
        sessions.set(sessionId, session);
      },
    });
    transport.onclose = () => {
      const sessionId = transport.sessionId;
      if (sessionId && sessions.get(sessionId) === session) sessions.delete(sessionId);
    };
    return transport;
  };

  const closeSession = async (sessionId: string, session: RemoteMcpSession): Promise<void> => {
    if (sessions.get(sessionId) === session) sessions.delete(sessionId);
    await Promise.allSettled([session.runtime.server.close(), session.transport.close()]);
  };

  const sweepIdleSessions = async (): Promise<void> => {
    const cutoff = Date.now() - config.sessionIdleTtlMs;
    const idle = [...sessions.entries()].filter(([, session]) => session.lastActivityAt <= cutoff);
    await Promise.all(idle.map(([sessionId, session]) => closeSession(sessionId, session)));
  };

  const evictExpiredRateLimitWindows = (now: number): void => {
    for (const [key, window] of requestWindows) {
      if (now - window.startedAt >= 60_000) requestWindows.delete(key);
    }
  };

  const recordAuthenticatedRefusal = (code: string, status: number, toolName?: string): void => {
    const observation = {
      companyId: config.companyId,
      requestId: randomUUID(),
      code,
      status,
      toolName,
    } satisfies RemoteMcpRefusalObservation;
    const handleFailure = (error: unknown): void => {
      refusalReceiptFailureCount += 1;
      try {
        options.onRefusalReceiptFailure?.(observation, error);
      } catch (callbackError) {
        console.error("[company-os-mcp-http] refusal receipt failure observer failed", callbackError);
      }
      console.error("[company-os-mcp-http] refusal receipt append failed", {
        code: observation.code,
        requestId: observation.requestId,
        error,
      });
    };
    try {
      void Promise.resolve(recordRefusal(observation)).catch(handleFailure);
    } catch (error) {
      handleFailure(error);
    }
  };

  const sessionSweepInterval = setInterval(
    () => void sweepIdleSessions(),
    Math.min(Math.max(Math.floor(config.sessionIdleTtlMs / 4), 1_000), 60_000),
  );
  sessionSweepInterval.unref?.();

  /** Per-address fixed window; answers 429 itself and reports the first refusal. */
  const rateLimited = (req: IncomingMessage, res: ServerResponse, onFirstRefusal?: () => void): boolean => {
    const now = Date.now();
    const key = rateLimitKey(req);
    evictExpiredRateLimitWindows(now);
    if (!requestWindows.has(key) && requestWindows.size >= config.maxRateLimitKeys) {
      const oldestKey = requestWindows.keys().next().value;
      if (oldestKey !== undefined) requestWindows.delete(oldestKey);
    }
    const window = requestWindows.get(key);
    if (!window || now - window.startedAt >= 60_000) {
      requestWindows.set(key, { startedAt: now, count: 1, refusalRecorded: false });
      return false;
    }
    if (window.count < config.maxRequestsPerMinute) {
      window.count += 1;
      return false;
    }
    if (!window.refusalRecorded) {
      window.refusalRecorded = true;
      onFirstRefusal?.();
    }
    writeJson(res, 429, { error: "rate_limited" }, { "Retry-After": "60" });
    return true;
  };

  const handle = async (req: IncomingMessage, res: ServerResponse): Promise<void> => {
    const requestPath = (req.url ?? "/").split("?", 1)[0] || "/";
    if (requestPath === "/healthz" && req.method === "GET") {
      writeJson(res, 200, { ok: true, service: "company-os-remote-mcp" });
      return;
    }
    if (pairing?.handles(requestPath)) {
      if (rateLimited(req, res)) return;
      await pairing.handle(req, res, requestPath, () =>
        hasValidRemoteMcpBearer(headerValue(req, "authorization"), config.inboundToken),
      );
      return;
    }
    if (
      agentAppAuth &&
      req.method === "GET" &&
      (requestPath === agentAppMetadataPath(agentAppAuth) ||
        (!config.customerAgent && requestPath === "/.well-known/oauth-protected-resource"))
    ) {
      writeJson(res, 200, agentAppResourceMetadata(agentAppAuth), {
        "access-control-allow-origin": "*",
        "cache-control": "max-age=300",
      });
      return;
    }
    const customerAgent = config.customerAgent;
    if (customerAgent) {
      if (req.method === "GET" && customerAgentMetadataPaths(customerAgent).includes(requestPath)) {
        writeCustomerAgentMetadata(res, customerAgent);
        return;
      }
      if (requestPath === customerAgent.path) {
        if (rateLimited(req, res)) return;
        try {
          const body = req.method === "POST" ? await readJsonBody(req, config.maxBodyBytes) : undefined;
          await handleCustomerAgentMcpRequest(req, res, body, {
            config: customerAgent,
            upstream: { apiBase: config.apiBase, apiBearerToken: config.apiBearerToken, companyId: config.companyId },
            fetchImpl: options.customerAgentFetch,
            allowedHosts,
            allowedOrigins: config.allowedOrigins,
          });
        } catch (error) {
          if (error instanceof RemoteMcpHttpError) {
            writeMcpError(res, error.status, error.message);
            return;
          }
          console.error("[company-os-mcp-http] customer-agent request failed");
          writeMcpError(res, 500, "Company OS customer-agent request failed");
        }
        return;
      }
    }
    if (requestPath !== config.path) {
      writeJson(res, 404, { error: "not_found" });
      return;
    }

    const authorization = headerValue(req, "authorization");
    let caller: RemoteMcpCaller | undefined;
    try {
      caller = await authenticate(authorization);
    } catch {
      console.error("[company-os-mcp-http] agent app token introspection failed");
      writeMcpError(res, 503, "Company OS could not verify the access token");
      return;
    }
    if (!caller) {
      if (pairing) {
        console.error(
          `[company-os-mcp-http] 401 ${req.method} ${requestPath} (${extractBearerToken(authorization) ? "unknown token" : "no token"})`,
        );
      }
      writeJson(
        res,
        401,
        {
          jsonrpc: "2.0",
          error: { code: -32000, message: "Company OS remote MCP bearer authentication required" },
          id: null,
        },
        {
          "WWW-Authenticate": pairing
            ? pairing.challenge(Boolean(extractBearerToken(authorization)))
            : agentAppAuth
              ? agentAppChallenge(agentAppAuth, extractBearerToken(authorization) ? "invalid_token" : undefined)
              : "Bearer",
        },
      );
      return;
    }
    const authenticatedCaller = caller;
    /** The session id names a session this caller opened, or nothing at all. */
    const ownedSession = (sessionId: string): RemoteMcpSession | undefined => {
      const session = sessions.get(sessionId);
      if (!session || session.callerKey !== authenticatedCaller.key) return undefined;
      adoptCaller(session, authenticatedCaller);
      return session;
    };

    if (rateLimited(req, res, () => recordAuthenticatedRefusal("remote_mcp_rate_limited", 429))) return;

    let requestToolName: string | undefined;
    try {
      const requestSessionId = sessionHeader(req);
      if (req.method === "POST") {
        const body = await readJsonBody(req, config.maxBodyBytes);
        requestToolName = toolNameFromMessage(body);
        assertMessageCompanyBinding(body, config.companyId);

        if (requestSessionId) {
          const session = ownedSession(requestSessionId);
        if (!session) {
          recordAuthenticatedRefusal("remote_mcp_session_not_found", 404, requestToolName);
          writeMcpError(res, 404, "MCP session was not found");
          return;
        }
        session.lastActivityAt = Date.now();
        await session.transport.handleRequest(req, res, body);
        return;
        }

        if (!isInitializeRequest(body)) {
          recordAuthenticatedRefusal("remote_mcp_initialization_required", 400, requestToolName);
          writeMcpError(res, 400, "MCP initialization requires a new session");
          return;
        }

        if (sessions.size + pendingSessions >= config.maxSessions) {
          recordAuthenticatedRefusal("remote_mcp_session_capacity", 503, requestToolName);
          writeMcpError(res, 503, "MCP session capacity is temporarily exhausted");
          return;
        }
        pendingSessions += 1;
        let runtime: CompanyOsMcpServer | undefined;
        let session: RemoteMcpSession | undefined;
        try {
          runtime = createRuntime(config, authenticatedCaller.principal);
          session = {
            runtime,
            transport: undefined as unknown as StreamableHTTPServerTransport,
            initializedAt: new Date().toISOString(),
            lastActivityAt: Date.now(),
            callerKey: authenticatedCaller.key,
          };
          session.transport = newTransport(session);
          await runtime.server.connect(session.transport);
          await session.transport.handleRequest(req, res, body);
        } finally {
          pendingSessions -= 1;
          if (runtime && session && (!session.sessionId || sessions.get(session.sessionId) !== session)) {
            await Promise.allSettled([runtime.server.close(), session.transport.close()]);
          }
        }
        return;
      }

      if (req.method === "GET" || req.method === "DELETE") {
        if (!requestSessionId) {
          recordAuthenticatedRefusal("remote_mcp_session_required", 400);
          writeMcpError(res, 400, "MCP session ID is required");
          return;
        }
        const session = ownedSession(requestSessionId);
        if (!session) {
          recordAuthenticatedRefusal("remote_mcp_session_not_found", 404);
          writeMcpError(res, 404, "MCP session was not found");
          return;
        }
        session.lastActivityAt = Date.now();
        await session.transport.handleRequest(req, res);
        return;
      }

      recordAuthenticatedRefusal("remote_mcp_method_not_allowed", 405);
      writeJson(res, 405, { error: "method_not_allowed" }, { Allow: "GET, POST, DELETE" });
    } catch (error) {
      if (error instanceof RemoteMcpHttpError) {
        recordAuthenticatedRefusal(error.code, error.status, requestToolName);
        writeMcpError(res, error.status, error.message);
        return;
      }
      console.error("[company-os-mcp-http] request handling failed");
      writeMcpError(res, 500, "Company OS remote MCP request failed");
    }
  };

  const httpServer = createServer((req, res) => {
    void handle(req, res);
  });
  httpServer.headersTimeout = 10_000;
  httpServer.requestTimeout = 120_000;

  let closePromise: Promise<void> | undefined;
  const close = (): Promise<void> => {
    if (closePromise) return closePromise;
    closePromise = (async () => {
      clearInterval(sessionSweepInterval);
      await Promise.allSettled([...sessions.values()].map((session) => session.runtime.server.close()));
      sessions.clear();
      requestWindows.clear();
      if (!httpServer.listening) return;
      await new Promise<void>((resolveClose, rejectClose) => {
        httpServer.close((error) => {
          if (error && (error as NodeJS.ErrnoException).code !== "ERR_SERVER_NOT_RUNNING") {
            rejectClose(error);
            return;
          }
          resolveClose();
        });
      });
    })();
    return closePromise;
  };

  return {
    httpServer,
    config,
    sessions,
    refusalReceiptFailures: () => refusalReceiptFailureCount,
    close,
  };
}

export async function startCompanyOsRemoteMcpHttpServer(
  options: CompanyOsRemoteMcpHttpServerOptions = {},
): Promise<CompanyOsRemoteMcpHttpServer> {
  const runtime = createCompanyOsRemoteMcpHttpServer(options);
  await new Promise<void>((resolveListen, rejectListen) => {
    runtime.httpServer.once("error", rejectListen);
    runtime.httpServer.listen(runtime.config.port, runtime.config.host, () => {
      runtime.httpServer.removeListener("error", rejectListen);
      resolveListen();
    });
  });
  return runtime;
}

let isDirectExecution = false;
if (process.argv[1] !== undefined) {
  try {
    isDirectExecution = realpathSync(fileURLToPath(import.meta.url)) === realpathSync(resolve(process.argv[1]));
  } catch {
    isDirectExecution = fileURLToPath(import.meta.url) === resolve(process.argv[1]);
  }
}

if (isDirectExecution) {
  try {
    const runtime = process.env.HSM_COMPANY_OS_REMOTE_MCP_AUTH_MODE === "company_os"
      ? await (await import("./outside-agent-server.js")).startOutsideAgentServer()
      : await startCompanyOsRemoteMcpHttpServer();
    const address = runtime.httpServer.address();
    const port = typeof address === "object" && address !== null ? address.port : runtime.config.port;
    console.error(`[company-os-mcp-http] listening on ${runtime.config.host}:${port}${runtime.config.path}`);

    let shuttingDown = false;
    const shutdown = async (): Promise<void> => {
      if (shuttingDown) return;
      shuttingDown = true;
      await runtime.close();
    };
    process.once("SIGINT", () => void shutdown());
    process.once("SIGTERM", () => void shutdown());
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    console.error(`[company-os-mcp-http] failed to start: ${message}`);
    process.exitCode = 1;
  }
}
