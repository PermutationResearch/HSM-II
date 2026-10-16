import { sessionStorageStatus, warnLegacySessions } from './session_storage.js';
import * as http from 'node:http';
import { timingSafeEqual } from 'node:crypto';
import {
  clearPendingInteraction,
  getPendingInteractions,
  getSessionHistory,
  getSessionHistoryWithCompanyOs,
  runTask,
  sweepOrphanedMcpConfigs,
} from './runner.js';
import { CLAUDE_DRIVERS, resolveHarnessDriver } from './driver.js';
import { handleChatCompletions } from './chat_completions.js';
import { mirrorExecutionEvent } from './execution_events.js';
import { optimizeAxTurn, runAxTurn } from './ax_runner.js';
import {
  applyCompanyOsDialogueOperation,
  buildDialogueForkRequest,
  buildDialogueRewindRequest,
  fetchCompanyOsSessionProjection,
} from './session_bridge.js';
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

async function writeNdjson(
  res: http.ServerResponse,
  event: CompletionEvent,
  taskId?: string,
  companyId?: string,
  runId?: string,
): Promise<void> {
  const enriched = {
    ...event,
    ...(taskId ? { task_id: event.task_id ?? taskId } : {}),
    ...(companyId ? { company_id: event.company_id ?? companyId } : {}),
    ...(runId ? { run_id: event.run_id ?? runId } : {}),
  };
  if (taskId && event.source !== 'company_os') {
    await mirrorExecutionEvent(taskId, enriched, companyId);
  }
  res.write(JSON.stringify(enriched) + '\n');
}

function json(res: http.ServerResponse, status: number, body: unknown): void {
  res.writeHead(status, { 'Content-Type': 'application/json' });
  res.end(JSON.stringify(body));
}

