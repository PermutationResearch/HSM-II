/**
 * Company OS agent-chat harness runner — parallel role to `services/claude-harness/src/runner.ts`:
 * one "task" = one POST to **`/api/agent-chat-reply/stream`**, persist NDJSON lines for replay/debug.
 *
 * Does **not** spawn Claude Code; streams whatever the Console emits (worker + OpenRouter/Ollama).
 * See `docs/company-os/AGENT_CHAT_REFERENCE_HARNESS_PROFILE.md`.
 */
import { createHash } from 'node:crypto';
import { readdir, unlink } from 'node:fs/promises';
import { resolve } from 'node:path';
import type {
  AgentChatRunRequest,
  AgentChatRunReceipt,
  AgentChatSessionRecord,
  AgentChatTurnSummary,
  ConsoleNdjsonLine,
  HostModelBinding,
  StigNote,
} from './types.js';
import {
  bindingReceiptFields,
  validateHostModelBinding,
} from './host-model-binding.js';

// Keep this export parallel to services/claude-harness so callers can validate
// a binding before constructing a request, without importing an implementation
// helper directly.
export { validateHostModelBinding } from './host-model-binding.js';

import { SESSION_DIR, assertNoLegacySession, saveSessionRecord } from './session_storage.js';

const DEFAULT_WEB = (
  process.env['HSM_COMPANY_CONSOLE_URL'] ?? process.env['HSM_AGENT_CHAT_WEB_BASE'] ?? 'http://127.0.0.1:3050'
).replace(/\/+$/, '');

const DEFAULT_TIMEOUT_MS = Math.min(
  Math.max(Number.parseInt(process.env['HSM_AGENT_CHAT_HARNESS_TIMEOUT_MS'] ?? '600000', 10) || 600000, 30_000),
  3_600_000,
);
const MAX_RESPONSE_TEXT_BYTES = Math.max(
  1024,
  Number.parseInt(process.env['HSM_AGENT_CHAT_HARNESS_MAX_RESPONSE_TEXT_BYTES'] ?? '65536', 10) || 65_536,
);
const MAX_RAW_LINES = Math.max(
  100,
  Number.parseInt(process.env['HSM_AGENT_CHAT_HARNESS_MAX_RAW_LINES'] ?? '3000', 10) || 3000,
);

// Company OS Rust API base (durable dialogue store lives here, not on the Next
// console). Matches agent-chat-server.ts UPSTREAM default.
const COMPANY_OS_BASE = (
  process.env['HSM_CONSOLE_URL'] ?? 'http://127.0.0.1:3847'
).replace(/\/+$/, '');

const DIALOGUE_INGEST_ENABLED = process.env['HSM_AGENT_CHAT_DIALOGUE_INGEST'] !== '0';

const DIALOGUE_INGEST_TIMEOUT_MS = Math.min(
  Math.max(Number.parseInt(process.env['HSM_AGENT_CHAT_DIALOGUE_INGEST_TIMEOUT_MS'] ?? '5000', 10) || 5000, 500),
  30_000,
);

/**
 * Stable per-turn id: identical retries of the same operator turn dedupe in the
 * durable store, distinct turns differ. Content-hashed so it survives harness
 * restarts (no in-memory counter).
 */
export function dialogueTurnId(runId: string, operatorText: string, threadLen: number): string {
  return createHash('sha256')
    .update(`${runId} ${operatorText} ${threadLen}`)
    .digest('hex')
    .slice(0, 40);
}

export type DialogueIngestRequest = { url: string; body: Record<string, unknown> };

/**
 * Pure builder for the dialogue-ingest call, or null when the turn must be
 * skipped (disabled, fetch-error turn, no operator text, no company). Kept
 * side-effect-free so it is unit-testable without fetch/fs.
 */
