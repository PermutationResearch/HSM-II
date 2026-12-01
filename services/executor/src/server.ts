/**
 * Executor HTTP server.
 *
 * Endpoints:
 *   POST /execute                       Run TypeScript code in sandbox
 *   POST /resume                        Re-run after user responded to elicitation
 *   POST /elicit/check                  Check if a response is stored (called by runtime)
 *   POST /elicit/respond/:executionId   Store user's response (called by Rust/console)
 *   GET  /elicit/pending                List all pending elicitations
 *   POST /tools/call                    Call a tool on a configured source
 *   POST /mcp                            Company OS model-neutral MCP adapter
 *   GET  /tools/search                  Search available tools
 *   GET  /tools/describe/:name          Full descriptor for one tool
 *   GET  /sources                       List configured sources
 *   POST /sources                       Add / update a source
 *   GET  /health                        Health check
 *   POST   /code-mode/session           Spawn a sandboxed code-mode host
 *   POST   /code-mode/session/:id/send  Write one NDJSON protocol line
 *   GET    /code-mode/session/:id/next  Read the next protocol line (long-poll)
 *   DELETE /code-mode/session/:id       Terminate the host
 *   POST   /python/session              Spawn a persistent sandboxed Python interpreter
 *   POST   /python/session/:id/execute  Execute one serialized Python cell
 *   GET    /python/session/:id          Inspect session state
 *   DELETE /python/session/:id          Terminate the interpreter
 */

import * as http from "node:http";
import { CodeModeSessionError, codeModeSessions } from "./code-mode-sessions.js";
import {
  closeSmolVmShellSession,
  executeCode,
  reapSmolVmShellSessions,
  runShellInSmolVm,
  sandboxSupportsHostTermination,
} from "./sandbox.js";
import {
  storePendingElicitation,
  storeElicitResponse,
  prepareElicitResume,
  clearElicitationState,
  checkElicitResponse,
  isElicitAction,
  listPendingElicitations,
  sweepExpired,
} from "./elicitation.js";
import {
  loadSources,
  saveSources,
  searchTools,
  describeTool,
  listAllTools,
  callTool,
  listPublicSources,
  registerExecutionSource,
  removeExecutionSources,
} from "./sources.js";
import {
  EXECUTION_SCOPED_SOURCE_NAMES,
  executionSourceRegistry,
  executionSourceMutationAuthorized,
} from "./source-registry.js";
import { ExecutionEvidenceStore } from "./execution-evidence.js";
import { executorControlAuthorized, routeRequiresExecutorControl } from "./executor-control.js";
import { shouldRemoveExecutionSourcesAfterResult } from "./execution-lifecycle.js";
import {
  recordTerminalEvidence,
  recordToolCallWithEvidence,
  runExecutionWithEvidence,
  type TerminalEvidenceBody,
  type ToolCallEvidenceBody,
} from "./execution-boundary.js";
import { handleCompanyOsMcpRequest, parseCompanyOsExecutorIdentity } from "./mcp-http.js";
import type {
  ExecuteRequest,
  ResumeRequest,
  ShellSessionCloseRequest,
  ShellRunRequest,
  ToolSource,
} from "./types.js";
import { PersistentPythonSessionRegistry, PythonSessionError } from "./python-sessions.js";
import {
  runCapabilities,
  runEvidenceRecord,
  runScopedExecuteRequest,
  type RunCapability,
} from "./run-capabilities.js";
import type { ExecutorToolResultPayload } from "./mcp-response.js";

const PORT = parseInt(process.env["HSM_EXECUTOR_PORT"] ?? "3849", 10);
const HOST = process.env["HSM_EXECUTOR_HOST"] ?? "127.0.0.1";
const BASE_URL = `http://${HOST}:${PORT}`;
const MAX_REQUEST_BODY_BYTES = Math.max(
  1024,
  parseInt(process.env["HSM_EXECUTOR_MAX_BODY_BYTES"] ?? "1048576", 10) || 1_048_576,
);

/** Callback URL on the harness to notify about elicitation events. */
const ELICITATION_CALLBACK = process.env["HSM_ELICITATION_CALLBACK_URL"] ?? "";

// Pending executions waiting for re-run (executionId → saved request)
const pendingReruns = new Map<string, ExecuteRequest & { code: string }>();
const executionEvidence = new ExecutionEvidenceStore();
let persistentPythonSessions: PersistentPythonSessionRegistry | undefined;

