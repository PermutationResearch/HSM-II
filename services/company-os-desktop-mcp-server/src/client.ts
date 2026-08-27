import { z } from "zod";

import type { DesktopMcpConfig } from "./config.js";
import {
  ComputerInputSchema,
  DESKTOP_COMPUTER_SCHEMA,
  DESKTOP_OBSERVE_SCHEMA,
  DESKTOP_READINESS_SCHEMA,
  ObserveInputSchema,
  type ComputerInput,
  type ObserveInput,
} from "./contracts.js";

const MAX_RESPONSE_BYTES = 1024 * 1024;

const ReadinessSchema = z.object({
  schema: z.literal(DESKTOP_READINESS_SCHEMA),
  healthy: z.literal(true),
  company_id: z.string().uuid(),
  run_id: z.string().uuid(),
  adapter_id: z.string().uuid(),
  adapter_generation: z.number().int().positive(),
}).passthrough();

const ObserveResponseSchema = z.object({
  frame_id: z.string().uuid(),
  snapshot_id: z.string().uuid().nullable().optional(),
}).passthrough();

const ReadinessObservationResponseSchema = z.object({
  accepted: z.literal(true),
}).passthrough();

export class DesktopAdapterUnavailableError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "DesktopAdapterUnavailableError";
  }
}

export class CompanyOsDesktopApiError extends Error {
  readonly status: number;
  readonly body: unknown;

  constructor(status: number, body: unknown) {
    super(`Company OS desktop-control API returned HTTP ${status}`);
    this.name = "CompanyOsDesktopApiError";
    this.status = status;
    this.body = body;
  }
}

type ClientOptions = {
  fetchImpl?: typeof fetch;
  timeoutMs?: number;
  now?: () => Date;
};

type ObservationIdentity = {
  frameId?: string;
  snapshotId?: string;
};

function asRecord(value: unknown): Record<string, unknown> | undefined {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? value as Record<string, unknown>
    : undefined;
}

function uuidField(value: Record<string, unknown> | undefined, key: string): string | undefined {
  const parsed = z.string().uuid().safeParse(value?.[key]);
  return parsed.success ? parsed.data : undefined;
}

function returnedObservationIdentity(value: unknown): ObservationIdentity {
  const response = asRecord(value);
  const settlement = asRecord(response?.settlement);
  return {
    frameId: uuidField(response, "frame_id")
      ?? uuidField(response, "post_frame_id")
      ?? uuidField(settlement, "post_frame_id"),
    snapshotId: uuidField(response, "snapshot_id")
      ?? uuidField(response, "post_snapshot_id")
      ?? uuidField(settlement, "post_snapshot_id"),
  };
}

async function boundedResponseText(response: Response): Promise<string> {
  const declared = response.headers.get("content-length");
  if (declared && Number(declared) > MAX_RESPONSE_BYTES) {
    throw new Error(`Company OS desktop-control response exceeds ${MAX_RESPONSE_BYTES} bytes`);
  }
  if (!response.body) return "";
  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  let bytes = 0;
  let text = "";
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      if (!value) continue;
      bytes += value.byteLength;
      if (bytes > MAX_RESPONSE_BYTES) {
        await reader.cancel().catch(() => undefined);
        throw new Error(`Company OS desktop-control response exceeds ${MAX_RESPONSE_BYTES} bytes`);
      }
      text += decoder.decode(value, { stream: true });
    }
  } finally {
    reader.releaseLock();
  }
  return text + decoder.decode();
}

function parseJson(text: string): unknown {
  if (!text) return {};
  try {
    return JSON.parse(text);
  } catch {
    throw new Error("Company OS desktop-control response was not valid JSON");
  }
}

export class CompanyOsDesktopClient {
  private readonly fetchImpl: typeof fetch;
  private readonly timeoutMs: number;
  private readonly apiOrigin: string;
  private readonly now: () => Date;

  constructor(
    readonly config: DesktopMcpConfig,
    options: ClientOptions = {},
  ) {
    this.fetchImpl = options.fetchImpl ?? fetch;
    this.timeoutMs = options.timeoutMs ?? 30_000;
    this.now = options.now ?? (() => new Date());
    this.apiOrigin = new URL(config.apiBase).origin;
    if (config.apiBase !== this.apiOrigin) {
      throw new Error("desktop MCP API base must be an origin");
    }
  }

