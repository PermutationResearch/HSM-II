import * as http from 'node:http';
import { timingSafeEqual } from 'node:crypto';
import {
  clearPendingInteraction,
  getPendingInteractions,
  getSessionHistory,
  runTask,
} from './runner.js';
import { runCompanyTask } from './company_runner.js';
import { handleChatCompletions } from './chat_completions.js';
import { mirrorExecutionEvent } from './execution_events.js';
import { optimizeAxTurn, runAxTurn } from './ax_runner.js';
import type {
  AxOptimizeRequest,
  AxRunRequest,
  CompletionEvent,
  RunRequest,
} from './types.js';

const PORT = parseInt(process.env['HSM_CLAUDE_HARNESS_PORT'] ?? '3848', 10);
const HOST = process.env['HSM_CLAUDE_HARNESS_HOST'] ?? '127.0.0.1';
const MAX_REQUEST_BODY_BYTES = Math.max(
  1024,
  parseInt(process.env['HSM_CLAUDE_HARNESS_MAX_BODY_BYTES'] ?? '1048576', 10) || 1_048_576,
);

function writeNdjson(
  res: http.ServerResponse,
  event: CompletionEvent,
  taskId?: string,
): void {
  res.write(JSON.stringify(event) + '\n');
  if (taskId) mirrorExecutionEvent(taskId, event);
}