function pythonSessions(): PersistentPythonSessionRegistry {
  persistentPythonSessions ??= new PersistentPythonSessionRegistry();
  return persistentPythonSessions;
}

function authorizeExecutionMetadata(parsed: URL): string | undefined {
  const executionId = parsed.searchParams.get("executionId") ?? undefined;
  if (!executionId) return undefined;
  const evidenceToken = parsed.searchParams.get("evidenceToken") ?? "";
  executionEvidence.authorize(executionId, evidenceToken);
  return executionId;
}

async function readBody(req: http.IncomingMessage): Promise<string> {
  return new Promise((resolve, reject) => {
    const chunks: Buffer[] = [];
    let total = 0;
    req.on("data", (c: Buffer) => {
      total += c.length;
      if (total > MAX_REQUEST_BODY_BYTES) {
        reject(new Error(`request body exceeds ${MAX_REQUEST_BODY_BYTES} bytes`));
        req.destroy();
        return;
      }
      chunks.push(c);
    });
    req.on("end", () => resolve(Buffer.concat(chunks).toString("utf-8")));
    req.on("error", reject);
  });
}

function json(res: http.ServerResponse, status: number, body: unknown): void {
  const payload = JSON.stringify(body);
  res.writeHead(status, { "Content-Type": "application/json" });
  res.end(payload);
}

/** Preserve typed kernel-stop evidence at the host HTTP seam. */
function sessionFailureBody(error: unknown): Record<string, unknown> {
  const body: Record<string, unknown> = {
    error: error instanceof Error ? error.message : String(error),
  };
  if (error instanceof CodeModeSessionError && error.stop) {
    body.stop = error.stop;
  }
  if (error instanceof PythonSessionError) {
    if (error.stop) body.stop = error.stop;
    if (error.executionId) body.executionId = error.executionId;
    if (error.executionEvidence) body.executionEvidence = error.executionEvidence;
  }
  return body;
}

/** Notify the harness (or any callback URL) about a pending elicitation. */
async function notifyElicitation(payload: unknown): Promise<void> {
  if (!ELICITATION_CALLBACK) return;
  try {
    await fetch(ELICITATION_CALLBACK, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(payload),
      signal: AbortSignal.timeout(5_000),
    });
  } catch (err) {
    console.error("[executor] elicitation callback failed:", err);
  }
}

async function handleExecute(
  req: http.IncomingMessage,
  res: http.ServerResponse,
  runCapability?: RunCapability,
): Promise<void> {
  const body = await readBody(req);
  let execReq: ExecuteRequest;
  try {
    execReq = JSON.parse(body) as ExecuteRequest;
  } catch {
    json(res, 400, { error: "Invalid JSON" });
    return;
  }

  if (runCapability) {
    try {
      execReq = runScopedExecuteRequest(execReq, runCapability);
    } catch {
      json(res, 400, { code: "run_execution_contract", error: "run execution accepts code only" });
      return;
    }
  } else if (!execReq || typeof execReq.code !== "string") {
    json(res, 400, { code: "invalid_execution", error: "code is required" });
    return;
  } else if (
    execReq.timeout !== undefined &&
    (!Number.isSafeInteger(execReq.timeout) || execReq.timeout < 1 || execReq.timeout > 120_000)
  ) {
    json(res, 400, { code: "invalid_timeout", error: "timeout must be 1..120000 milliseconds" });
    return;
  }

  // A run-token execution is journaled by the executor itself; the caller
  // never writes its own evidence (see run-capabilities.ts).
  runCapability?.evidence.begin();
  let result: Awaited<ReturnType<typeof runExecutionWithEvidence>>;
  try {
    result = await runExecutionWithEvidence(
      execReq,
      (scopedRequest, evidenceToken, terminalSignal, recordSandbox, recordCleanup) =>
        executeCode(
          scopedRequest,
          BASE_URL,
          evidenceToken,
          terminalSignal,
          recordSandbox,
          recordCleanup,
        ),
      executionEvidence,
      { terminalAbortSupported: sandboxSupportsHostTermination() },
    );
  } catch (error) {
    runCapability?.evidence.abandon();
    throw error;
  }
  if (runCapability) {
    const delivered = JSON.parse(JSON.stringify(result)) as ExecutorToolResultPayload;
    runCapability.evidence.finish(runEvidenceRecord(runCapability, delivered));
  }

  if (result.status === "waiting_for_interaction" && result.interaction) {
    // Store for re-run
    pendingReruns.set(result.executionId, { ...execReq, executionId: result.executionId });
    storePendingElicitation(result.executionId, result.interaction);

    // Notify harness callback so it can surface this to the operator console
    await notifyElicitation({
      event_type: "elicitation_request",
      executionId: result.executionId,
      interaction: result.interaction,
      ts_ms: Date.now(),
    });
  } else if (shouldRemoveExecutionSourcesAfterResult(result)) {
    removeExecutionSources(result.executionId);
  }

  json(res, 200, result);
}

