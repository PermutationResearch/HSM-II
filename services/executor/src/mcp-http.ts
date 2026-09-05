/**
 * Small JSON-RPC compatibility adapter for Company OS integration calls.
 *
 * The executor's code-mode API is intentionally different from the
 * integration API. This module gives the bundled executor a narrow `/mcp`
 * surface so Company OS can use the same model-neutral request contract with
 * the local runtime as it does with an external MCP Executor.
 */

import {
  recordToolCallWithEvidence,
  type ToolCallEvidenceBody,
} from './execution-boundary.js';
import { ExecutionEvidenceStore } from './execution-evidence.js';
import type { ToolDescriptor } from './types.js';

export const COMPANY_OS_EXECUTOR_REQUEST_SCHEMA =
  'hsm.company_os.integration_executor_request.v1';

const UUID_PATTERN =
  /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const TOOL_NAME_PATTERN = /^[A-Za-z0-9_-]{1,128}$/;
const MAX_HEADER_CHARS = 512;

type JsonRpcId = string | number | null;

export interface CompanyOsExecutorIdentity {
  executionId: string;
  companyId: string;
  principal: string;
  providerKey: string;
  toolKey: string;
  effectClass: string;
  inputDigest: string;
  taskId?: string;
  runId?: string;
  sourceRef?: string;
  credentialRef?: string;
  idempotencyKey?: string;
}

export interface CompanyOsMcpDispatch {
  listTools: () => Promise<readonly ToolDescriptor[]>;
  callTool: (
    tool: string,
    params: Record<string, unknown>,
    recordSource: (source: string) => void,
  ) => Promise<unknown>;
  onError?: (error: unknown) => void;
}

export interface CompanyOsMcpResponse {
  jsonrpc: '2.0';
  id: JsonRpcId;
  result?: unknown;
  error?: {
    code: number;
    message: string;
  };
}

type HeaderMap = Record<string, string | string[] | undefined>;

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}

function headerValue(headers: HeaderMap, name: string): string | undefined {
  const value = headers[name.toLowerCase()];
  if (Array.isArray(value)) return undefined;
  return typeof value === 'string' ? value.trim() : undefined;
}

function safeHeader(headers: HeaderMap, name: string): string | undefined {
  const value = headerValue(headers, name);
  if (!value || value.length > MAX_HEADER_CHARS || /[\u0000-\u001f\u007f]/u.test(value)) {
    return undefined;
  }
  return value;
}

/**
 * Parse the identity headers emitted by Company OS. A missing result is
 * intentionally indistinguishable from an invalid one at this seam: tool
 * calls fail closed, while `tools/list` remains usable for discovery.
 */
export function parseCompanyOsExecutorIdentity(
  headers: HeaderMap,
): CompanyOsExecutorIdentity | undefined {
  if (safeHeader(headers, 'x-hsm-executor-request-schema') !== COMPANY_OS_EXECUTOR_REQUEST_SCHEMA) {
    return undefined;
  }

  const executionId = safeHeader(headers, 'x-hsm-execution-id');
  const companyId = safeHeader(headers, 'x-hsm-company-id');
  const principal = safeHeader(headers, 'x-hsm-principal');
  const providerKey = safeHeader(headers, 'x-hsm-provider-key');
  const toolKey = safeHeader(headers, 'x-hsm-tool-key');
  const effectClass = safeHeader(headers, 'x-hsm-effect-class');
  const inputDigest = safeHeader(headers, 'x-hsm-input-digest');

  if (
    !executionId ||
    !UUID_PATTERN.test(executionId) ||
    !companyId ||
    !UUID_PATTERN.test(companyId) ||
    !principal ||
    !providerKey ||
    !toolKey ||
    !effectClass ||
    !inputDigest
  ) {
    return undefined;
  }

  const optional = (name: string): string | undefined => safeHeader(headers, name);
  return {
    executionId,
    companyId,
    principal,
    providerKey,
    toolKey,
    effectClass,
    inputDigest,
    ...(optional('x-hsm-task-id') ? { taskId: optional('x-hsm-task-id') } : {}),
    ...(optional('x-hsm-run-id') ? { runId: optional('x-hsm-run-id') } : {}),
    ...(optional('x-hsm-source-ref') ? { sourceRef: optional('x-hsm-source-ref') } : {}),
    ...(optional('x-hsm-credential-ref')
      ? { credentialRef: optional('x-hsm-credential-ref') }
      : {}),
    ...(optional('idempotency-key') ? { idempotencyKey: optional('idempotency-key') } : {}),
  };
}