export function buildDialogueIngestRequest(
  record: AgentChatSessionRecord,
  operatorText: string,
  companyOsBase = COMPANY_OS_BASE,
  enabled = DIALOGUE_INGEST_ENABLED,
): DialogueIngestRequest | null {
  if (!enabled || record.fetch_error || !operatorText.trim() || !record.company_id) {
    return null;
  }
  return {
    url:
      `${companyOsBase}/api/company/companies/${encodeURIComponent(record.company_id)}` +
      `/dialogue/sessions/${encodeURIComponent(record.run_id)}/ingest`,
    body: {
      turn_id: dialogueTurnId(record.run_id, operatorText, record.raw_lines.length),
      title: `AgentChat: ${record.persona}`,
      provider: 'agent_chat',
      operator_text: operatorText,
      assistant_text: record.summary?.last_text ?? '',
      actor: 'agent_chat',
    },
  };
}

/**
 * Best-effort mirror of a completed AgentChat turn into the company's durable
 * dialogue store, making the session first-class branchable via the Task 9
 * thread/rewind/fork APIs. NEVER throws and never alters the returned record.
 */
async function ingestDialogueTurn(
  record: AgentChatSessionRecord,
  operatorText: string,
): Promise<void> {
  const request = buildDialogueIngestRequest(record, operatorText);
  if (!request) return;
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), DIALOGUE_INGEST_TIMEOUT_MS);
  try {
    const res = await fetch(request.url, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(request.body),
      signal: controller.signal,
    });
    if (!res.ok) {
      // Governance-enforcing companies (401/403) or transient errors are fine
      // to skip — the chat turn already succeeded and persisted.
      console.warn(`[agent-chat-harness] dialogue ingest skipped: HTTP ${res.status}`);
    }
  } catch (e) {
    console.warn(`[agent-chat-harness] dialogue ingest unavailable: ${e instanceof Error ? e.message : String(e)}`);
  } finally {
    clearTimeout(timer);
  }
}

function sanitizeRunKey(runId: string): string {
  return runId
    .replace(/[^a-zA-Z0-9._-]+/g, '_')
    .replace(/^_+|_+$/g, '')
    .slice(0, 160) || 'run';
}

export function sessionPath(runId: string): string {
  return resolve(SESSION_DIR, `${sanitizeRunKey(runId)}.json`);
}

function buildNotes(req: AgentChatRunRequest): StigNote[] {
  const text = (req.message ?? '').trim();
  const base = req.notes?.length ? [...req.notes] : [];
  if (!text) {
    return base;
  }
  const lastOp = [...base].reverse().find((n) => n.actor === 'operator');
  if (!lastOp || lastOp.text !== text) {
    base.push({
      at: new Date().toISOString(),
      actor: 'operator',
      text,
    });
  }
  return base;
}

// ─── Console NDJSON parsing ───────────────────────────────────────────────────

/**
 * Parse an array of raw NDJSON line strings into typed `ConsoleNdjsonLine` objects.
 * Lines that are not valid JSON, or have no `type`, fall through to `{ type: "raw", text }`.
 */
export function parseNdjsonLines(rawLines: string[]): ConsoleNdjsonLine[] {
  return rawLines.map((line) => {
    try {
      const parsed = JSON.parse(line) as Record<string, unknown>;
      if (parsed && typeof parsed.type === 'string') {
        return parsed as ConsoleNdjsonLine;
      }
      return { type: 'raw' as const, text: line };
    } catch {
      return { type: 'raw' as const, text: line };
    }
  });
}

async function responseTextLimited(res: Response, maxBytes = MAX_RESPONSE_TEXT_BYTES): Promise<string> {
  if (!res.body) return '';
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
      text += '\n[truncated]';
      await reader.cancel().catch(() => {});
      break;
    }
  }
  return text + decoder.decode();
}

function pushRawLine(rawLines: string[], line: string): void {
  rawLines.push(line);
  if (rawLines.length > MAX_RAW_LINES) rawLines.splice(0, rawLines.length - MAX_RAW_LINES);
}