  private headers(hasBody: boolean): Headers {
    const headers = new Headers({
      accept: "application/json",
      authorization: `Bearer ${this.config.bearerToken}`,
      "x-hsm-principal-token": this.config.principalToken,
      "x-hsm-principal-company-id": this.config.principalCompanyId,
      "x-hsm-run-capability-grant": this.config.runGrant,
      "x-hsm-run-capability-signature": this.config.runGrantSignature,
      "x-hsm-desktop-adapter-id": this.config.adapterId,
      "x-hsm-desktop-adapter-generation": String(this.config.adapterGeneration),
    });
    if (hasBody) headers.set("content-type", "application/json");
    return headers;
  }

  private async request(path: string, method: "GET" | "POST", body?: unknown): Promise<unknown> {
    if (!path.startsWith("/") || path.startsWith("//")) {
      throw new Error("desktop-control request path must be origin-relative");
    }
    const url = new URL(path, `${this.apiOrigin}/`);
    if (url.origin !== this.apiOrigin) {
      throw new Error("desktop-control request escaped the configured API origin");
    }
    const response = await this.fetchImpl(url, {
      method,
      headers: this.headers(body !== undefined),
      body: body === undefined ? undefined : JSON.stringify(body),
      redirect: "error",
      signal: AbortSignal.timeout(this.timeoutMs),
    });
    const parsed = parseJson(await boundedResponseText(response));
    if (!response.ok) throw new CompanyOsDesktopApiError(response.status, parsed);
    return parsed;
  }

  async readiness(): Promise<z.infer<typeof ReadinessSchema>> {
    const encodedCompany = encodeURIComponent(this.config.companyId);
    const result = await this.request(
      `/api/company/companies/${encodedCompany}/desktop-control/readiness`,
      "GET",
    );
    const parsed = ReadinessSchema.safeParse(result);
    if (!parsed.success) {
      throw new DesktopAdapterUnavailableError("Company OS has not observed a healthy desktop adapter");
    }
    const readiness = parsed.data;
    if (
      readiness.company_id.toLowerCase() !== this.config.companyId
      || readiness.run_id.toLowerCase() !== this.config.runId
      || readiness.adapter_id !== this.config.adapterId
      || readiness.adapter_generation !== this.config.adapterGeneration
    ) {
      throw new DesktopAdapterUnavailableError("Company OS desktop adapter readiness is stale or bound to another authority");
    }
    return readiness;
  }

  private async recordDesktopBridgeReadiness(
    operation: "company_os_desktop_observe" | "company_os_desktop_computer",
    idempotencyKey: string,
    result: unknown,
  ): Promise<void> {
    const identity = returnedObservationIdentity(result);
    try {
      const response = await this.request(
        `/api/company/companies/${encodeURIComponent(this.config.companyId)}/setup-readiness/observations`,
        "POST",
        {
          kind: "desktop_bridge",
          status: "ready",
          observed_at: this.now().toISOString(),
          idempotency_key: idempotencyKey,
          instance_id: this.config.adapterId,
          protocol: "desktop_mcp_v1",
          operation,
          ...(identity.frameId ? { frame_id: identity.frameId } : {}),
          ...(identity.snapshotId ? { snapshot_id: identity.snapshotId } : {}),
        },
      );
      ReadinessObservationResponseSchema.parse(response);
    } catch (error) {
      const message = error instanceof CompanyOsDesktopApiError
        ? `HTTP ${error.status}`
        : error instanceof Error ? error.message : String(error);
      process.stderr.write(`[company-os-desktop-mcp] readiness observation failed after ${operation}: ${message}\n`);
    }
  }

  async observe(input: ObserveInput): Promise<unknown> {
    const parsedInput = ObserveInputSchema.parse(input);
    await this.readiness();
    const result = await this.request(
      `/api/company/companies/${encodeURIComponent(this.config.companyId)}/agent-runs/${encodeURIComponent(this.config.runId)}/desktop-control/observe`,
      "POST",
      {
        schema: DESKTOP_OBSERVE_SCHEMA,
        idempotency_key: parsedInput.idempotency_key,
      },
    );
    const parsed = ObserveResponseSchema.parse(result);
    await this.recordDesktopBridgeReadiness(
      "company_os_desktop_observe",
      parsedInput.idempotency_key,
      parsed,
    );
    return parsed;
  }

  async computer(input: ComputerInput): Promise<unknown> {
    const parsedInput = ComputerInputSchema.parse(input);
    await this.readiness();
    const result = await this.request(
      `/api/company/companies/${encodeURIComponent(this.config.companyId)}/agent-runs/${encodeURIComponent(this.config.runId)}/desktop-control/computer`,
      "POST",
      {
        schema: DESKTOP_COMPUTER_SCHEMA,
        ...parsedInput,
      },
    );
    await this.recordDesktopBridgeReadiness(
      "company_os_desktop_computer",
      parsedInput.idempotency_key,
      result,
    );
    return result;
  }
}