function json(res: http.ServerResponse, status: number, body: unknown): void {
  res.writeHead(status, { 'Content-Type': 'application/json' });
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

async function responseJsonLimited(res: Response, maxBytes = 1_048_576): Promise<unknown> {
  if (!res.body) return {};
  const reader = res.body.getReader();
  const decoder = new TextDecoder();
  let text = '';
  let bytes = 0;
  while (bytes < maxBytes) {
    const { done, value } = await reader.read();
    if (done) break;
    const take = value.subarray(0, Math.max(0, maxBytes - bytes));
    bytes += take.byteLength;
    text += decoder.decode(take, { stream: bytes < maxBytes });
    if (take.byteLength < value.byteLength) {
      await reader.cancel().catch(() => {});
      return { error: 'upstream response exceeded body limit' };
    }
  }
  text += decoder.decode();
  if (!text.trim()) return {};
  try {
    return JSON.parse(text) as unknown;
  } catch {
    return { error: 'upstream response was not valid JSON', body: text.slice(0, 4000) };
  }
}

async function handleRun(
  req: http.IncomingMessage,
  res: http.ServerResponse,
): Promise<void> {
  let runReq: RunRequest;
  try {
    const body = await readBody(req);
    runReq = JSON.parse(body) as RunRequest;
  } catch (e) {
    res.writeHead(400, { 'Content-Type': 'text/plain' });
    res.end(`Invalid JSON: ${String(e)}`);
    return;
  }

  res.writeHead(200, {
    'Content-Type': 'application/x-ndjson',
    'Transfer-Encoding': 'chunked',
    'Cache-Control': 'no-cache',
    'X-Task-Id': runReq.task_id,
  });

  const driver = (
    runReq.driver ??
    process.env['HSM_HARNESS_DRIVER'] ??
    'company'
  )
    .trim()
    .toLowerCase();

  try {
    const events =
      driver === 'claude' || driver === 'claude_cli'
        ? runTask(runReq)
        : runCompanyTask(runReq);
    for await (const event of events) {
      writeNdjson(res, event, runReq.task_id);
    }
  } catch (err) {
    const errEvent: CompletionEvent = {
      event_type: 'background_completion',
      success: false,
      message: String(err),
      ts_ms: Date.now(),
    };
    writeNdjson(res, errEvent, runReq.task_id);
  }

  res.end();
}

/**
 * Proxy an elicitation response through to the executor service.
 * Called by Rust when the operator submits an interaction response.
 */
async function handleElicitRespond(
  executionId: string,
  req: http.IncomingMessage,
  res: http.ServerResponse,
): Promise<void> {
  const executorUrl = process.env['HSM_EXECUTOR_URL']?.trim();
  if (!executorUrl) {
    json(res, 503, { error: 'HSM_EXECUTOR_URL not configured' });
    return;
  }

  const body = await readBody(req);
  const controlToken = process.env['HSM_EXECUTOR_CONTROL_TOKEN']?.trim();
  if (!controlToken) {
    json(res, 503, { error: 'HSM_EXECUTOR_CONTROL_TOKEN not configured' });
    return;
  }
  try {
    const upstream = await fetch(
      `${executorUrl.replace(/\/$/, '')}/elicit/respond/${encodeURIComponent(executionId)}`,
      {
        method: 'POST',
        headers: {
          'Content-Type': 'application/json',
          Authorization: `Bearer ${controlToken}`,
        },
        body,
        signal: AbortSignal.timeout(10_000),
      },
    );
    const data = await responseJsonLimited(upstream);
    json(res, upstream.ok ? 200 : upstream.status, data);
  } catch (err) {
    json(res, 502, { error: String(err) });
  }
}

async function handleSessionHistory(taskId: string, res: http.ServerResponse): Promise<void> {
  const history = await getSessionHistory(taskId);
  json(res, 200, history);
}

async function handlePendingInteractions(taskId: string, res: http.ServerResponse): Promise<void> {
  const pending = await getPendingInteractions(taskId);
  json(res, 200, { task_id: taskId, pending });
}

async function handleResumeInteraction(
  taskId: string,
  req: http.IncomingMessage,
  res: http.ServerResponse,
): Promise<void> {
  const body = (await readBody(req).catch(() => '{}')).trim() || '{}';
  let parsed: { resume_token?: string; interaction_response?: unknown };
  try {
    parsed = JSON.parse(body) as { resume_token?: string; interaction_response?: unknown };
  } catch {
    json(res, 400, { error: 'invalid json body' });
    return;
  }
  const resumeToken = (parsed.resume_token ?? '').trim();
  if (!resumeToken) {
    json(res, 400, { error: 'resume_token required' });
    return;
  }
  const executorUrl = process.env['HSM_EXECUTOR_URL']?.trim();
  if (!executorUrl) {
    json(res, 503, { error: 'HSM_EXECUTOR_URL not configured' });
    return;
  }
  const controlToken = process.env['HSM_EXECUTOR_CONTROL_TOKEN']?.trim();
  if (!controlToken) {
    json(res, 503, { error: 'HSM_EXECUTOR_CONTROL_TOKEN not configured' });
    return;
  }
  try {
    const upstream = await fetch(
      `${executorUrl.replace(/\/$/, '')}/elicit/respond/${encodeURIComponent(resumeToken)}`,
      {
        method: 'POST',
        headers: {
          'Content-Type': 'application/json',
          Authorization: `Bearer ${controlToken}`,
        },
        body: JSON.stringify(parsed.interaction_response ?? {}),
        signal: AbortSignal.timeout(10_000),
      },
    );
    const data = await responseJsonLimited(upstream).catch(() => ({}));
    if (upstream.ok) {
      await clearPendingInteraction(taskId, resumeToken).catch(() => {});
    }
    json(res, upstream.ok ? 200 : upstream.status, data);
  } catch (err) {
    json(res, 502, { error: String(err) });
  }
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

      // OpenAI-compatible single-turn completion over the local claude CLI.
      } else if (method === 'POST' && url === '/v1/chat/completions') {
        await handleChatCompletions(await readBody(req), res);

      // Ax (DSPy-style) typed agent turn — emits CompletionEvents.
      } else if (method === 'POST' && url === '/run-ax') {
        let runReq: AxRunRequest;
        try {
          runReq = JSON.parse(await readBody(req)) as AxRunRequest;
        } catch (e) {
          res.writeHead(400, { 'Content-Type': 'text/plain' });
          res.end(`Invalid JSON: ${String(e)}`);
          return;
        }
        res.writeHead(200, {
          'Content-Type': 'application/x-ndjson',
          'Transfer-Encoding': 'chunked',
          'Cache-Control': 'no-cache',
          'X-Task-Id': runReq.task_id,
        });
        try {
          for await (const event of runAxTurn(runReq)) writeNdjson(res, event, runReq.task_id);
        } catch (err) {
          writeNdjson(res, {
            event_type: 'ax_turn_complete',
            success: false,
            message: String(err),
            ts_ms: Date.now(),
            harness_state: 'failed',
          }, runReq.task_id);
        }
        res.end();

      // AxGEPA optimization over the demo-turn signature — streams progress.
      } else if (method === 'POST' && url === '/optimize-ax') {
        let optReq: AxOptimizeRequest;
        try {
          optReq = JSON.parse(await readBody(req)) as AxOptimizeRequest;
        } catch (e) {
          res.writeHead(400, { 'Content-Type': 'text/plain' });
          res.end(`Invalid JSON: ${String(e)}`);
          return;
        }
        res.writeHead(200, {
          'Content-Type': 'application/x-ndjson',
          'Transfer-Encoding': 'chunked',
          'Cache-Control': 'no-cache',
          'X-Task-Id': optReq.task_id,
        });
        try {
          for await (const event of optimizeAxTurn(optReq)) writeNdjson(res, event, optReq.task_id);
        } catch (err) {
          writeNdjson(res, {
            event_type: 'ax_optimize_complete',
            success: false,
            message: String(err),
            ts_ms: Date.now(),
            harness_state: 'failed',
          }, optReq.task_id);
        }
        res.end();

      // Elicitation response proxy: POST /elicit/respond/:executionId
      } else if (method === 'POST' && url.startsWith('/elicit/respond/')) {
        const executionId = decodeURIComponent(url.slice('/elicit/respond/'.length));
        await handleElicitRespond(executionId, req, res);

      } else if (method === 'GET' && url.startsWith('/sessions/') && url.endsWith('/history')) {
        const taskId = decodeURIComponent(
          url.slice('/sessions/'.length, url.length - '/history'.length),
        );
        await handleSessionHistory(taskId, res);

      } else if (method === 'GET' && url.startsWith('/sessions/') && url.endsWith('/pending')) {
        const taskId = decodeURIComponent(
          url.slice('/sessions/'.length, url.length - '/pending'.length),
        );
        await handlePendingInteractions(taskId, res);

      } else if (method === 'POST' && url.startsWith('/sessions/') && url.endsWith('/resume')) {
        const taskId = decodeURIComponent(
          url.slice('/sessions/'.length, url.length - '/resume'.length),
        );
        await handleResumeInteraction(taskId, req, res);

      } else if (method === 'GET' && url === '/health') {
        json(res, 200, {
          status: 'ok',
          service: 'claude-harness',
          port: PORT,
          executor: process.env['HSM_EXECUTOR_URL'] ?? null,
          ax_llm: true,
          endpoints: {
            'POST /run': 'Claude Code CLI stream-json harness',
            'POST /run-ax': '@ax-llm/ax typed turn (ax_runner.ts)',
            'POST /optimize-ax': 'AxGEPA optimize',
            'POST /v1/chat/completions':
              'OpenAI-compatible single-turn completion (claude models only)',
          },
        });

      } else {
        res.writeHead(404, { 'Content-Type': 'text/plain' });
        res.end('Not found');
      }
    } catch (err) {
      console.error('[claude-harness] unhandled error:', err);
      if (!res.headersSent) {
        res.writeHead(500);
      }
      res.end();
    }
  });

  server.listen(PORT, HOST, () => {
    console.log(
      `[claude-harness] listening on http://${HOST}:${PORT}  (pid ${process.pid})`,
    );
  });

  return server;
}