// ─── Turn summarizer (TypeScript port of evaluate_turn.py:score_turn) ────────

/**
 * Derive turn quality metrics from parsed Console NDJSON lines.
 * Mirrors `evaluate_turn.py:score_turn()` — keep scoring logic in sync.
 */
export function summarizeTurn(lines: ConsoleNdjsonLine[], elapsedMs: number): AgentChatTurnSummary {
  let finalized = false;
  let error = false;
  let toolCount = 0;
  let loopIters = 0;
  const phaseSequence: string[] = [];
  let streamedText = '';
  const toolStartCallIds = new Set<string>();
  let toolStartsWithoutCallId = 0;

  for (const line of lines) {
    switch (line.type) {
      case 'error': {
        error = true;
        break;
      }

      case 'phase': {
        const ph = line.phase;
        if (ph) phaseSequence.push(ph);
        break;
      }

      case 'runtime':
      case 'runtime_raw': {
        const payload = line.type === 'runtime' ? (line.payload ?? {}) : {};
        const evType = (typeof payload['event_type'] === 'string' ? payload['event_type'] : '').trim();
        const callIdRaw = payload['call_id'] ?? payload['callId'] ?? '';
        const callId = callIdRaw != null ? String(callIdRaw) : '';

        if (evType === 'tool_start') {
          toolCount++;
          if (callId) {
            toolStartCallIds.add(callId);
          } else {
            toolStartsWithoutCallId++;
          }
        } else if (evType === 'tool_complete' || evType === 'tool_completion' || evType === 'tool_error' || evType === 'tool_end') {
          if (callId) {
            if (!toolStartCallIds.has(callId)) toolCount++;
          } else {
            if (toolStartsWithoutCallId > 0) {
              toolStartsWithoutCallId--;
            } else {
              toolCount++;
            }
          }
        }

        if (typeof payload['tool_name'] === 'string' && payload['tool_name'] === 'finalize_response') {
          finalized = true;
        }
        if (evType === 'loop_iteration') {
          loopIters++;
        }
        break;
      }

      case 'sub_agent_spawned': {
        toolCount++;
        break;
      }

      case 'stream_event': {
        const ev = line.event ?? {};
        if (ev['type'] === 'content_block_delta') {
          const delta = ev['delta'] as Record<string, unknown> | undefined;
          if (delta?.['type'] === 'text_delta' && typeof delta['text'] === 'string') {
            streamedText += delta['text'];
          }
        }
        break;
      }

      case 'done': {
        const reply = line.reply;
        if (line.finalized) {
          finalized = true;
        } else if (line.ok === true && typeof reply === 'string' && reply.trim()) {
          finalized = true;
        }
        if (typeof reply === 'string' && reply) {
          streamedText += reply;
        }
        break;
      }

      case 'final_answer': {
        const msg = line.payload?.message;
        if (typeof msg === 'string' && msg) {
          streamedText += msg;
          finalized = true;
        } else if (typeof msg === 'boolean') {
          finalized = finalized || msg;
        }
        break;
      }
    }
  }

  // Composite score — mirrors evaluate_turn.py weights exactly.
  let score = 0.0;
  if (finalized) score += 0.5;
  if (!error) score += 0.15;
  if (toolCount <= 24) score += 0.1;
  if (toolCount > 0) score += 0.1;
  if (streamedText.length >= 50) score += 0.15;

  void elapsedMs; // available for future latency-weighted scoring

  return {
    finalized,
    error,
    tool_count: toolCount,
    loop_iters: loopIters,
    phase_sequence: phaseSequence,
    last_text: streamedText,
    score: Math.round(score * 1000) / 1000,
  };
}

function numberOrNull(value: unknown): number | null {
  return typeof value === 'number' && Number.isFinite(value) ? value : null;
}

