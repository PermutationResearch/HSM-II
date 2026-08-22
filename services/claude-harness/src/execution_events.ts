/**
 * Mirror harness CompletionEvents into Company OS execution log.
 *
 * Bound events use the authenticated, provider-neutral runtime_event.v2 route;
 * pre-admission/legacy callers retain the task-event compatibility projection.
 * Set `HSM_COMPANY_OS_URL` (e.g. http://127.0.0.1:3847) to enable. Failures
 * are logged and do not block the harness stream.
 */

import { createHash, randomUUID } from 'node:crypto';
import type {
  CompletionEvent,
  HostModelBinding,
  JsonValue,
  RuntimeEventV2,
} from './types.js';

function companyOsBase(): string | null {
  const u = process.env['HSM_COMPANY_OS_URL']?.trim();
  return u && u.length > 0 ? u.replace(/\/$/, '') : null;
}

function companyOsBearer(): string | null {
  const token =
    process.env['HSM_COMPANY_API_BEARER_TOKEN']?.trim() ||
    process.env['HSM_COMPANY_API_TOKEN']?.trim();
  return token || null;
}

function companyOsPrincipalToken(): string | null {
  const token = process.env['HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN']?.trim();
  return token || null;
}

type RunLookup = { companyId: string; runId: string };
const runLookupCache = new Map<string, RunLookup>();
const sequenceByRun = new Map<string, number>();
const lastEventByRun = new Map<string, string>();
const mirrorQueues = new Map<string, Promise<void>>();

const UUID_PATTERN =
  /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/iu;

function uuidOrUndefined(value: string | undefined): string | undefined {
  const trimmed = value?.trim();
  return trimmed && UUID_PATTERN.test(trimmed) ? trimmed : undefined;
}

function digest(value: unknown): string | undefined {
  try {
    const encoded = typeof value === 'string' ? value : JSON.stringify(value);
    if (encoded === undefined) return undefined;
    return `sha256:${createHash('sha256').update(encoded).digest('hex')}`;
  } catch {
    return undefined;
  }
}

function jsonType(value: unknown): string {
  if (value === null) return 'null';
  if (Array.isArray(value)) return 'array';
  return typeof value === 'object' ? 'object' : typeof value;
}

function objectKeys(value: unknown): string[] | undefined {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return undefined;
  return Object.keys(value).sort().slice(0, 64);
}

function opaqueProjection(value: JsonValue): JsonValue {
  const projection: Record<string, JsonValue> = {
    digest: digest(value) ?? 'sha256:unavailable',
    type: jsonType(value),
  };
  const keys = objectKeys(value);
  if (keys) projection.keys = keys;
  return projection;
}

function hasFields(value: unknown, fields: readonly string[]): value is Record<string, unknown> {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return false;
  return fields.every((field) => Object.prototype.hasOwnProperty.call(value, field));
}

/** Preserve the typed, server-owned context contract while digesting content. */
function contextProjection(value: JsonValue | undefined): JsonValue | undefined {
  const fields = [
    'schema',
    'run_id',
    'system_prompt',
    'tools',
    'deferred_tools',
    'memory',
    'messages',
    'attachments',
    'model_window',
    'reserved_output_budget',
    'compaction',
  ] as const;
  if (!hasFields(value, fields) || typeof value.schema !== 'string' || typeof value.run_id !== 'string') {
    return value === undefined ? undefined : opaqueProjection(value);
  }
  return {
    schema: value.schema,
    run_id: value.run_id,
    system_prompt: opaqueProjection(value.system_prompt as JsonValue),
    tools: opaqueProjection(value.tools as JsonValue),
    deferred_tools: opaqueProjection(value.deferred_tools as JsonValue),
    memory: opaqueProjection(value.memory as JsonValue),
    messages: opaqueProjection(value.messages as JsonValue),
    attachments: opaqueProjection(value.attachments as JsonValue),
    model_window: typeof value.model_window === 'number' ? value.model_window : null,
    reserved_output_budget:
      typeof value.reserved_output_budget === 'number' ? value.reserved_output_budget : null,
    compaction: opaqueProjection(value.compaction as JsonValue),
  };
}

