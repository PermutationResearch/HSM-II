import { createHash, randomBytes } from "node:crypto";

import { isStringValue, type JsonValue } from "@/app/lib/json-value";

export const CLI_SCOPES = [
  "company_os:tasks",
  "company_os:memory",
  "company_os:customers",
  "company_os:connectors",
  "company_os:tools",
  "company_os:workspace_files",
  "company_os:validation",
] as const;

export type CliScope = (typeof CLI_SCOPES)[number];

export type CliGrant = {
  access_token: string;
  refresh_token: string;
  refresh_expires_at: string;
  session_id: string;
  company_id: string;
  company_slug: string;
  principal: string;
  scopes: CliScope[];
};

type BrowserGrant = CliGrant & { challenge: string; clientId: string; expiresAt: number };
type DeviceGrant = { deviceHash: string; userCode: string; clientId: string; scopes: CliScope[]; expiresAt: number; grant?: CliGrant };
type BrokerState = { browser: Map<string, BrowserGrant>; devices: Map<string, DeviceGrant>; users: Map<string, string> };
export type DeviceAuthorization = { device_code: string; user_code: string; expires_in: number; interval: number };

declare global {
  var __companyOsCliAuthBroker: BrokerState | undefined;
}

const state = globalThis.__companyOsCliAuthBroker ??= { browser: new Map(), devices: new Map(), users: new Map() };
const CLI_SCOPE_SET = new Set<string>(CLI_SCOPES);

function digest(value: string): string {
  return createHash("sha256").update(value).digest("hex");
}

function opaque(bytes = 32): string {
  return randomBytes(bytes).toString("base64url");
}

function cleanup(): void {
  const now = Date.now();
  for (const [key, value] of state.browser) if (value.expiresAt <= now) state.browser.delete(key);
  for (const [key, value] of state.devices) {
    if (value.expiresAt <= now) {
      state.devices.delete(key);
      state.users.delete(value.userCode);
    }
  }
}

function isCliScope(value: string): value is CliScope {
  return CLI_SCOPE_SET.has(value);
}

export function validateCliScopes(value: JsonValue | undefined): CliScope[] {
  const requested = Array.isArray(value) ? value : isStringValue(value) ? value.split(/[ ,]+/) : [];
  const normalized = [...new Set(requested.filter(isStringValue).map((item) => item.trim()).filter(Boolean))];
  if (normalized.length === 0 || normalized.some((scope) => !isCliScope(scope))) {
    throw new Error("One or more requested Company OS CLI scopes are invalid");
  }
  return normalized.filter(isCliScope);
}

export function createBrowserCode(clientId: string, challenge: string, grant: CliGrant): string {
  cleanup();
  if (clientId !== "companyos-cli" || !/^[A-Za-z0-9_-]{43}$/.test(challenge)) throw new Error("Invalid Company OS CLI PKCE request");
  const code = opaque();
  state.browser.set(digest(code), { ...grant, challenge, clientId, expiresAt: Date.now() + 5 * 60_000 });
  return code;
}

export function exchangeBrowserCode(clientId: string, code: string, verifier: string): CliGrant | undefined {
  cleanup();
  const key = digest(code);
  const pending = state.browser.get(key);
  if (!pending || pending.clientId !== clientId) return undefined;
  const challenge = createHash("sha256").update(verifier).digest("base64url");
  if (challenge !== pending.challenge) return undefined;
  state.browser.delete(key);
  const { expiresAt: _, challenge: __, clientId: ___, ...grant } = pending;
  return grant;
}

export function createDeviceAuthorization(clientId: string, scopes: CliScope[]): DeviceAuthorization {
  cleanup();
  if (clientId !== "companyos-cli") throw new Error("Invalid Company OS CLI client");
  const deviceCode = opaque();
  const userCode = `${opaque(5).slice(0, 4)}-${opaque(5).slice(0, 4)}`.toUpperCase();
  const entry: DeviceGrant = { deviceHash: digest(deviceCode), userCode, clientId, scopes, expiresAt: Date.now() + 10 * 60_000 };
  state.devices.set(entry.deviceHash, entry);
  state.users.set(userCode, entry.deviceHash);
  return { device_code: deviceCode, user_code: userCode, expires_in: 600, interval: 5 };
}

export function requestedDeviceScopes(userCode: string): CliScope[] | undefined {
  cleanup();
  const hash = state.users.get(userCode.toUpperCase());
  return hash ? state.devices.get(hash)?.scopes : undefined;
}

export function approveDevice(userCode: string, grant: CliGrant): boolean {
  cleanup();
  const hash = state.users.get(userCode.toUpperCase());
  const pending = hash ? state.devices.get(hash) : undefined;
  if (!pending) return false;
  pending.grant = grant;
  return true;
}

export function exchangeDeviceCode(clientId: string, deviceCode: string): "pending" | CliGrant | undefined {
  cleanup();
  const key = digest(deviceCode);
  const pending = state.devices.get(key);
  if (!pending || pending.clientId !== clientId) return undefined;
  if (!pending.grant) return "pending";
  state.devices.delete(key);
  state.users.delete(pending.userCode);
  return pending.grant;
}
