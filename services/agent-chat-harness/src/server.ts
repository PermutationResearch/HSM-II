import { sessionStorageStatus, warnLegacySessions } from './session_storage.js';
/**
 * HTTP harness for Company OS agent-chat — mirrors **`services/claude-harness/src/server.ts`** layout:
 * **`POST /run`**, **`GET /sessions`**, **`GET /sessions/.../history`**,
 * **`DELETE /sessions/:id`**, **`POST /sessions/:id/replay`**, **`GET /health`**.
 */
import * as http from 'node:http';
import { timingSafeEqual } from 'node:crypto';
import { deleteSession, getSessionHistory, listSessions, parseNdjsonLines, streamAgentChatRun } from './runner.js';
import type { AgentChatRunRequest } from './types.js';
import { validateHostModelBinding } from './host-model-binding.js';

const PORT = parseInt(process.env['HSM_AGENT_CHAT_HARNESS_PORT'] ?? '3849', 10);
const HOST = process.env['HSM_AGENT_CHAT_HARNESS_HOST'] ?? '127.0.0.1';
const MAX_REQUEST_BODY_BYTES = Math.max(
  1024,
  parseInt(process.env['HSM_AGENT_CHAT_HARNESS_MAX_BODY_BYTES'] ?? '1048576', 10) || 1_048_576,
);

function json(res: http.ServerResponse, status: number, body: unknown): void {
  res.writeHead(status, { 'Content-Type': 'application/json; charset=utf-8' });
  res.end(JSON.stringify(body));
}

function controlAuthorized(authorization: string | undefined): boolean {
  const expected = process.env['HSM_EXECUTOR_CONTROL_TOKEN']?.trim();
  if (!expected || !authorization?.startsWith('Bearer ')) return false;
  const supplied = authorization.slice('Bearer '.length);
  const expectedBytes = Buffer.from(expected);
  const suppliedBytes = Buffer.from(supplied);
  return expectedBytes.length === suppliedBytes.length && timingSafeEqual(expectedBytes, suppliedBytes);
}

async function readBody(req: http.IncomingMessage): Promise<string> {
  return new Promise((resolve, reject) => {
    const chunks: Buffer[] = [];
    let total = 0;
    req.on('data', (chunk: Buffer) => {
      total += chunk.length;
      if (total > MAX_REQUEST_BODY_BYTES) {
        reject(new Error(`request body exceeds ${MAX_REQUEST_BODY_BYTES} bytes`));
        req.destroy();
        return;
      }
      chunks.push(chunk);
    });
    req.on('end', () => resolve(Buffer.concat(chunks).toString('utf-8')));
    req.on('error', reject);
  });
}

async function handleRun(req: http.IncomingMessage, res: http.ServerResponse): Promise<void> {
  let runReq: AgentChatRunRequest;
  try {
    const body = await readBody(req);
    runReq = JSON.parse(body) as AgentChatRunRequest;
  } catch (e) {
    res.writeHead(400, { 'Content-Type': 'text/plain; charset=utf-8' });
    res.end(`Invalid JSON: ${String(e)}`);
    return;
  }

  const hasTurn =
    Boolean((runReq.message ?? '').trim()) || Boolean(runReq.notes && runReq.notes.length > 0);
  try {
    validateHostModelBinding(runReq.host_model_binding);
  } catch (error) {
    json(res, 400, {
      error: 'host_model_binding_required',
      message: error instanceof Error ? error.message : String(error),
    });
    return;
  }
  if (
    !runReq.run_id?.trim() ||
    !runReq.company_id?.trim() ||
    !runReq.task_id?.trim() ||
    !runReq.persona?.trim() ||
    !hasTurn
  ) {
    res.writeHead(400, { 'Content-Type': 'application/json' });
    res.end(
      JSON.stringify({
        error:
          'run_id, company_id, task_id, persona required; provide message and/or notes with at least one turn',
      }),
    );
    return;
  }

  res.writeHead(200, {
    'Content-Type': 'application/x-ndjson; charset=utf-8',
    'Transfer-Encoding': 'chunked',
    'Cache-Control': 'no-cache',
    'X-Run-Id': runReq.run_id,
    // Align with claude-harness (`X-Task-Id`) for log correlators.
    'X-Task-Id': runReq.run_id,
  });

  try {
    await streamAgentChatRun(runReq, async (line) => {
      res.write(line);
    });
  } catch (err) {
    const fallback =
      JSON.stringify({
        type: 'error',
        message: String(err),
      }) + '\n';
    res.write(fallback);
  }

  res.end();
}

async function handleHistory(runId: string, res: http.ServerResponse): Promise<void> {
  const session = await getSessionHistory(runId);
  if (!session) {
    json(res, 404, { error: 'session not found', run_id: runId });
    return;
  }
  json(res, 200, session);
}

async function handleListSessions(res: http.ServerResponse): Promise<void> {
  const runIds = await listSessions();
  json(res, 200, { run_ids: runIds, count: runIds.length });
}

async function handleDeleteSession(runId: string, res: http.ServerResponse): Promise<void> {
  const deleted = await deleteSession(runId);
  if (!deleted) {
    json(res, 404, { error: 'session not found', run_id: runId });
    return;
  }
  json(res, 200, { deleted: true, run_id: runId });
}

