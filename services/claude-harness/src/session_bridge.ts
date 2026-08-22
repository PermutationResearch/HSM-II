/**
 * Company OS session bridge for the Claude harness.
 *
 * Claude's JSON session file is useful for provider replay, but it is not the
 * canonical run/session ledger.  This module builds the authenticated calls
 * to the Company OS projection and dialogue APIs.  It deliberately carries
 * only bounded text through the ingest endpoint; the server-side dialogue
 * store applies its own redaction and receipt policy.
 */
import { createHash } from 'node:crypto';
import type { HostModelBinding } from './types.js';

export type SessionBridgeContext = {
  readonly task_id: string;
  readonly company_id?: string;
  readonly run_id?: string;
  readonly session_id?: string;
  readonly host_model_binding?: HostModelBinding;
};

export type SessionBridgeRequest = {
  readonly url: string;
  readonly headers: Record<string, string>;
  readonly body?: Record<string, unknown>;
};

export type CompanyOsSessionProjection = Record<string, unknown>;

const DEFAULT_TIMEOUT_MS = 5_000;
const MAX_BODY_BYTES = 1_048_576;

function configuredBase(): string | null {
  const base =
    process.env['HSM_COMPANY_OS_URL']?.trim() ||
    process.env['HSM_CONSOLE_URL']?.trim();
  return base && base.length > 0 ? base.replace(/\/+$/, '') : null;
}

function bearer(): string | null {
  const value =
    process.env['HSM_COMPANY_API_BEARER_TOKEN']?.trim() ||
    process.env['HSM_COMPANY_API_TOKEN']?.trim();
  return value || null;
}

function principalToken(): string | null {
  const value = process.env['HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN']?.trim();
  return value || null;
}

function safePathPart(value: string | undefined, max = 160): string | null {
  const trimmed = value?.trim();
  if (!trimmed || trimmed.length > max || /[\0\r\n]/u.test(trimmed)) return null;
  return trimmed;
}

function authHeaders(): Record<string, string> | null {
  const token = bearer();
  // Never make a mutating dialogue request without the Company bearer.  A
  // missing principal token is allowed only when Company policy does not
  // require one; the server remains the authority for that decision.
  if (!token) return null;
  const headers: Record<string, string> = {
    Authorization: `Bearer ${token}`,
    'Content-Type': 'application/json',
  };
  const principal = principalToken();
  if (principal) headers['x-hsm-principal-token'] = principal;
  return headers;
}

function requestBase(
  context: SessionBridgeContext,
  base = configuredBase(),
  headers = authHeaders(),
): { base: string; headers: Record<string, string>; companyId: string; runId: string } | null {
  const companyId = safePathPart(context.company_id, 128);
  const runId = safePathPart(context.run_id, 128);
  if (!base || !companyId || !runId || !headers) return null;
  return { base: base.replace(/\/+$/, ''), headers, companyId, runId };
}

export function buildSessionProjectionRequest(
  context: SessionBridgeContext,
  base = configuredBase(),
  headers = authHeaders(),
): SessionBridgeRequest | null {
  const resolved = requestBase(context, base, headers);
  if (!resolved) return null;
  return {
    url:
      `${resolved.base}/api/company/companies/${encodeURIComponent(resolved.companyId)}` +
      `/agent-runs/${encodeURIComponent(resolved.runId)}/session`,
    headers: resolved.headers,
  };
}

function projectionSessionId(
  _context: SessionBridgeContext,
  projection?: CompanyOsSessionProjection,
): string | null {
  // A mutation must use the Company OS-owned identity returned by the
  // canonical projection.  The local Claude session id is intentionally not a
  // fallback here: it may be stale, provider-scoped, or tampered with.
  if (!projection) return null;
  const value = projection?.['session'];
  if (value && typeof value === 'object' && !Array.isArray(value)) {
    const sessionId = (value as Record<string, unknown>)['session_id'];
    const safe = safePathPart(typeof sessionId === 'string' ? sessionId : undefined, 96);
    if (safe && /^[a-zA-Z0-9_-]+$/u.test(safe)) return safe;
  }
  return null;
}

export function dialogueTurnId(
  context: SessionBridgeContext,
  operatorText: string,
  assistantText: string,
): string {
  return createHash('sha256')
    .update('hsm.company_os.claude_dialogue_turn.v1\0')
    .update(context.company_id ?? '')
    .update('\0')
    .update(context.run_id ?? context.task_id)
    .update('\0')
    .update(operatorText)
    .update('\0')
    .update(assistantText)
    .digest('hex')
    .slice(0, 40);
}

export function buildDialogueIngestRequest(
  context: SessionBridgeContext,
  operatorText: string,
  assistantText: string,
  projection?: CompanyOsSessionProjection,
  base = configuredBase(),
  headers = authHeaders(),
): SessionBridgeRequest | null {
  const resolved = requestBase(context, base, headers);
  const sessionId = projectionSessionId(context, projection);
  const operator = operatorText.trim();
  if (!resolved || !sessionId || !operator) return null;
  const binding = context.host_model_binding;
  return {
    url:
      `${resolved.base}/api/company/companies/${encodeURIComponent(resolved.companyId)}` +
      `/dialogue/sessions/${encodeURIComponent(sessionId)}/ingest`,
    headers: resolved.headers,
    body: {
      turn_id: dialogueTurnId(context, operator, assistantText),
      title: `Claude Code: ${context.task_id}`,
      provider: binding?.provider ?? 'claude',
      model: binding?.effective_model ?? 'unspecified',
      operator_text: operator,
      assistant_text: assistantText.slice(0, 64_000),
      actor: 'claude_harness',
    },
  };
}

