import { getConsoleApiBase } from "../lib/console-api-base";
import { isRecordValue, isStringValue } from "../lib/json-value";
import type { JsonValue } from "../lib/json-value";

const API_BASE = getConsoleApiBase();
const MAX_JSON_RESPONSE_BYTES = 4 * 1024 * 1024;

export class ApiError extends Error {
  constructor(
    public status: number,
    public body: JsonValue | null,
    message = `API ${status}`,
  ) {
    super(message);
    this.name = "ApiError";
  }
}

function createRequestId(): string {
  return `hsm-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
}

function readCsrfToken(): string | null {
  const browserDocument = globalThis.document;
  if (!browserDocument) return null;
  const match = browserDocument.cookie.split("; ").find((c) => c.startsWith("hsm_csrf="));
  if (!match) return null;
  return decodeURIComponent(match.split("=").slice(1).join("=")) || null;
}

async function readLimitedText(res: Response, maxBytes = MAX_JSON_RESPONSE_BYTES): Promise<string> {
  const contentLength = res.headers.get("content-length");
  if (contentLength) {
    const parsed = Number.parseInt(contentLength, 10);
    if (Number.isFinite(parsed) && parsed > maxBytes) {
      throw new Error(`Response body exceeded ${maxBytes} bytes`);
    }
  }

  if (!res.body) {
    const text = await res.text();
    if (new TextEncoder().encode(text).byteLength > maxBytes) {
      throw new Error(`Response body exceeded ${maxBytes} bytes`);
    }
    return text;
  }

  const reader = res.body.getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      if (!value) continue;
      total += value.byteLength;
      if (total > maxBytes) {
        await reader.cancel().catch(() => {});
        throw new Error(`Response body exceeded ${maxBytes} bytes`);
      }
      chunks.push(value);
    }
  } finally {
    reader.releaseLock();
  }

  const body = new Uint8Array(total);
  let offset = 0;
  for (const chunk of chunks) {
    body.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return new TextDecoder().decode(body);
}

async function readJson(res: Response): Promise<JsonValue | null> {
  const text = await readLimitedText(res);
  if (!text.trim()) return null;
  return JSON.parse(text);
}

async function parseErrorBody(res: Response): Promise<{ body: JsonValue | null; message: string }> {
  try {
    const body = await readJson(res);
    if (isRecordValue(body)) {
      const error = body.error;
      if (isStringValue(error) && error.trim()) return { body, message: error };
    }
    return { body, message: `API ${res.status}` };
  } catch {
    return { body: null, message: `API ${res.status}` };
  }
}

type RequestHeaders = {
  "Content-Type": string;
  "X-Request-ID": string;
  "X-CSRF-Token"?: string;
};

async function request<T, Body = object>(method: string, path: string, body?: Body): Promise<T> {
  const headers: RequestHeaders = {
    "Content-Type": "application/json",
    "X-Request-ID": createRequestId(),
  };
  const csrf = readCsrfToken();
  if (csrf) headers["X-CSRF-Token"] = csrf;

  const opts: RequestInit = { method, headers, credentials: "include" };
  if (body !== undefined) opts.body = JSON.stringify(body);
  const res = await fetch(`${API_BASE}${path}`, opts);
  if (!res.ok) {
    const { body: errorBody, message } = await parseErrorBody(res);
    throw new ApiError(res.status, errorBody, message);
  }
  if (res.status === 204) {
    // SAFETY: callers of 204 endpoints intentionally use an undefined response value.
    return undefined as T;
  }
  const payload = await readJson(res);
  // SAFETY: each API adapter supplies the endpoint-owned response type at its call site.
  return payload as T;
}

export const api = {
  get: <T>(path: string) => request<T>("GET", path),
  post: <T, Body = object>(path: string, body?: Body) => request<T, Body>("POST", path, body),
  put: <T, Body = object>(path: string, body?: Body) => request<T, Body>("PUT", path, body),
  patch: <T, Body = object>(path: string, body?: Body) => request<T, Body>("PATCH", path, body),
  delete: <T>(path: string) => request<T>("DELETE", path),
};