/** Preserve typed permission provenance; its input is already digest-based. */
function permissionProjection(value: JsonValue | undefined): JsonValue | undefined {
  const fields = [
    'schema',
    'scope',
    'source',
    'reason',
    'expires_at_ms',
    'input_digest',
    'classification',
  ] as const;
  if (!hasFields(value, fields) || typeof value.schema !== 'string') {
    return value === undefined ? undefined : opaqueProjection(value);
  }
  return {
    schema: value.schema,
    scope: typeof value.scope === 'string' ? value.scope.slice(0, 512) : '',
    source: typeof value.source === 'string' ? value.source.slice(0, 512) : '',
    // Keep the typed field populated, but never carry arbitrary provider or
    // user content in a durable runtime event.
    reason: digest(value.reason) ?? 'sha256:unavailable',
    expires_at_ms: typeof value.expires_at_ms === 'number' ? value.expires_at_ms : null,
    input_digest: typeof value.input_digest === 'string' ? value.input_digest.slice(0, 512) : '',
    classification: typeof value.classification === 'string' ? value.classification : '',
  };
}

/** Preserve the typed task-progress identity/counters and redact free text. */
function taskProgressProjection(value: JsonValue | undefined): JsonValue | undefined {
  const fields = [
    'schema',
    'task_id',
    'run_id',
    'parent_run_id',
    'status',
    'completed_steps',
    'total_steps',
    'output_refs',
    'stop_state',
    'dependency_notifications',
  ] as const;
  if (!hasFields(value, fields) || value.schema !== 'hsm.company_os.task_progress.v1' || typeof value.task_id !== 'string' || typeof value.run_id !== 'string') {
    return value === undefined ? undefined : opaqueProjection(value);
  }
  return {
    schema: value.schema,
    task_id: value.task_id,
    run_id: value.run_id,
    parent_run_id: typeof value.parent_run_id === 'string' ? value.parent_run_id : null,
    status: typeof value.status === 'string' ? value.status.slice(0, 64) : '',
    completed_steps: typeof value.completed_steps === 'number' ? value.completed_steps : 0,
    total_steps: typeof value.total_steps === 'number' ? value.total_steps : null,
    output_refs: Array.isArray(value.output_refs)
      ? value.output_refs.filter((item): item is string => typeof item === 'string').slice(0, 64)
      : [],
    stop_state:
      typeof value.stop_state === 'string' ? value.stop_state.slice(0, 256) : null,
    dependency_notifications: Array.isArray(value.dependency_notifications)
      ? value.dependency_notifications
          .filter((item): item is string => typeof item === 'string')
          .slice(0, 64)
          .map((item) => digest(item) ?? 'sha256:unavailable')
      : [],
  };
}

/** MCP lifecycle fields are server-owned and explicitly credential-free. */
function mcpProjection(value: JsonValue | undefined): JsonValue | undefined {
  const fields = [
    'schema',
    'connector_id',
    'status',
    'capabilities',
    'enabled',
    'reconnect_allowed',
    'oauth_state',
    'resource_count',
    'prompt_count',
    'elicitation_pending',
  ] as const;
  if (!hasFields(value, fields) || typeof value.schema !== 'string') {
    return value === undefined ? undefined : opaqueProjection(value);
  }
  return {
    schema: value.schema,
    connector_id: typeof value.connector_id === 'string' ? value.connector_id.slice(0, 256) : '',
    status: typeof value.status === 'string' ? value.status.slice(0, 64) : '',
    capabilities: Array.isArray(value.capabilities)
      ? value.capabilities.filter((item): item is string => typeof item === 'string').slice(0, 64)
      : [],
    enabled: value.enabled === true,
    reconnect_allowed: value.reconnect_allowed === true,
    oauth_state: typeof value.oauth_state === 'string' ? value.oauth_state.slice(0, 64) : '',
    resource_count: typeof value.resource_count === 'number' ? value.resource_count : 0,
    prompt_count: typeof value.prompt_count === 'number' ? value.prompt_count : 0,
    elicitation_pending: value.elicitation_pending === true,
  };
}