export function buildDialogueRewindRequest(
  context: SessionBridgeContext,
  eventId: string,
  projection?: CompanyOsSessionProjection,
  base = configuredBase(),
  headers = authHeaders(),
): SessionBridgeRequest | null {
  const resolved = requestBase(context, base, headers);
  const sessionId = projectionSessionId(context, projection);
  const event = safePathPart(eventId, 128);
  if (!resolved || !sessionId || !event) return null;
  return {
    url:
      `${resolved.base}/api/company/companies/${encodeURIComponent(resolved.companyId)}` +
      `/dialogue/sessions/${encodeURIComponent(sessionId)}/rewind`,
    headers: resolved.headers,
    body: { event_id: event, actor: 'claude_harness' },
  };
}

export function buildDialogueForkRequest(
  context: SessionBridgeContext,
  eventId: string,
  newSessionId: string,
  projection?: CompanyOsSessionProjection,
  base = configuredBase(),
  headers = authHeaders(),
): SessionBridgeRequest | null {
  const resolved = requestBase(context, base, headers);
  const sessionId = projectionSessionId(context, projection);
  const event = safePathPart(eventId, 128);
  const target = safePathPart(newSessionId, 96);
  if (
    !resolved ||
    !sessionId ||
    !event ||
    !target ||
    !/^[a-zA-Z0-9_-]+$/u.test(target) ||
    target === sessionId
  ) {
    return null;
  }
  return {
    url:
      `${resolved.base}/api/company/companies/${encodeURIComponent(resolved.companyId)}` +
      `/dialogue/sessions/${encodeURIComponent(sessionId)}/fork`,
    headers: resolved.headers,
    body: { event_id: event, new_session_id: target, actor: 'claude_harness' },
  };
}

async function responseJsonLimited(response: Response): Promise<unknown> {
  if (!response.body) return {};
  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  let text = '';
  let bytes = 0;
  while (bytes < MAX_BODY_BYTES) {
    const { done, value } = await reader.read();
    if (done) break;
    const take = value.subarray(0, Math.max(0, MAX_BODY_BYTES - bytes));
    bytes += take.byteLength;
    text += decoder.decode(take, { stream: bytes < MAX_BODY_BYTES });
    if (take.byteLength < value.byteLength) {
      await reader.cancel().catch(() => {});
      return { error: 'Company OS response exceeded body limit' };
    }
  }
  text += decoder.decode();
  if (!text.trim()) return {};
  try {
    return JSON.parse(text) as unknown;
  } catch {
    return { error: 'Company OS response was not valid JSON' };
  }
}

async function callCompanyOs(
  request: SessionBridgeRequest,
  method: 'GET' | 'POST',
): Promise<{ ok: boolean; status: number; body: unknown }> {
  const controller = new AbortController();
  const timeout = setTimeout(() => controller.abort(), DEFAULT_TIMEOUT_MS);
  try {
    const response = await fetch(request.url, {
      method,
      headers: request.headers,
      ...(request.body ? { body: JSON.stringify(request.body) } : {}),
      signal: controller.signal,
    });
    return { ok: response.ok, status: response.status, body: await responseJsonLimited(response) };
  } finally {
    clearTimeout(timeout);
  }
}

export async function fetchCompanyOsSessionProjection(
  context: SessionBridgeContext,
): Promise<{ projection?: CompanyOsSessionProjection; status: 'ok' | 'unavailable' | 'refused'; reason?: string }> {
  const request = buildSessionProjectionRequest(context);
  if (!request) {
    return { status: 'unavailable', reason: 'Company OS base, run identity, or bearer is missing' };
  }
  try {
    const response = await callCompanyOs(request, 'GET');
    if (!response.ok) return { status: 'refused', reason: `Company OS session projection HTTP ${response.status}` };
    return { status: 'ok', projection: response.body as CompanyOsSessionProjection };
  } catch (error) {
    return { status: 'unavailable', reason: error instanceof Error ? error.message : String(error) };
  }
}

export async function ingestCompanyOsDialogueTurn(
  context: SessionBridgeContext,
  operatorText: string,
  assistantText: string,
  projection?: CompanyOsSessionProjection,
): Promise<{ status: 'ok' | 'unavailable' | 'refused'; reason?: string; body?: unknown }> {
  const request = buildDialogueIngestRequest(context, operatorText, assistantText, projection);
  if (!request) return { status: 'unavailable', reason: 'Company OS dialogue identity or bearer is missing' };
  try {
    const response = await callCompanyOs(request, 'POST');
    return response.ok
      ? { status: 'ok', body: response.body }
      : { status: 'refused', reason: `Company OS dialogue ingest HTTP ${response.status}`, body: response.body };
  } catch (error) {
    return { status: 'unavailable', reason: error instanceof Error ? error.message : String(error) };
  }
}

export async function applyCompanyOsDialogueOperation(
  request: SessionBridgeRequest | null,
): Promise<{ status: 'ok' | 'unavailable' | 'refused'; statusCode?: number; reason?: string; body?: unknown }> {
  if (!request) return { status: 'unavailable', reason: 'Company OS dialogue identity or bearer is missing' };
  try {
    const response = await callCompanyOs(request, 'POST');
    return response.ok
      ? { status: 'ok', statusCode: response.status, body: response.body }
      : { status: 'refused', statusCode: response.status, reason: `Company OS dialogue operation HTTP ${response.status}`, body: response.body };
  } catch (error) {
    return { status: 'unavailable', reason: error instanceof Error ? error.message : String(error) };
  }
}