function requestId(request: unknown): JsonRpcId {
  if (!isRecord(request)) return null;
  const id = request.id;
  return typeof id === 'string' || typeof id === 'number' || id === null ? id : null;
}

function errorResponse(id: JsonRpcId, code: number, message: string): CompanyOsMcpResponse {
  return { jsonrpc: '2.0', id, error: { code, message } };
}

function hasModelSelection(request: Record<string, unknown>): boolean {
  const selectorKeys = ['model', 'llm', 'inference_provider', 'inferenceProvider'];
  if (selectorKeys.some((key) => key in request)) return true;
  const params = request.params;
  return isRecord(params) && selectorKeys.some((key) => key in params);
}

function validateRequest(
  request: unknown,
): { id: JsonRpcId; method: string; params: Record<string, unknown> } | CompanyOsMcpResponse {
  const id = requestId(request);
  if (!isRecord(request) || request.jsonrpc !== '2.0') {
    return errorResponse(id, -32600, 'Executor MCP request must be JSON-RPC 2.0');
  }
  if (hasModelSelection(request)) {
    return errorResponse(
      id,
      -32602,
      'model selection is not part of the Company OS Executor contract',
    );
  }
  if (typeof request.method !== 'string') {
    return errorResponse(id, -32600, 'Executor MCP request method is required');
  }
  if (request.params !== undefined && !isRecord(request.params)) {
    return errorResponse(id, -32602, 'Executor MCP params must be a JSON object');
  }
  return {
    id,
    method: request.method,
    params: (request.params as Record<string, unknown> | undefined) ?? {},
  };
}

/**
 * Handle one Company OS JSON-RPC request. Evidence tokens are created and
 * consumed inside the adapter; they never cross the HTTP boundary.
 */
export async function handleCompanyOsMcpRequest(
  request: unknown,
  identity: CompanyOsExecutorIdentity | undefined,
  dispatch: CompanyOsMcpDispatch,
  evidence: ExecutionEvidenceStore,
): Promise<CompanyOsMcpResponse> {
  const validated = validateRequest(request);
  if (!('method' in validated)) return validated;

  if (validated.method === 'tools/list') {
    try {
      const tools = await dispatch.listTools();
      return {
        jsonrpc: '2.0',
        id: validated.id,
        result: { tools: tools.slice(0, 1_024) },
      };
    } catch (error) {
      dispatch.onError?.(error);
      return errorResponse(validated.id, -32000, 'Executor MCP tool discovery failed');
    }
  }

  if (validated.method !== 'tools/call') {
    return errorResponse(validated.id, -32601, `Executor MCP method is not supported: ${validated.method}`);
  }
  if (!identity) {
    return errorResponse(
      validated.id,
      -32001,
      'Company OS Executor identity is required for tool calls',
    );
  }

  const name = validated.params.name;
  const argumentsValue = validated.params.arguments ?? {};
  if (typeof name !== 'string' || !TOOL_NAME_PATTERN.test(name)) {
    return errorResponse(validated.id, -32602, 'Executor MCP tool name is invalid');
  }
  if (!isRecord(argumentsValue)) {
    return errorResponse(validated.id, -32602, 'Executor MCP tool arguments must be a JSON object');
  }
  if (validated.id !== identity.executionId) {
    return errorResponse(validated.id, -32001, 'Executor MCP request id does not match execution identity');
  }

  let scope: { token: string };
  try {
    scope = evidence.begin(identity.executionId);
  } catch (error) {
    dispatch.onError?.(error);
    return errorResponse(validated.id, -32001, 'Executor MCP execution identity is already active');
  }

  const body: ToolCallEvidenceBody = {
    executionId: identity.executionId,
    evidenceToken: scope.token,
    tool: name,
    params: argumentsValue,
  };
  try {
    const result = await recordToolCallWithEvidence(
      body,
      (tool, params, recordSource) =>
        dispatch.callTool(tool, params as Record<string, unknown>, recordSource),
      evidence,
    );
    evidence.finish(identity.executionId, scope.token);
    return { jsonrpc: '2.0', id: validated.id, result };
  } catch (error) {
    dispatch.onError?.(error);
    try {
      evidence.finish(identity.executionId, scope.token);
    } catch {
      evidence.abort(identity.executionId, scope.token);
    }
    return errorResponse(validated.id, -32000, 'Executor MCP tool call failed');
  }
}
