/**
 * Minimal Chrome DevTools Protocol client.
 *
 * Zero dependencies: uses the global `fetch` and `WebSocket` shipped with Node >= 22.
 * Only the surface Attune needs is implemented — target discovery, request/response
 * command dispatch, and event subscription.
 */

export interface CdpTarget {
  id: string;
  type: string;
  title: string;
  url: string;
  webSocketDebuggerUrl?: string;
}

export interface CdpEvent {
  method: string;
  params: Record<string, unknown>;
  sessionId?: string;
}

const DISCOVERY_TIMEOUT_MS = 3_000;

/** Loopback only. A CDP endpoint is unauthenticated; a non-local address would expose the renderer. */
export function assertLoopback(host: string): void {
  if (host !== "127.0.0.1" && host !== "localhost" && host !== "::1") {
    throw new Error(
      `refusing to attach to CDP host ${host}: the DevTools endpoint is unauthenticated and must stay on loopback`,
    );
  }
}

export async function listTargets(port: number, host = "127.0.0.1"): Promise<CdpTarget[]> {
  assertLoopback(host);
  const response = await fetch(`http://${host}:${port}/json/list`, {
    signal: AbortSignal.timeout(DISCOVERY_TIMEOUT_MS),
  });
  if (!response.ok) {
    throw new Error(`CDP discovery failed on ${host}:${port} — HTTP ${response.status}`);
  }
  return (await response.json()) as CdpTarget[];
}

export async function browserVersion(port: number, host = "127.0.0.1"): Promise<Record<string, string>> {
  assertLoopback(host);
  const response = await fetch(`http://${host}:${port}/json/version`, {
    signal: AbortSignal.timeout(DISCOVERY_TIMEOUT_MS),
  });
  if (!response.ok) throw new Error(`CDP version probe failed — HTTP ${response.status}`);
  return (await response.json()) as Record<string, string>;
}

/** Poll until a CDP endpoint answers, so a freshly launched app can be awaited. */
export async function waitForEndpoint(
  port: number,
  host = "127.0.0.1",
  timeoutMs = 20_000,
): Promise<CdpTarget[]> {
  const deadline = Date.now() + timeoutMs;
  let lastError: unknown;
  while (Date.now() < deadline) {
    try {
      const targets = await listTargets(port, host);
      if (targets.some((target) => target.type === "page")) return targets;
    } catch (error) {
      lastError = error;
    }
    await new Promise((resolve) => setTimeout(resolve, 400));
  }
  throw new Error(
    `no CDP page target appeared on ${host}:${port} within ${timeoutMs}ms` +
      (lastError instanceof Error ? ` (last error: ${lastError.message})` : ""),
  );
}

type PendingCommand = {
  resolve: (value: Record<string, unknown>) => void;
  reject: (error: Error) => void;
};

export class CdpSession {
  private readonly socket: WebSocket;
  private readonly pending = new Map<number, PendingCommand>();
  private readonly listeners = new Map<string, Set<(event: CdpEvent) => void>>();
  private nextId = 1;
  private closed = false;

  private constructor(socket: WebSocket) {
    this.socket = socket;
    this.socket.onmessage = (event) => this.receive(String(event.data));
    this.socket.onclose = () => this.failAll(new Error("CDP socket closed"));
    this.socket.onerror = () => this.failAll(new Error("CDP socket error"));
  }

  static connect(webSocketDebuggerUrl: string, timeoutMs = 10_000): Promise<CdpSession> {
    return new Promise((resolve, reject) => {
      const socket = new WebSocket(webSocketDebuggerUrl);
      const timer = setTimeout(() => {
        socket.close();
        reject(new Error(`timed out connecting to ${webSocketDebuggerUrl}`));
      }, timeoutMs);
      socket.onopen = () => {
        clearTimeout(timer);
        resolve(new CdpSession(socket));
      };
      socket.onerror = () => {
        clearTimeout(timer);
        reject(new Error(`failed to connect to ${webSocketDebuggerUrl}`));
      };
    });
  }

  get isClosed(): boolean {
    return this.closed;
  }

  send(method: string, params: Record<string, unknown> = {}): Promise<Record<string, unknown>> {
    if (this.closed) return Promise.reject(new Error(`CDP session is closed (${method})`));
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.socket.send(JSON.stringify({ id, method, params }));
    });
  }

  on(method: string, handler: (event: CdpEvent) => void): () => void {
    const handlers = this.listeners.get(method) ?? new Set();
    handlers.add(handler);
    this.listeners.set(method, handlers);
    return () => handlers.delete(handler);
  }

  onClose(handler: () => void): void {
    this.socket.addEventListener("close", handler, { once: true });
  }

  close(): void {
    this.closed = true;
    try {
      this.socket.close();
    } catch {
      /* already closing */
    }
  }

  private receive(raw: string): void {
    let message: Record<string, unknown>;
    try {
      message = JSON.parse(raw) as Record<string, unknown>;
    } catch {
      return;
    }
    if (typeof message.id === "number") {
      const pending = this.pending.get(message.id);
      if (!pending) return;
      this.pending.delete(message.id);
      const error = message.error as { message?: string; data?: string } | undefined;
      if (error) {
        pending.reject(new Error(`${error.message ?? "CDP error"}${error.data ? `: ${error.data}` : ""}`));
      } else {
        pending.resolve((message.result as Record<string, unknown>) ?? {});
      }
      return;
    }
    const method = message.method;
    if (typeof method !== "string") return;
    const event: CdpEvent = {
      method,
      params: (message.params as Record<string, unknown>) ?? {},
      sessionId: message.sessionId as string | undefined,
    };
    for (const handler of this.listeners.get(method) ?? []) handler(event);
  }

  private failAll(error: Error): void {
    this.closed = true;
    for (const pending of this.pending.values()) pending.reject(error);
    this.pending.clear();
  }
}