/**
 * Host binding metadata is deliberately not copied into the runtime event.
 * The canonical authority fields are retained, while optional caller metadata
 * is outside the Rust binding contract and could accidentally contain a key or
 * bearer token.  Attestation references are already required to be non-secret.
 */
function canonicalBinding(binding?: HostModelBinding): HostModelBinding | undefined {
  if (!binding) return undefined;
  const {
    schema,
    effective_model,
    model,
    provider,
    source,
    attestation,
    fallback_policy,
    fallback_reason,
    requested_model,
  } = binding;
  return {
    schema,
    effective_model,
    model,
    provider,
    source,
    attestation,
    fallback_policy,
    ...(fallback_reason === undefined ? {} : { fallback_reason }),
    ...(requested_model === undefined ? {} : { requested_model }),
  };
}

function requiresActionProjection(event: CompletionEvent): JsonValue | undefined {
  const waiting =
    event.interaction_kind !== undefined ||
    event.interaction !== undefined ||
    event.resume_token !== undefined ||
    event.harness_state === 'waiting_approval' ||
    event.harness_state === 'waiting_elicitation' ||
    event.harness_state === 'paused';
  if (event.requires_action === undefined && !waiting) return undefined;

  const source = event.requires_action;
  const projection: Record<string, JsonValue> = {
    schema: 'hsm.company_os.requires_action_projection.v1',
    kind: event.interaction_kind ?? 'operator_action',
    status: event.harness_state ?? 'waiting',
    payload_digest: digest(source ?? event.interaction ?? event.message) ?? 'sha256:unavailable',
  };
  if (event.tool_name) projection.tool_name = event.tool_name;
  if (event.call_id) projection.call_id = event.call_id;
  if (event.resume_token) {
    projection.resume_token_digest = digest(event.resume_token) ?? 'sha256:unavailable';
  }
  const keys = objectKeys(source ?? event.interaction);
  if (keys) projection.payload_keys = keys;
  return projection;
}

/** Build a bounded v2 payload without copying provider output or tool input. */
function safePayload(event: CompletionEvent): RuntimeEventV2['payload'] {
  const payload: Record<string, JsonValue> = {
    event_type: event.event_type,
    success: event.success,
  };
  if (event.task_key) payload.task_key = event.task_key;
  if (event.tool_name) payload.tool_name = event.tool_name;
  if (event.call_id) payload.call_id = event.call_id;
  if (event.harness_state) payload.harness_state = event.harness_state;
  if (event.output_len !== undefined) payload.output_len = event.output_len;
  if (event.message) {
    payload.message_digest = digest(event.message) ?? 'sha256:unavailable';
    payload.message_length = event.message.length;
  }
  if (event.input !== undefined) {
    payload.input_type = jsonType(event.input);
    payload.input_digest = digest(event.input) ?? 'sha256:unavailable';
    const keys = objectKeys(event.input);
    if (keys) payload.input_keys = keys;
  }
  if (event.stream_event !== undefined) {
    payload.stream_event_type = jsonType(event.stream_event);
    payload.stream_event_digest = digest(event.stream_event) ?? 'sha256:unavailable';
  }
  if (event.interaction !== undefined) {
    payload.interaction_digest = digest(event.interaction) ?? 'sha256:unavailable';
    const keys = objectKeys(event.interaction);
    if (keys) payload.interaction_keys = keys;
  }
  if (event.resume_token) {
    payload.resume_token_digest = digest(event.resume_token) ?? 'sha256:unavailable';
  }
  if (event.checkpoint_ref) {
    payload.checkpoint_ref_digest = digest(event.checkpoint_ref) ?? 'sha256:unavailable';
  }
  return payload;
}