async function handleShellRun(req: http.IncomingMessage, res: http.ServerResponse): Promise<void> {
  const body = await readBody(req);
  let shellReq: ShellRunRequest;
  try {
    shellReq = JSON.parse(body) as ShellRunRequest;
  } catch {
    json(res, 400, { error: "Invalid JSON" });
    return;
  }
  const result = await runShellInSmolVm(shellReq);
  json(res, result.ok ? 200 : 500, result);
}

async function handleShellSessionClose(
  req: http.IncomingMessage,
  res: http.ServerResponse,
): Promise<void> {
  const body = await readBody(req);
  let closeReq: ShellSessionCloseRequest;
  try {
    closeReq = JSON.parse(body) as ShellSessionCloseRequest;
  } catch {
    json(res, 400, { error: "Invalid JSON" });
    return;
  }
  const result = await closeSmolVmShellSession(closeReq.sessionKey);
  json(res, result.ok ? 200 : 500, result);
}

async function handleResume(req: http.IncomingMessage, res: http.ServerResponse): Promise<void> {
  const body = await readBody(req);
  let resumeReq: ResumeRequest;
  try {
    resumeReq = JSON.parse(body) as ResumeRequest;
  } catch {
    json(res, 400, { error: "Invalid JSON" });
    return;
  }

  const { executionId, action, content } = resumeReq;
  if (!isElicitAction(action)) {
    json(res, 400, { error: "Invalid elicitation action" });
    return;
  }

  // Check the saved execution before mutating elicitation state.
  const savedReq = pendingReruns.get(executionId);
  if (!savedReq) {
    json(res, 404, { error: `No saved execution for ${executionId}` });
    return;
  }
  // Accept either a direct resume response or one already proxied through
  // /elicit/respond by the operator-facing Console/harness.
  if (!prepareElicitResume(executionId, { action, content })) {
    json(res, 404, { error: `No pending elicitation for ${executionId}` });
    return;
  }
  pendingReruns.delete(executionId);

  const result = await runExecutionWithEvidence(
    savedReq,
    (scopedRequest, evidenceToken, terminalSignal, recordSandbox, recordCleanup) =>
      executeCode(
        scopedRequest,
        BASE_URL,
        evidenceToken,
        terminalSignal,
        recordSandbox,
        recordCleanup,
      ),
    executionEvidence,
    { terminalAbortSupported: sandboxSupportsHostTermination() },
  );
  if (result.status === "waiting_for_interaction" && result.interaction) {
    pendingReruns.set(result.executionId, savedReq);
    storePendingElicitation(result.executionId, result.interaction);
    await notifyElicitation({
      event_type: "elicitation_request",
      executionId: result.executionId,
      interaction: result.interaction,
      ts_ms: Date.now(),
    });
  } else if (shouldRemoveExecutionSourcesAfterResult(result)) {
    clearElicitationState(result.executionId);
    removeExecutionSources(result.executionId);
  } else {
    clearElicitationState(result.executionId);
  }
  json(res, 200, result);
}

async function handleElicitCheck(
  req: http.IncomingMessage,
  res: http.ServerResponse,
): Promise<void> {
  const body = await readBody(req);
  const payload = JSON.parse(body) as { executionId: string; evidenceToken: string };
  executionEvidence.authorize(payload.executionId, payload.evidenceToken);
  const result = checkElicitResponse(payload.executionId);
  json(res, 200, result);
}

async function handleElicitRespond(
  executionId: string,
  req: http.IncomingMessage,
  res: http.ServerResponse,
): Promise<void> {
  const body = await readBody(req);
  const payload = JSON.parse(body) as { action: string; content?: unknown };
  if (!isElicitAction(payload.action)) {
    json(res, 400, { error: "Invalid elicitation action" });
    return;
  }
  const stored = storeElicitResponse(executionId, {
    action: payload.action,
    content: payload.content,
  });
  if (!stored) {
    json(res, 404, { error: `No pending elicitation for ${executionId}` });
    return;
  }
  json(res, 200, { ok: true });
}

