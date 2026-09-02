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

import { loadCompanyOsAuthFiles } from "./auth-files.js";
import { CompanyOsMcpClient, type RemoteMcpRefusalObservation } from "./client.js";
import {
  createCompanyOsMcpServer,
  type CompanyOsMcpServer,
} from "./mcp-server.js";
import {
  COMPANY_OS_REMOTE_MCP_READ_ONLY_TOOLS,
  hasValidRemoteMcpBearer,
  resolveCompanyOsRemoteMcpConfig,
  type CompanyOsRemoteMcpConfig,
} from "./remote-mcp-config.js";

type RemoteMcpSession = {
  runtime: CompanyOsMcpServer;
  transport: StreamableHTTPServerTransport;
  initializedAt: string;
};

export type RecordRemoteMcpRefusal = (
  observation: RemoteMcpRefusalObservation,
) => void | Promise<void>;

export type CompanyOsRemoteMcpHttpServer = {
  httpServer: NodeHttpServer;
  config: CompanyOsRemoteMcpConfig;
  sessions: Map<string, RemoteMcpSession>;
  close: () => Promise<void>;
};

export type CompanyOsRemoteMcpHttpServerOptions = {
  config?: CompanyOsRemoteMcpConfig;
  /** Test/integration seam; production uses the Company OS MCP factory below. */
  createRuntime?: (config: CompanyOsRemoteMcpConfig) => CompanyOsMcpServer;
  /** Skip auth-file loading when a fully-resolved config is supplied by a caller. */
  loadAuthFiles?: boolean;
  /** Override the fire-and-forget refusal receipt sink in tests or an embedding host. */
  recordRefusal?: RecordRemoteMcpRefusal;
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

function createDefaultRuntime(config: CompanyOsRemoteMcpConfig): CompanyOsMcpServer {
  const client = new CompanyOsMcpClient({
    apiBase: config.apiBase,
    bearerToken: config.apiBearerToken,
    principalToken: config.principalToken,
    principalCompanyId: config.principalCompanyId,
    defaultCompanyId: config.companyId,
    actor: config.actor,
    approvalMode: config.approvalMode,
  });

  return createCompanyOsMcpServer({
    client,
    toolScope: config.toolScope,
    loadAuthFiles: false,
    protocol: "mcp_streamable_http",
    reloadAuth: () => {
      // Credential files may rotate, but a rotation that changes the tenant
      // binding is never adopted by an existing remote session.
      loadCompanyOsAuthFiles(process.env, { refreshHostBinding: true });
      client.reloadAuthFromEnv();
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
  if (!config.inboundToken.trim()) {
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
  const createRuntime = options.createRuntime ?? createDefaultRuntime;
  const recordRefusal = options.recordRefusal ?? createDefaultRefusalRecorder(config);
  const allowedHosts = defaultAllowedHosts(config);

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
        sessions.set(sessionId, session);
      },
    });
    transport.onclose = () => {
      const sessionId = transport.sessionId;
      if (sessionId && sessions.get(sessionId) === session) sessions.delete(sessionId);
    };
    return transport;
  };

  const recordAuthenticatedRefusal = (code: string, status: number, toolName?: string): void => {
    const observation = {
      companyId: config.companyId,
      requestId: randomUUID(),
      code,
      status,
      toolName,
    } satisfies RemoteMcpRefusalObservation;
    try {
      void Promise.resolve(recordRefusal(observation)).catch(() => {
        console.error("[company-os-mcp-http] refusal receipt append failed");
      });
    } catch {
      console.error("[company-os-mcp-http] refusal receipt append failed");
    }
  };

  const handle = async (req: IncomingMessage, res: ServerResponse): Promise<void> => {
    const requestPath = (req.url ?? "/").split("?", 1)[0] || "/";
    if (requestPath === "/healthz" && req.method === "GET") {
      writeJson(res, 200, { ok: true, service: "company-os-remote-mcp" });
      return;
    }
    if (requestPath !== config.path) {
      writeJson(res, 404, { error: "not_found" });
      return;
    }

    const authorization = headerValue(req, "authorization");
    if (!hasValidRemoteMcpBearer(authorization, config.inboundToken)) {
      writeJson(
        res,
        401,
        {
          jsonrpc: "2.0",
          error: { code: -32000, message: "Company OS remote MCP bearer authentication required" },
          id: null,
        },
        { "WWW-Authenticate": "Bearer" },
      );
      return;
    }

    const now = Date.now();
    const key = rateLimitKey(req);
    const window = requestWindows.get(key);
    if (!window || now - window.startedAt >= 60_000) {
      requestWindows.set(key, { startedAt: now, count: 1, refusalRecorded: false });
    } else if (window.count >= config.maxRequestsPerMinute) {
      if (!window.refusalRecorded) {
        window.refusalRecorded = true;
        recordAuthenticatedRefusal("remote_mcp_rate_limited", 429);
      }
      writeJson(
        res,
        429,
        { error: "rate_limited" },
        { "Retry-After": "60" },
      );
      return;
    } else {
      window.count += 1;
    }

    let requestToolName: string | undefined;
    try {
      const requestSessionId = sessionHeader(req);
      if (req.method === "POST") {
        const body = await readJsonBody(req, config.maxBodyBytes);
        requestToolName = toolNameFromMessage(body);
        assertMessageCompanyBinding(body, config.companyId);

        if (requestSessionId) {
          const session = sessions.get(requestSessionId);
          if (!session) {
            recordAuthenticatedRefusal("remote_mcp_session_not_found", 404, requestToolName);
            writeMcpError(res, 404, "MCP session was not found");
            return;
          }
          await session.transport.handleRequest(req, res, body);
          return;
        }

        if (!isInitializeRequest(body)) {
          recordAuthenticatedRefusal("remote_mcp_initialization_required", 400, requestToolName);
          writeMcpError(res, 400, "MCP initialization requires a new session");
          return;
        }

        const runtime = createRuntime(config);
        const session = {
          runtime,
          transport: undefined as unknown as StreamableHTTPServerTransport,
          initializedAt: new Date().toISOString(),
        } satisfies RemoteMcpSession;
        session.transport = newTransport(session);
        try {
          await runtime.server.connect(session.transport);
          await session.transport.handleRequest(req, res, body);
        } catch (error) {
          await runtime.server.close().catch(() => {});
          throw error;
        }
        return;
      }

      if (req.method === "GET" || req.method === "DELETE") {
        if (!requestSessionId) {
          recordAuthenticatedRefusal("remote_mcp_session_required", 400);
          writeMcpError(res, 400, "MCP session ID is required");
          return;
        }
        const session = sessions.get(requestSessionId);
        if (!session) {
          recordAuthenticatedRefusal("remote_mcp_session_not_found", 404);
          writeMcpError(res, 404, "MCP session was not found");
          return;
        }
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

  return { httpServer, config, sessions, close };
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
    const runtime = await startCompanyOsRemoteMcpHttpServer();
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