async function resolveRun(
  taskId: string,
  event: CompletionEvent,
  companyIdHint?: string,
): Promise<RunLookup | null> {
  const base = companyOsBase();
  if (!base) return null;
  const companyId = event.company_id?.trim() || companyIdHint?.trim() || process.env['HSM_COMPANY_ID']?.trim();
  const runId = uuidOrUndefined(event.run_id);
  if (companyId && uuidOrUndefined(companyId) && runId) {
    const found = { companyId, runId };
    runLookupCache.set(taskId, found);
    return found;
  }
  const cached = runLookupCache.get(taskId);
  if (cached) return cached;
  if (!companyId) return null;
  try {
    const res = await fetch(
      `${base}/api/company/companies/${encodeURIComponent(companyId)}/tasks`,
      {
        headers: companyOsBearer()
          ? { Authorization: `Bearer ${companyOsBearer() as string}` }
          : undefined,
      },
    );
    if (!res.ok) return null;
    const body = (await res.json()) as {
      tasks?: Array<{ id?: string; run?: { run_id?: string | null } | null }>;
    };
    const task = body.tasks?.find((candidate) => candidate.id === taskId);
    const discovered = task?.run?.run_id?.trim();
    if (!discovered) return null;
    const found = { companyId, runId: discovered };
    runLookupCache.set(taskId, found);
    return found;
  } catch {
    return null;
  }
}

function nextSequence(runId: string, event: CompletionEvent): number {
  const key = runId;
  const supplied = Number.isInteger(event.sequence) && (event.sequence as number) >= 0
    ? (event.sequence as number)
    : undefined;
  const previous = sequenceByRun.get(key) ?? -1;
  const sequence = supplied == null ? previous + 1 : Math.max(previous + 1, supplied);
  sequenceByRun.set(key, sequence);
  return sequence;
}

function runtimeEventV2(
  taskId: string,
  run: RunLookup,
  event: CompletionEvent,
): RuntimeEventV2 {
  const binding = canonicalBinding(event.host_model_binding);
  const provider = event.provider ?? binding?.provider;
  const model = event.effective_model ?? event.model ?? binding?.effective_model;
  const usage = event.usage
    ? {
        prompt_tokens: event.usage.prompt_tokens,
        completion_tokens: event.usage.completion_tokens,
        total_tokens: event.usage.total_tokens,
      }
    : undefined;
  const eventId = randomUUID();
  const parentEventId =
    uuidOrUndefined(event.parent_event_id) ?? lastEventByRun.get(run.runId);
  const projected: RuntimeEventV2 = {
    schema: 'hsm.company_os.runtime_event.v2',
    event_id: eventId,
    run_id: run.runId,
    task_id: uuidOrUndefined(event.task_id ?? taskId),
    attempt_id: uuidOrUndefined(event.attempt_id),
    parent_event_id: parentEventId,
    sequence: nextSequence(run.runId, event),
    ts_ms: event.ts_ms,
    provider,
    model,
    requested_model: event.requested_model ?? binding?.requested_model ?? undefined,
    effective_model: event.effective_model ?? binding?.effective_model ?? model,
    model_source: event.model_source ?? binding?.source ?? undefined,
    fallback_reason: event.fallback_reason ?? binding?.fallback_reason ?? undefined,
    host_model_binding: binding,
    event_kind: event.event_type,
    status: event.success ? 'ok' : 'error',
    usage,
    cost_usd: event.cost_usd,
    requires_action: requiresActionProjection(event),
    retry: event.retry === undefined ? undefined : opaqueProjection(event.retry),
    compaction: event.compaction === undefined ? undefined : opaqueProjection(event.compaction),
    hooks: event.hooks === undefined ? undefined : opaqueProjection(event.hooks),
    task_progress: taskProgressProjection(event.task_progress),
    context: contextProjection(event.context),
    permission: permissionProjection(event.permission),
    mcp: mcpProjection(event.mcp),
    payload: safePayload(event),
  };
  lastEventByRun.set(run.runId, eventId);
  return projected;
}