/**
 * Replay stored raw_lines from a persisted session back to the client as NDJSON.
 * Useful for debugging consumers without re-running the live Console endpoint.
 */
async function handleReplay(runId: string, res: http.ServerResponse): Promise<void> {
  const session = await getSessionHistory(runId);
  if (!session) {
    json(res, 404, { error: 'session not found', run_id: runId });
    return;
  }

  res.writeHead(200, {
    'Content-Type': 'application/x-ndjson; charset=utf-8',
    'Transfer-Encoding': 'chunked',
    'Cache-Control': 'no-cache',
    'X-Run-Id': runId,
    'X-Replay': '1',
  });

  // Emit a synthetic preamble so consumers can detect replay mode.
  res.write(JSON.stringify({ type: 'phase', phase: 'replay', run_id: runId, lines: session.raw_lines.length }) + '\n');

  for (const line of session.raw_lines) {
    res.write(line + '\n');
  }

  // Emit replay summary so consumers get the same score without re-parsing.
  if (session.summary) {
    res.write(JSON.stringify({ type: 'phase', phase: 'replay_summary', summary: session.summary }) + '\n');
  }

  res.end();
}

/**
 * Parse and return typed NDJSON events from a stored session (for programmatic consumers).
 * `GET /sessions/:id/events`
 */
async function handleEvents(runId: string, res: http.ServerResponse): Promise<void> {
  const session = await getSessionHistory(runId);
  if (!session) {
    json(res, 404, { error: 'session not found', run_id: runId });
    return;
  }
  const events = parseNdjsonLines(session.raw_lines);
  json(res, 200, { run_id: runId, events, count: events.length });
}

export function startServer(): http.Server {
  const server = http.createServer(async (req, res) => {
    const url = req.url ?? '/';
    const method = req.method ?? 'GET';

    try {
      if (url !== '/health' && !controlAuthorized(req.headers.authorization)) {
        json(res, 401, { error: 'harness control unauthorized' });
        return;
      }

      if (method === 'POST' && url === '/run') {
        await handleRun(req, res);

      } else if (method === 'GET' && url === '/sessions') {
        await handleListSessions(res);

      } else if (method === 'GET' && url.startsWith('/sessions/') && url.endsWith('/history')) {
        const runId = decodeURIComponent(url.slice('/sessions/'.length, url.length - '/history'.length));
        await handleHistory(runId, res);

      } else if (method === 'DELETE' && url.startsWith('/sessions/')) {
        const runId = decodeURIComponent(url.slice('/sessions/'.length));
        await handleDeleteSession(runId, res);

      } else if (method === 'POST' && url.startsWith('/sessions/') && url.endsWith('/replay')) {
        const runId = decodeURIComponent(url.slice('/sessions/'.length, url.length - '/replay'.length));
        await handleReplay(runId, res);

      } else if (method === 'GET' && url.startsWith('/sessions/') && url.endsWith('/events')) {
        const runId = decodeURIComponent(url.slice('/sessions/'.length, url.length - '/events'.length));
        await handleEvents(runId, res);

      } else if (method === 'GET' && url === '/health') {
        json(res, 200, {
          status: 'ok',
          service: 'agent-chat-harness',
          port: PORT,
          reference_profile_doc: 'docs/company-os/AGENT_CHAT_REFERENCE_HARNESS_PROFILE.md',
          web_default:
            process.env['HSM_COMPANY_CONSOLE_URL'] ??
            process.env['HSM_AGENT_CHAT_WEB_BASE'] ??
            process.env['NEXT_URL'] ??
            'http://127.0.0.1:3050',
          ...sessionStorageStatus(),
          meta_harness_force_worker_hint:
            'Set HSM_META_HARNESS_FORCE_WORKER=1 on Next meta-harness clients (default in evaluate_turn.py)',
          endpoints: {
            'POST /run': 'stream a turn; returns NDJSON',
            'GET /sessions': 'list stored session run_ids',
            'GET /sessions/:id/history': 'get full session record',
            'GET /sessions/:id/events': 'get parsed typed NDJSON events',
            'POST /sessions/:id/replay': 'stream stored raw_lines back as NDJSON',
            'DELETE /sessions/:id': 'delete session record',
            'GET /health': 'this document',
          },
        });
      } else {
        res.writeHead(404, { 'Content-Type': 'text/plain; charset=utf-8' });
        res.end('Not found');
      }
    } catch (err) {
      console.error('[agent-chat-harness] unhandled error:', err);
      if (!res.headersSent) {
        res.writeHead(500);
      }
      res.end();
    }
  });

  server.listen(PORT, HOST, () => {
    warnLegacySessions();
    console.log(`[agent-chat-harness] listening on http://${HOST}:${PORT}  (pid ${process.pid})`);
    console.log(`[agent-chat-harness] POST /run → proxies ${process.env['HSM_COMPANY_CONSOLE_URL'] ?? 'http://127.0.0.1:3050'}/api/agent-chat-reply/stream`);
  });

  return server;
}