export function buildHealthResponse(): Record<string, unknown> {
  return {
    status: 'ok',
    service: 'claude-harness',
    ...sessionStorageStatus(),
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
  };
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

  const driver = resolveHarnessDriver(runReq.driver, process.env);
  if (!driver.ok) {
    json(res, driver.status, {
      error: driver.error,
      driver: driver.driver,
      supported: CLAUDE_DRIVERS,
    });
    return;
  }

  res.writeHead(200, {
    'Content-Type': 'application/x-ndjson',
    'Transfer-Encoding': 'chunked',
    'Cache-Control': 'no-cache',
    'X-Task-Id': runReq.task_id,
  });

  try {
    for await (const event of runTask(runReq)) {
      await writeNdjson(res, event, runReq.task_id, runReq.company_id, runReq.run_id);
    }
  } catch (err) {
    const errEvent: CompletionEvent = {
      event_type: 'background_completion',
      success: false,
      message: String(err),
      ts_ms: Date.now(),
      host_model_binding: runReq.host_model_binding,
    };
    // A receipt-mirror failure is terminal for an admitted run. Emit the
    // failure to the client without attempting another mirror and close the
    // stream so no later event can be mistaken for a durable success.
    res.write(JSON.stringify(errEvent) + '\n');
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
  const history = await getSessionHistoryWithCompanyOs(taskId);
  json(res, 200, history);
}

async function handleDialogueOperation(
  taskId: string,
  operation: 'rewind' | 'fork',
  req: http.IncomingMessage,
  res: http.ServerResponse,
): Promise<void> {
  const history = await getSessionHistory(taskId);
  if (!history.company_id || !history.run_id) {
    json(res, 409, {
      error: 'company_os_session_unbound',
      message: 'Claude session is not bound to an admitted Company OS run',
    });
    return;
  }
  const projection = await fetchCompanyOsSessionProjection({
    task_id: history.task_id,
    company_id: history.company_id,
    run_id: history.run_id,
    session_id: history.session_id,
    host_model_binding: history.host_model_binding,
  });
  if (projection.status !== 'ok' || !projection.projection) {
    json(res, projection.status === 'refused' ? 502 : 503, {
      error: 'company_os_session_unavailable',
      message: projection.reason ?? 'canonical Company OS session projection unavailable',
    });
    return;
  }

  const body = (await readBody(req).catch(() => '{}')).trim() || '{}';
  let parsed: { event_id?: unknown; new_session_id?: unknown };
  try {
    parsed = JSON.parse(body) as { event_id?: unknown; new_session_id?: unknown };
  } catch {
    json(res, 400, { error: 'invalid json body' });
    return;
  }
  const eventId = typeof parsed.event_id === 'string' ? parsed.event_id.trim() : '';
  if (!eventId) {
    json(res, 400, { error: 'event_id required' });
    return;
  }
  const context = {
    task_id: history.task_id,
    company_id: history.company_id,
    run_id: history.run_id,
    session_id: history.session_id,
    host_model_binding: history.host_model_binding,
  };
  const request =
    operation === 'rewind'
      ? buildDialogueRewindRequest(context, eventId, projection.projection)
      : buildDialogueForkRequest(
          context,
          eventId,
          typeof parsed.new_session_id === 'string' ? parsed.new_session_id.trim() : '',
          projection.projection,
        );
  const outcome = await applyCompanyOsDialogueOperation(request);
  if (outcome.status !== 'ok') {
    json(res, outcome.statusCode && outcome.statusCode >= 400 ? outcome.statusCode : 502, {
      error: 'company_os_dialogue_operation_refused',
      message: outcome.reason ?? 'Company OS dialogue operation refused',
      company_os: outcome.body,
    });
    return;
  }
  const refreshed = await fetchCompanyOsSessionProjection(context);
  json(res, 200, {
    task_id: taskId,
    operation,
    company_os: outcome.body,
    session_projection: refreshed.projection ?? projection.projection,
  });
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
          for await (const event of runAxTurn(runReq)) {
            await writeNdjson(res, event, runReq.task_id, runReq.company_id, runReq.run_id);
          }
        } catch (err) {
          res.write(JSON.stringify({
            event_type: 'ax_turn_complete',
            success: false,
            message: String(err),
            ts_ms: Date.now(),
            harness_state: 'failed',
            host_model_binding: runReq.host_model_binding,
          }) + '\n');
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
          for await (const event of optimizeAxTurn(optReq)) {
            await writeNdjson(res, event, optReq.task_id, optReq.company_id, optReq.run_id);
          }
        } catch (err) {
          res.write(JSON.stringify({
            event_type: 'ax_optimize_complete',
            success: false,
            message: String(err),
            ts_ms: Date.now(),
            harness_state: 'failed',
            host_model_binding: optReq.host_model_binding,
          }) + '\n');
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

      } else if (method === 'POST' && url.startsWith('/sessions/') && url.endsWith('/rewind')) {
        const taskId = decodeURIComponent(
          url.slice('/sessions/'.length, url.length - '/rewind'.length),
        );
        await handleDialogueOperation(taskId, 'rewind', req, res);

      } else if (method === 'POST' && url.startsWith('/sessions/') && url.endsWith('/fork')) {
        const taskId = decodeURIComponent(
          url.slice('/sessions/'.length, url.length - '/fork'.length),
        );
        await handleDialogueOperation(taskId, 'fork', req, res);

      } else if (method === 'POST' && url.startsWith('/sessions/') && url.endsWith('/resume')) {
        const taskId = decodeURIComponent(
          url.slice('/sessions/'.length, url.length - '/resume'.length),
        );
        await handleResumeInteraction(taskId, req, res);

      } else if (method === 'GET' && url === '/health') {
        json(res, 200, buildHealthResponse());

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
    warnLegacySessions();
    sweepOrphanedMcpConfigs().then(
      (removed) => {
        if (removed.length > 0) {
          console.log(`[claude-harness] removed ${removed.length} orphaned MCP config file(s)`);
        }
      },
      (error) => console.warn(`[claude-harness] orphaned MCP config sweep failed: ${String(error)}`),
    );
    console.log(
      `[claude-harness] listening on http://${HOST}:${PORT}  (pid ${process.pid})`,
    );
  });

  return server;
}