function buildRunReceipt(binding: HostModelBinding, lines: ConsoleNdjsonLine[]): AgentChatRunReceipt {
  let promptTokens: number | null = null;
  let completionTokens: number | null = null;
  let totalTokens: number | null = null;
  let costUsd: number | null = null;
  for (const line of lines) {
    const candidate =
      line.type === 'usage'
        ? line
        : line.type === 'runtime'
          ? line.payload
          : undefined;
    if (!candidate || typeof candidate !== 'object') continue;
    const usage = (candidate as Record<string, unknown>)['usage'];
    const usageObject =
      usage && typeof usage === 'object'
        ? (usage as Record<string, unknown>)
        : (candidate as Record<string, unknown>);
    promptTokens ??= numberOrNull(usageObject['prompt_tokens'] ?? usageObject['input_tokens']);
    completionTokens ??= numberOrNull(usageObject['completion_tokens'] ?? usageObject['output_tokens']);
    totalTokens ??= numberOrNull(usageObject['total_tokens']);
    costUsd ??= numberOrNull(
      (candidate as Record<string, unknown>)['cost_usd'] ??
        (candidate as Record<string, unknown>)['total_cost_usd'],
    );
  }
  const fields = bindingReceiptFields(binding);
  return {
    schema: 'hsm.company_os.agent_chat_run_receipt.v1',
    host_model_binding: binding,
    ...fields,
    usage: {
      prompt_tokens: promptTokens,
      completion_tokens: completionTokens,
      total_tokens: totalTokens,
    },
    cost_usd: costUsd,
  };
}

// ─── Core runner ──────────────────────────────────────────────────────────────

export async function streamAgentChatRun(
  req: AgentChatRunRequest,
  onLine: (line: string) => void | Promise<void>,
): Promise<AgentChatSessionRecord> {
  validateHostModelBinding(req.host_model_binding);
  await loadSession(req.run_id); // Refuse malformed or colliding history before provider work.
  const webBase = (req.web_base_url ?? DEFAULT_WEB).replace(/\/+$/, '');
  const url = `${webBase}/api/agent-chat-reply/stream`;
  const notes = buildNotes(req);
  const body = {
    taskId: req.task_id,
    persona: req.persona,
    companyId: req.company_id,
    title: req.title,
    role: req.role,
    notes,
    forceWorkerDispatch: req.force_worker_dispatch === true,
    host_model_binding: req.host_model_binding,
  };

  const timeoutMs = req.timeout_ms ?? DEFAULT_TIMEOUT_MS;
  const controller = new AbortController();
  const t = setTimeout(() => controller.abort(), timeoutMs);

  const rawLines: string[] = [];
  let fetchError: string | undefined;
  const t0 = Date.now();

  try {
    const res = await fetch(url, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', Accept: 'application/x-ndjson, application/json' },
      body: JSON.stringify(body),
      signal: controller.signal,
    });

    if (!res.ok) {
      const errText = await responseTextLimited(res).catch(() => '');
      fetchError = `HTTP ${res.status} ${errText.slice(0, 2000)}`;
      const line = JSON.stringify({ type: 'error', message: fetchError }) + '\n';
      pushRawLine(rawLines, line.trimEnd());
      await onLine(line);
    } else if (!res.body) {
      fetchError = 'empty response body';
      const line = JSON.stringify({ type: 'error', message: fetchError }) + '\n';
      pushRawLine(rawLines, line.trimEnd());
      await onLine(line);
    } else {
      const reader = res.body.getReader();
      const decoder = new TextDecoder();
      let buf = '';

      while (true) {
        const { done, value } = await reader.read();
        if (done) break;
        buf += decoder.decode(value, { stream: true });
        const parts = buf.split('\n');
        buf = parts.pop() ?? '';
        for (const part of parts) {
          const line = part.trimEnd();
          if (!line) continue;
          pushRawLine(rawLines, line);
          await onLine(line + '\n');
        }
      }
      if (buf.trim()) {
        const line = buf.trimEnd();
        pushRawLine(rawLines, line);
        await onLine(line + '\n');
      }
    }
  } catch (e) {
    const msg = e instanceof Error ? e.message : String(e);
    fetchError = msg;
    const line = JSON.stringify({ type: 'error', message: msg }) + '\n';
    pushRawLine(rawLines, line.trimEnd());
    await onLine(line);
  } finally {
    clearTimeout(t);
  }

  const elapsedMs = Date.now() - t0;
  const parsed = parseNdjsonLines(rawLines);
  const summary = summarizeTurn(parsed, elapsedMs);

  const record: AgentChatSessionRecord = {
    run_id: req.run_id,
    web_base_url: webBase,
    company_id: req.company_id,
    task_id: req.task_id,
    persona: req.persona,
    host_model_binding: req.host_model_binding,
    updated_at: new Date().toISOString(),
    elapsed_ms: elapsedMs,
    raw_lines: rawLines,
    summary,
    run_receipt: buildRunReceipt(req.host_model_binding, parsed),
    ...(fetchError ? { fetch_error: fetchError } : {}),
  };

  await saveSessionRecord(`${sanitizeRunKey(req.run_id)}.json`, record);

  // Mirror the turn into the durable dialogue store after the stream and the
  // authoritative session file — best-effort, never affects the return value.
  await ingestDialogueTurn(record, req.message ?? '');

  return record;
}

