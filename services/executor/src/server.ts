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
 *   GET  /tools/search                  Search available tools
 *   GET  /tools/describe/:name          Full descriptor for one tool
 *   GET  /sources                       List configured sources
 *   POST /sources                       Add / update a source
 *   GET  /health                        Health check
 */

import * as http from 'node:http';
import { closeSmolVmShellSession, executeCode, reapSmolVmShellSessions, runShellInSmolVm } from './sandbox.js';
import {
  storePendingElicitation,
  storeElicitResponse,
  checkElicitResponse,
  listPendingElicitations,
  sweepExpired,
} from './elicitation.js';
import {
  loadSources,
  saveSources,
  searchTools,
  describeTool,
  callTool,
} from './sources.js';
import type {
  ExecuteRequest,
  ResumeRequest,
  ShellSessionCloseRequest,
  ShellRunRequest,
  ToolSource,
} from './types.js';

const PORT = parseInt(process.env['HSM_EXECUTOR_PORT'] ?? '3849', 10);
const HOST = process.env['HSM_EXECUTOR_HOST'] ?? '127.0.0.1';
const BASE_URL = `http://${HOST}:${PORT}`;
const MAX_REQUEST_BODY_BYTES = Math.max(
  1024,
  parseInt(process.env['HSM_EXECUTOR_MAX_BODY_BYTES'] ?? '1048576', 10) || 1_048_576,
);

/** Callback URL on the harness to notify about elicitation events. */
const ELICITATION_CALLBACK = process.env['HSM_ELICITATION_CALLBACK_URL'] ?? '';

// Pending executions waiting for re-run (executionId → saved request)
const pendingReruns = new Map<string, ExecuteRequest & { code: string }>();

async function readBody(req: http.IncomingMessage): Promise<string> {
  return new Promise((resolve, reject) => {
    const chunks: Buffer[] = [];
    let total = 0;
    req.on('data', (c: Buffer) => {
      total += c.length;
      if (total > MAX_REQUEST_BODY_BYTES) {
        reject(new Error(`request body exceeds ${MAX_REQUEST_BODY_BYTES} bytes`));
        req.destroy();
        return;
      }
      chunks.push(c);
    });
    req.on('end', () => resolve(Buffer.concat(chunks).toString('utf-8')));
    req.on('error', reject);
  });
}

function json(res: http.ServerResponse, status: number, body: unknown): void {
  const payload = JSON.stringify(body);
  res.writeHead(status, { 'Content-Type': 'application/json' });
  res.end(payload);
}

/** Notify the harness (or any callback URL) about a pending elicitation. */
async function notifyElicitation(payload: unknown): Promise<void> {
  if (!ELICITATION_CALLBACK) return;
  try {
    await fetch(ELICITATION_CALLBACK, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(payload),
      signal: AbortSignal.timeout(5_000),
    });
  } catch (err) {
    console.error('[executor] elicitation callback failed:', err);
  }
}

async function handleExecute(
  req: http.IncomingMessage,
  res: http.ServerResponse,
): Promise<void> {
  const body = await readBody(req);
  let execReq: ExecuteRequest;
  try {
    execReq = JSON.parse(body) as ExecuteRequest;
  } catch {
    json(res, 400, { error: 'Invalid JSON' });
    return;
  }

  const result = await executeCode(execReq, BASE_URL);

  if (result.status === 'waiting_for_interaction' && result.interaction) {
    // Store for re-run
    pendingReruns.set(result.executionId, { ...execReq, executionId: result.executionId });
    storePendingElicitation(result.executionId, result.interaction);

    // Notify harness callback so it can surface this to the operator console
    await notifyElicitation({
      event_type: 'elicitation_request',
      executionId: result.executionId,
      interaction: result.interaction,
      ts_ms: Date.now(),
    });
  }

  json(res, 200, result);
}

async function handleShellRun(
  req: http.IncomingMessage,
  res: http.ServerResponse,
): Promise<void> {
  const body = await readBody(req);
  let shellReq: ShellRunRequest;
  try {
    shellReq = JSON.parse(body) as ShellRunRequest;
  } catch {
    json(res, 400, { error: 'Invalid JSON' });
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
    json(res, 400, { error: 'Invalid JSON' });
    return;
  }
  const result = await closeSmolVmShellSession(closeReq.sessionKey);
  json(res, result.ok ? 200 : 500, result);
}