async function handleCompanyOsMcp(
  req: http.IncomingMessage,
  res: http.ServerResponse,
): Promise<void> {
  let request: unknown;
  try {
    request = JSON.parse(await readBody(req));
  } catch {
    json(res, 400, {
      jsonrpc: "2.0",
      id: null,
      error: { code: -32700, message: "Executor MCP request must be valid JSON" },
    });
    return;
  }

  const identity = parseCompanyOsExecutorIdentity(req.headers);
  const response = await handleCompanyOsMcpRequest(
    request,
    identity,
    {
      listTools: () => listAllTools(),
      callTool: (tool, params, recordSource) => {
        if (!identity) throw new Error("Company OS Executor identity is required");
        executionSourceRegistry.touch(identity.executionId);
        return callTool(identity.executionId, tool, params, recordSource);
      },
      onError: (error) => {
        console.error("[executor] Company OS MCP adapter failed:", error);
      },
    },
    executionEvidence,
  );
  json(res, 200, response);
}

export function startServer(): http.Server {
  // Sweep expired elicitations every 5 minutes
  setInterval(
    () => {
      for (const executionId of sweepExpired()) {
        pendingReruns.delete(executionId);
        removeExecutionSources(executionId);
      }
    },
    5 * 60 * 1000,
  ).unref();
  setInterval(() => executionSourceRegistry.sweepExpired(), 60_000).unref();
  // Reap expired SmolVM shell leases every 30 seconds.
  setInterval(() => {
    reapSmolVmShellSessions().catch((err) => {
      console.error("[executor] smolvm shell lease reap failed:", err);
    });
  }, 30_000).unref();
  // Reap idle code-mode sessions so a crashed driver cannot leak host
  // processes holding a sandboxed workspace open.
  setInterval(() => void codeModeSessions.sweepIdle(), 60_000).unref();
  setInterval(() => void persistentPythonSessions?.sweepIdle(), 60_000).unref();

  const server = http.createServer(async (req, res) => {
    const url = req.url ?? "/";
    const method = req.method ?? "GET";

    try {
      const hostControl = executorControlAuthorized(req.headers.authorization);
      const runCapability =
        method === "POST" && url === "/execute"
          ? runCapabilities.authorize(req.headers.authorization)
          : undefined;
      if (routeRequiresExecutorControl(method, url) && !hostControl && !runCapability) {
        json(res, 401, {
          code: "executor_control_unauthorized",
          error: "executor control unauthorized",
        });
        return;
      }

      // POST /execute
      if (method === "POST" && url === "/execute") {
        await handleExecute(req, res, runCapability);
      } else if (method === "POST" && url === "/runs/register") {
        try {
          const body = JSON.parse(await readBody(req));
          runCapabilities.register(body);
          json(res, 201, { registered: true });
        } catch (error) {
          json(res, 400, {
            code: "invalid_run_capability",
            error: error instanceof Error ? error.message : String(error),
          });
        }
      } else if (method === "POST" && url === "/runs/revoke") {
        const body = JSON.parse(await readBody(req)) as { token?: string };
        if (!body.token || !/^[0-9a-f]{64}$/i.test(body.token)) {
          json(res, 400, { code: "invalid_run_capability", error: "run token is invalid" });
          return;
        }
        runCapabilities.revoke(body.token);
        json(res, 200, { revoked: true });
      } else if (method === "POST" && url === "/runs/close") {
        const body = JSON.parse(await readBody(req)) as { token?: string };
        if (!body.token || !/^[0-9a-f]{64}$/i.test(body.token)) {
          json(res, 400, { code: "invalid_run_capability", error: "run token is invalid" });
          return;
        }
        const evidence = runCapabilities.close(body.token);
        if (!evidence) {
          json(res, 404, {
            code: "unknown_run_capability",
            error: "run capability is unknown, expired, or closed",
          });
          return;
        }
        json(res, 200, evidence);
      } else if (method === "POST" && url === "/shell/run") {
        await handleShellRun(req, res);
      } else if (method === "POST" && url === "/shell/session/close") {
        await handleShellSessionClose(req, res);

        // POST /resume
      } else if (method === "POST" && url === "/resume") {
        await handleResume(req, res);

        // POST /elicit/check — called by runtime inside sandbox
      } else if (method === "POST" && url === "/elicit/check") {
        await handleElicitCheck(req, res);

        // POST /elicit/respond/:executionId — called by harness/Rust
      } else if (method === "POST" && url.startsWith("/elicit/respond/")) {
        const executionId = decodeURIComponent(url.slice("/elicit/respond/".length));
        await handleElicitRespond(executionId, req, res);

        // GET /elicit/pending
      } else if (method === "GET" && url === "/elicit/pending") {
        json(res, 200, listPendingElicitations());

        // ---- Governed code-mode sessions (bead b5l transport bridge) --------
        // The Rust CodeModeDriver drives a sandboxed host through these; the
        // wire format is the unchanged NDJSON protocol, one line per call.

        // POST /code-mode/session  { workspaceRoot } -> { sessionId }
      } else if (method === "POST" && url === "/code-mode/session") {
        const body = JSON.parse(await readBody(req)) as { workspaceRoot?: string };
        if (!body.workspaceRoot) {
          json(res, 400, { error: "workspaceRoot is required" });
          return;
        }
        try {
          json(res, 200, await codeModeSessions.create(body.workspaceRoot));
        } catch (error) {
          json(res, 400, { error: error instanceof Error ? error.message : String(error) });
        }

        // POST /code-mode/session/:id/send   { ...protocol message }
      } else if (
        method === "POST" &&
        url.startsWith("/code-mode/session/") &&
        url.endsWith("/send")
      ) {
        const id = decodeURIComponent(url.slice("/code-mode/session/".length, -"/send".length));
        const message = JSON.parse(await readBody(req)) as unknown;
        try {
          codeModeSessions.send(id, message);
          json(res, 200, { ok: true });
        } catch (error) {
          json(res, 404, { error: error instanceof Error ? error.message : String(error) });
        }

        // GET /code-mode/session/:id/next?wait_ms=  -> {line}|{eof}|{pending}
      } else if (
        method === "GET" &&
        url.startsWith("/code-mode/session/") &&
        url.includes("/next")
      ) {
        const parsed = new URL(url, `http://${HOST}`);
        const id = decodeURIComponent(
          parsed.pathname.slice("/code-mode/session/".length, -"/next".length),
        );
        const waitMs = Math.min(
          Math.max(Number(parsed.searchParams.get("wait_ms") ?? 5000) || 5000, 100),
          30_000,
        );
        try {
          json(res, 200, await codeModeSessions.next(id, waitMs));
        } catch (error) {
          // A protocol failure poisons the session; report it so the
          // driver fails the cell closed rather than hanging.
          json(res, 409, sessionFailureBody(error));
        }

        // DELETE /code-mode/session/:id
      } else if (method === "DELETE" && url.startsWith("/code-mode/session/")) {
        const id = decodeURIComponent(url.slice("/code-mode/session/".length));
        const terminated = await codeModeSessions.terminate(id);
        json(res, terminated ? 200 : 409, { terminated });

        // ---- Persistent governed Python sessions --------------------------
      } else if (method === "POST" && url === "/python/session") {
        const body = JSON.parse(await readBody(req)) as { workspaceRoot?: string };
        if (!body.workspaceRoot) {
          json(res, 400, { error: "workspaceRoot is required" });
          return;
        }
        try {
          json(res, 200, await pythonSessions().create(body.workspaceRoot));
        } catch (error) {
          json(res, 400, { error: error instanceof Error ? error.message : String(error) });
        }
      } else if (
        method === "POST" &&
        url.startsWith("/python/session/") &&
        url.endsWith("/execute")
      ) {
        const id = decodeURIComponent(url.slice("/python/session/".length, -"/execute".length));
        const body = JSON.parse(await readBody(req)) as { code?: string };
        if (!body.code) {
          json(res, 400, { error: "code is required" });
          return;
        }
        try {
          json(res, 200, await pythonSessions().execute(id, body.code));
        } catch (error) {
          json(res, 409, sessionFailureBody(error));
        }
      } else if (method === "GET" && url.startsWith("/python/session/")) {
        const id = decodeURIComponent(url.slice("/python/session/".length).split("?")[0]);
        try {
          json(res, 200, pythonSessions().inspect(id));
        } catch (error) {
          json(res, 404, { error: error instanceof Error ? error.message : String(error) });
        }
      } else if (method === "DELETE" && url.startsWith("/python/session/")) {
        const id = decodeURIComponent(url.slice("/python/session/".length));
        const closed = await pythonSessions().close(id);
        json(res, closed ? 200 : 404, { closed });

        // POST /tools/call
      } else if (method === "POST" && url === "/tools/call") {
        const body = await readBody(req);
        const toolCall = JSON.parse(body) as ToolCallEvidenceBody;
        const result = await recordToolCallWithEvidence(
          toolCall,
          (tool, params, recordSource) => {
            executionSourceRegistry.touch(toolCall.executionId);
            return callTool(toolCall.executionId, tool, params, recordSource);
          },
          executionEvidence,
        );
        json(res, 200, result);

        // POST /mcp — model-neutral Company OS integration adapter
      } else if (method === "POST" && url === "/mcp") {
        await handleCompanyOsMcp(req, res);

        // POST /tools/done — structured terminal boundary for sandboxed code
      } else if (method === "POST" && url === "/tools/done") {
        const body = await readBody(req);
        const terminal = JSON.parse(body) as TerminalEvidenceBody;
        json(res, 200, recordTerminalEvidence(terminal, executionEvidence));

        // GET /tools/search?q=...
      } else if (method === "GET" && url.startsWith("/tools/search")) {
        const parsed = new URL(url, `http://${HOST}`);
        const q = parsed.searchParams.get("q") ?? "";
        const executionId = authorizeExecutionMetadata(parsed);
        const tools = await searchTools(q, executionId);
        json(res, 200, tools);

        // GET /tools/describe/:name
      } else if (method === "GET" && url.startsWith("/tools/describe/")) {
        const name = decodeURIComponent(url.slice("/tools/describe/".length).split("?")[0]);
        const parsed = new URL(url, `http://${HOST}`);
        const executionId = authorizeExecutionMetadata(parsed);
        const descriptor = await describeTool(name, executionId);
        if (!descriptor) {
          json(res, 404, { error: `Tool not found: ${name}` });
        } else {
          json(res, 200, descriptor);
        }

        // GET /sources
      } else if (method === "GET" && url.startsWith("/sources")) {
        const parsed = new URL(url, `http://${HOST}`);
        const executionId = authorizeExecutionMetadata(parsed);
        const sources = await listPublicSources(executionId);
        json(res, 200, sources);

        // Execution-scoped sources never enter the global persisted registry.
      } else if (method === "POST" && url.startsWith("/executions/") && url.endsWith("/sources")) {
        if (!executionSourceMutationAuthorized(req.headers.authorization)) {
          json(res, 401, { error: "execution source mutation unauthorized" });
          return;
        }
        const encodedId = url.slice("/executions/".length, -"/sources".length);
        const executionId = decodeURIComponent(encodedId.replace(/\/$/, ""));
        if (executionEvidence.isActive(executionId)) {
          json(res, 409, { error: "execution source is active" });
          return;
        }
        const source = JSON.parse(await readBody(req)) as ToolSource;
        registerExecutionSource(executionId, source);
        json(res, 200, { ok: true });
      } else if (
        method === "DELETE" &&
        url.startsWith("/executions/") &&
        url.endsWith("/sources")
      ) {
        if (!executionSourceMutationAuthorized(req.headers.authorization)) {
          json(res, 401, { error: "execution source mutation unauthorized" });
          return;
        }
        const encodedId = url.slice("/executions/".length, -"/sources".length);
        const executionId = decodeURIComponent(encodedId.replace(/\/$/, ""));
        if (executionEvidence.isActive(executionId)) {
          json(res, 409, { error: "execution source is active" });
          return;
        }
        removeExecutionSources(executionId);
        json(res, 200, { ok: true });

        // POST /sources
      } else if (method === "POST" && url === "/sources") {
        if (!executionSourceMutationAuthorized(req.headers.authorization)) {
          json(res, 401, { error: "source mutation unauthorized" });
          return;
        }
        const body = await readBody(req);
        const source = JSON.parse(body) as ToolSource;
        if (EXECUTION_SCOPED_SOURCE_NAMES.has(source.name)) {
          json(res, 400, { error: "source must be registered in an execution scope" });
          return;
        }
        const existing = await loadSources();
        const idx = existing.findIndex((s) => s.name === source.name);
        if (idx >= 0) {
          existing[idx] = source;
        } else {
          existing.push(source);
        }
        await saveSources(existing);
        json(res, 200, { ok: true });

        // GET /health
      } else if (method === "GET" && url === "/health") {
        json(res, 200, { status: "ok", service: "executor", port: PORT });
      } else {
        json(res, 404, { error: "Not found" });
      }
    } catch (err) {
      console.error("[executor] unhandled error:", err);
      if (!res.headersSent) {
        json(res, 500, { error: String(err) });
      }
    }
  });

  server.listen(PORT, HOST, () => {
    console.log(`[executor] listening on http://${HOST}:${PORT}  (pid ${process.pid})`);
  });
  server.on("close", () => void persistentPythonSessions?.closeAll());

  return server;
}