// ─── Session storage helpers ──────────────────────────────────────────────────

export async function loadSession(runId: string): Promise<AgentChatSessionRecord | null> {
  try {
    const { readFile } = await import('node:fs/promises');
    const raw = await readFile(sessionPath(runId), 'utf8');
    const parsed = JSON.parse(raw) as AgentChatSessionRecord;
    if (!parsed || parsed.run_id !== runId) throw new Error(`Session identity mismatch at ${sessionPath(runId)}; existing history was preserved.`);
    return parsed;
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== 'ENOENT') throw error;
    assertNoLegacySession(`${sanitizeRunKey(runId)}.json`);
    return null;
  }
}

/** Claude-harness-compatible name: load persisted session JSON. */
export const getSessionHistory = loadSession;

/**
 * List all stored session run_ids (filenames without `.json`), sorted newest-first by mtime.
 * Returns an empty array if the session directory does not exist.
 */
export async function listSessions(): Promise<string[]> {
  try {
    const entries = await readdir(SESSION_DIR, { withFileTypes: true });
    const jsonFiles = entries.filter((e) => e.isFile() && e.name.endsWith('.json'));

    // Read mtimes in parallel for newest-first ordering.
    const withMtime = await Promise.all(
      jsonFiles.map(async (e) => {
        try {
          const { stat } = await import('node:fs/promises');
          const s = await stat(resolve(SESSION_DIR, e.name));
          return { name: e.name, mtimeMs: s.mtimeMs };
        } catch {
          return { name: e.name, mtimeMs: 0 };
        }
      }),
    );

    return withMtime
      .sort((a, b) => b.mtimeMs - a.mtimeMs)
      .map((e) => e.name.slice(0, -5)); // strip .json
  } catch {
    return [];
  }
}

/**
 * Delete a persisted session file. Returns true if deleted, false if not found.
 */
export async function deleteSession(runId: string): Promise<boolean> {
  try {
    await unlink(sessionPath(runId));
    return true;
  } catch (e) {
    if ((e as NodeJS.ErrnoException).code === 'ENOENT') return false;
    throw e;
  }
}

/**
 * Single entrypoint matching claude-harness **`runTask`** naming (this returns when the stream ends).
 * Use **`streamAgentChatRun`** if you need incremental line callbacks without wrapping.
 */
export async function runTask(
  req: AgentChatRunRequest,
  onLine?: (line: string) => void | Promise<void>,
): Promise<AgentChatSessionRecord> {
  const sink = onLine ?? (() => {});
  return streamAgentChatRun(req, sink);
}