async function handleResume(
  req: http.IncomingMessage,
  res: http.ServerResponse,
): Promise<void> {
  const body = await readBody(req);
  let resumeReq: ResumeRequest;
  try {
    resumeReq = JSON.parse(body) as ResumeRequest;
  } catch {
    json(res, 400, { error: 'Invalid JSON' });
    return;
  }

  const { executionId, action, content } = resumeReq;

  // Store the user's response so tools.elicit() returns it on re-run
  const stored = storeElicitResponse(executionId, { action, content });
  if (!stored) {
    json(res, 404, { error: `No pending elicitation for ${executionId}` });
    return;
  }

  // Re-run the saved code
  const savedReq = pendingReruns.get(executionId);
  if (!savedReq) {
    json(res, 404, { error: `No saved execution for ${executionId}` });
    return;
  }
  pendingReruns.delete(executionId);

  const result = await executeCode(savedReq, BASE_URL);
  json(res, 200, result);
}

async function handleElicitCheck(
  req: http.IncomingMessage,
  res: http.ServerResponse,
): Promise<void> {
  const body = await readBody(req);
  const payload = JSON.parse(body) as { executionId: string };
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
  const stored = storeElicitResponse(executionId, {
    action: payload.action as ResumeRequest['action'],
    content: payload.content,
  });
  if (!stored) {
    json(res, 404, { error: `No pending elicitation for ${executionId}` });
    return;
  }
  json(res, 200, { ok: true });
}

export function startServer(): http.Server {
  // Sweep expired elicitations every 5 minutes
  setInterval(sweepExpired, 5 * 60 * 1000).unref();
  // Reap expired SmolVM shell leases every 30 seconds.
  setInterval(() => {
    reapSmolVmShellSessions().catch((err) => {
      console.error('[executor] smolvm shell lease reap failed:', err);
    });
  }, 30_000).unref();

  const server = http.createServer(async (req, res) => {
    const url = req.url ?? '/';
    const method = req.method ?? 'GET';

    try {
      // POST /execute
      if (method === 'POST' && url === '/execute') {
        await handleExecute(req, res);
      } else if (method === 'POST' && url === '/shell/run') {
        await handleShellRun(req, res);
      } else if (method === 'POST' && url === '/shell/session/close') {
        await handleShellSessionClose(req, res);

      // POST /resume
      } else if (method === 'POST' && url === '/resume') {
        await handleResume(req, res);

      // POST /elicit/check — called by runtime inside sandbox
      } else if (method === 'POST' && url === '/elicit/check') {
        await handleElicitCheck(req, res);

      // POST /elicit/respond/:executionId — called by harness/Rust
      } else if (method === 'POST' && url.startsWith('/elicit/respond/')) {
        const executionId = decodeURIComponent(url.slice('/elicit/respond/'.length));
        await handleElicitRespond(executionId, req, res);

      // GET /elicit/pending
      } else if (method === 'GET' && url === '/elicit/pending') {
        json(res, 200, listPendingElicitations());

      // POST /tools/call
      } else if (method === 'POST' && url === '/tools/call') {
        const body = await readBody(req);
        const { tool, params } = JSON.parse(body) as { tool: string; params: unknown };
        const result = await callTool(tool, params);
        json(res, 200, result);

      // GET /tools/search?q=...
      } else if (method === 'GET' && url.startsWith('/tools/search')) {
        const q = new URL(url, `http://${HOST}`).searchParams.get('q') ?? '';
        const tools = await searchTools(q);
        json(res, 200, tools);

      // GET /tools/describe/:name
      } else if (method === 'GET' && url.startsWith('/tools/describe/')) {
        const name = decodeURIComponent(url.slice('/tools/describe/'.length).split('?')[0]);
        const descriptor = await describeTool(name);
        if (!descriptor) {
          json(res, 404, { error: `Tool not found: ${name}` });
        } else {
          json(res, 200, descriptor);
        }

      // GET /sources
      } else if (method === 'GET' && url.startsWith('/sources')) {
        const sources = await loadSources();
        json(res, 200, sources);

      // POST /sources
      } else if (method === 'POST' && url === '/sources') {
        const body = await readBody(req);
        const source = JSON.parse(body) as ToolSource;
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
      } else if (method === 'GET' && url === '/health') {
        json(res, 200, { status: 'ok', service: 'executor', port: PORT });

      } else {
        json(res, 404, { error: 'Not found' });
      }
    } catch (err) {
      console.error('[executor] unhandled error:', err);
      if (!res.headersSent) {
        json(res, 500, { error: String(err) });
      }
    }
  });

  server.listen(PORT, HOST, () => {
    console.log(`[executor] listening on http://${HOST}:${PORT}  (pid ${process.pid})`);
  });

  return server;
}