export function mirrorExecutionEvent(
  taskId: string,
  event: CompletionEvent,
  companyIdHint?: string,
): Promise<void> {
  const base = companyOsBase();
  if (!base || !taskId.trim()) return Promise.resolve();
  const append = async (): Promise<void> => {
    const run = await resolveRun(taskId, event, companyIdHint);
    const bearer = companyOsBearer();
    const principal = companyOsPrincipalToken();
    if (run) {
      // Once a run identity resolves, it is an admitted Company OS run. A
      // missing immutable binding must not silently downgrade to the legacy
      // task-event route, because that would create a model-free receipt for
      // a run whose execution authority is already fixed. Likewise, an
      // admitted run without a Company API bearer cannot be mirrored through
      // an unauthenticated compatibility path.
      if (!event.host_model_binding) {
        console.warn('[execution-events] admitted run event missing host model binding; refusing legacy downgrade');
        return;
      }
      if (!bearer) {
        console.warn('[execution-events] admitted run event has no Company OS bearer; refusing unauthenticated mirror');
        return;
      }
      const headers: Record<string, string> = {
        'Content-Type': 'application/json',
        Authorization: `Bearer ${bearer}`,
      };
      if (principal) headers['x-hsm-principal-token'] = principal;
      const projected = runtimeEventV2(taskId, run, event);
      try {
        const response = await fetch(
          `${base}/api/company/companies/${encodeURIComponent(run.companyId)}/agent-runs/${encodeURIComponent(run.runId)}/execution-events/v2`,
          {
            method: 'POST',
            headers,
            body: JSON.stringify(projected),
          },
        );
        if (!response.ok) {
          // Do not print the response body: provider errors can echo request
          // content or credentials even when the harness itself is careful.
          // The local sequence/lineage cursor is only valid for persisted
          // events; discard it so a retry starts a fresh v2 chain instead of
          // referencing an event the server never stored.
          sequenceByRun.delete(run.runId);
          lastEventByRun.delete(run.runId);
          console.warn('[execution-events] v2 append refused:', response.status);
        }
      } catch (error) {
        sequenceByRun.delete(run.runId);
        lastEventByRun.delete(run.runId);
        throw error;
      }
      return;
    }

    // Pre-admission events (or installations without a Company API bearer)
    // retain the task-event compatibility projection. Once an authenticated
    // run binding is available, every model-aware event takes the v2 route.
    const url = `${base}/api/company/tasks/${encodeURIComponent(taskId)}/execution-events`;
    const body = JSON.stringify({
      event_type: event.event_type,
      actor: 'claude-harness',
      payload: event,
    });
    const headers: Record<string, string> = { 'Content-Type': 'application/json' };
    if (bearer) headers.Authorization = `Bearer ${bearer}`;
    await fetch(url, { method: 'POST', headers, body });
  };
  const previous = mirrorQueues.get(taskId) ?? Promise.resolve();
  const next = previous.catch(() => {}).then(append);
  mirrorQueues.set(taskId, next);
  // Preserve the rejection for the caller. An admitted run must not continue
  // producing a successful-looking stream when its authoritative receipt
  // cannot be persisted. Callers that intentionally run best-effort pre-
  // admission telemetry may still opt into `.catch(...)` explicitly.
  return next;
}

/** Reset process-local sequencing/lineage state for focused harness tests. */
export function resetExecutionEventBridgeForTests(): void {
  runLookupCache.clear();
  sequenceByRun.clear();
  lastEventByRun.clear();
  mirrorQueues.clear();
}

/** Exported for unit tests and adapters that need a pure v2 conversion. */
export const toRuntimeEventV2 = runtimeEventV2;
