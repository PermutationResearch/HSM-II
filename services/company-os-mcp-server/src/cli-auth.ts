import { createHash, randomBytes, timingSafeEqual } from "node:crypto";
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { isIP } from "node:net";
import { homedir, userInfo } from "node:os";
import { dirname, join } from "node:path";
import { chmodSync, linkSync, lstatSync, mkdirSync, readFileSync, renameSync, unlinkSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

export const DEFAULT_CLI_SCOPES = [
  "company_os:tasks",
  "company_os:memory",
  "company_os:customers",
  "company_os:connectors",
  "company_os:tools",
  "company_os:workspace_files",
  "company_os:validation",
] as const;

function isLoopbackHostname(hostname: string): boolean {
  const host = hostname.toLowerCase().replace(/^\[|\]$/g, "").replace(/\.$/, "");
  if (host === "localhost" || host.endsWith(".localhost") || host === "::1" || host === "::" || host === "0.0.0.0") {
    return true;
  }
  if (isIP(host) === 4) return host.startsWith("127.") || host.startsWith("0.");
  if (isIP(host) === 6) return host.startsWith("::ffff:127.") || host.startsWith("::ffff:0.");
  return false;
}

export interface CredentialStore {
  readonly storageType?: string;
  get(): Promise<string | undefined>;
  set(value: string): Promise<void>;
  delete(): Promise<void>;
  /**
   * Run `work` while no other process can read-rotate-write this credential.
   * The server rotates refresh tokens single-use, so two CLI commands that
   * refresh from the same stored token race and one of them loses.
   */
  exclusive?<T>(work: () => Promise<T>): Promise<T>;
}

/** A lock older than any refresh round trip (30 s request timeout) is abandoned. */
const CREDENTIAL_LOCK_STALE_MS = 120_000;
const CREDENTIAL_LOCK_TIMEOUT_MS = 180_000;

function processIsAlive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === "EPERM";
  }
}

function releaseCredentialLock(lockPath: string, inode: number): void {
  try {
    if (lstatSync(lockPath).ino === inode) unlinkSync(lockPath);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
  }
}

function removeStaleCredentialLock(lockPath: string): void {
  let stat;
  try {
    stat = lstatSync(lockPath);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return;
    throw error;
  }
  let owner: number | undefined;
  try {
    const value = JSON.parse(readFileSync(lockPath, "utf8")) as unknown;
    if (isRecord(value) && typeof value.pid === "number") owner = value.pid;
  } catch {
    // The owner may still be writing its lock; only age can expire it.
  }
  const orphaned = owner !== undefined && !processIsAlive(owner);
  if (!orphaned && Date.now() - stat.mtimeMs <= CREDENTIAL_LOCK_STALE_MS) return;
  const moved = `${lockPath}.${process.pid}.${randomBytes(8).toString("hex")}.stale`;
  try {
    renameSync(lockPath, moved);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return;
    throw error;
  }
  if (lstatSync(moved).ino !== stat.ino) {
    // Another command replaced the stale lock first; put its live lock back.
    try { linkSync(moved, lockPath); } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "EEXIST") throw error;
    }
  }
  unlinkSync(moved);
}

/**
 * Hold an O_EXCL lock file while `work` runs. A file store skips the lock
 * when its directory is missing (nothing is stored to race on); a keychain
 * store creates a private directory for its lock instead.
 */
async function withCredentialLock<T>(
  lockPath: string,
  work: () => Promise<T>,
  options: { lockless?: "when_directory_missing" } = {},
): Promise<T> {
  if (options.lockless === undefined) ensurePrivateLockDirectory(dirname(lockPath));
  const deadline = Date.now() + CREDENTIAL_LOCK_TIMEOUT_MS;
  let inode: number | undefined;
  for (;;) {
    try {
      writeFileSync(lockPath, JSON.stringify({ pid: process.pid, acquired_at: new Date().toISOString() }), {
        encoding: "utf8",
        mode: 0o600,
        flag: "wx",
      });
      inode = lstatSync(lockPath).ino;
      break;
    } catch (error) {
      const code = (error as NodeJS.ErrnoException).code;
      if (code === "ENOENT" && options.lockless === "when_directory_missing") break;
      if (code !== "EEXIST") throw error;
    }
    removeStaleCredentialLock(lockPath);
    if (Date.now() > deadline) {
      throw new Error(`Timed out waiting for another Company OS command to finish refreshing the CLI session (${lockPath})`);
    }
    await new Promise((resolve) => setTimeout(resolve, 20 + Math.floor(Math.random() * 30)));
  }
  try {
    return await work();
  } finally {
    if (inode !== undefined) releaseCredentialLock(lockPath, inode);
  }
}

function ensurePrivateLockDirectory(directory: string): void {
  mkdirSync(directory, { recursive: true, mode: 0o700 });
  const stat = lstatSync(directory);
  if (!stat.isDirectory() || stat.isSymbolicLink()) {
    throw new Error(`Company OS CLI lock directory must be a real directory: ${directory}`);
  }
  if (typeof process.getuid === "function" && stat.uid !== process.getuid()) {
    throw new Error(`Company OS CLI lock directory must be owned by the current user: ${directory}`);
  }
}

/** Per-user location for the keychain store's refresh lock. */
function defaultKeychainLockPath(platform: NodeJS.Platform): string {
  if (platform === "darwin") return join(homedir(), "Library", "Application Support", "Company OS", "cli-keychain.lock");
  if (platform === "win32") {
    return join(process.env.LOCALAPPDATA || join(homedir(), "AppData", "Local"), "Company OS", "cli-keychain.lock");
  }
  return join(process.env.XDG_STATE_HOME || join(homedir(), ".local", "state"), "companyos", "cli-keychain.lock");
}

/** macOS CLI auth store that never invokes Keychain UI or prompts. */
export class PrivateFileCredentialStore implements CredentialStore {
  readonly storageType = "private_file";
  private readonly path: string;

  constructor(path = join(homedir(), "Library", "Application Support", "Company OS", "cli-refresh.json")) {
    this.path = path;
  }

  async exclusive<T>(work: () => Promise<T>): Promise<T> {
    // No credential directory means no stored credential to race on.
    return await withCredentialLock(`${this.path}.lock`, work, { lockless: "when_directory_missing" });
  }

  async get(): Promise<string | undefined> {
    const directory = dirname(this.path);
    let directoryStat;
    try {
      directoryStat = lstatSync(directory);
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") return undefined;
      throw error;
    }
    if (!directoryStat.isDirectory() || directoryStat.isSymbolicLink()) {
      throw new Error(`Company OS CLI credential directory must be a real directory: ${directory}`);
    }
    if ((directoryStat.mode & 0o077) !== 0) {
      throw new Error(`Company OS CLI credential directory must have mode 0700: ${directory}`);
    }
    if (typeof process.getuid === "function" && directoryStat.uid !== process.getuid()) {
      throw new Error(`Company OS CLI credential directory must be owned by the current user: ${directory}`);
    }
    let stat;
    try {
      stat = lstatSync(this.path);
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") return undefined;
      throw error;
    }
    if (!stat.isFile() || stat.isSymbolicLink()) {
      throw new Error(`Company OS CLI credential must be a regular non-symlink file: ${this.path}`);
    }
    if ((stat.mode & 0o077) !== 0) {
      throw new Error(`Company OS CLI credential must have mode 0600: ${this.path}`);
    }
    if (typeof process.getuid === "function" && stat.uid !== process.getuid()) {
      throw new Error(`Company OS CLI credential must be owned by the current user: ${this.path}`);
    }
    return readFileSync(this.path, "utf8") || undefined;
  }

  async set(value: string): Promise<void> {
    if (!value) throw new Error("refusing to store an empty Company OS CLI credential");
    const directory = dirname(this.path);
    mkdirSync(directory, { recursive: true, mode: 0o700 });
    const directoryStat = lstatSync(directory);
    if (!directoryStat.isDirectory() || directoryStat.isSymbolicLink()) {
      throw new Error(`Company OS CLI credential directory must be a real directory: ${directory}`);
    }
    if (typeof process.getuid === "function" && directoryStat.uid !== process.getuid()) {
      throw new Error(`Company OS CLI credential directory must be owned by the current user: ${directory}`);
    }
    if ((directoryStat.mode & 0o077) !== 0) chmodSync(directory, 0o700);
    const temporary = `${this.path}.${process.pid}.${randomBytes(8).toString("hex")}.tmp`;
    try {
      writeFileSync(temporary, value, { encoding: "utf8", mode: 0o600, flag: "wx" });
      renameSync(temporary, this.path);
    } finally {
      try { unlinkSync(temporary); } catch (error) {
        if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
      }
    }
  }

  async delete(): Promise<void> {
    try {
      unlinkSync(this.path);
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
    }
  }
}

export interface BrowserAuthorization {
  authorize(url: string, expectedState: string): Promise<string>;
}

export interface CommandRunner {
  run(file: string, args: string[], input?: string): Promise<{ stdout: string; stderr: string; code: number }>;
}

class SpawnCommandRunner implements CommandRunner {
  async run(file: string, args: string[], input?: string): Promise<{ stdout: string; stderr: string; code: number }> {
    return await new Promise((resolve, reject) => {
      const child = spawn(file, args, { stdio: ["pipe", "pipe", "pipe"], windowsHide: true });
      let stdout = "";
      let stderr = "";
      const append = (current: string, chunk: Buffer): string => `${current}${chunk.toString("utf8")}`.slice(0, 256 * 1024);
      child.stdout.on("data", (chunk: Buffer) => { stdout = append(stdout, chunk); });
      child.stderr.on("data", (chunk: Buffer) => { stderr = append(stderr, chunk); });
      child.once("error", reject);
      child.once("close", (code) => resolve({ stdout, stderr, code: code ?? 1 }));
      child.stdin.end(input);
    });
  }
}

const KEYCHAIN_SERVICE = "com.permutationresearch.companyos.cli";
const MACOS_KEYCHAIN_HELPER = fileURLToPath(new URL("../scripts/macos-keychain.swift", import.meta.url));

export class SystemKeychainCredentialStore implements CredentialStore {
  private readonly platform: NodeJS.Platform;
  private readonly runner: CommandRunner;
  private readonly account: string;
  private readonly lockPath: string;

  constructor(options: { platform?: NodeJS.Platform; runner?: CommandRunner; account?: string; lockPath?: string } = {}) {
    this.platform = options.platform ?? process.platform;
    this.runner = options.runner ?? new SpawnCommandRunner();
    this.account = options.account ?? userInfo().username;
    this.lockPath = options.lockPath ?? defaultKeychainLockPath(this.platform);
  }

  async exclusive<T>(work: () => Promise<T>): Promise<T> {
    return await withCredentialLock(this.lockPath, work);
  }

  private command(operation: "get" | "set" | "delete"): { file: string; args: string[] } {
    if (this.platform === "darwin") {
      return { file: "/usr/bin/swift", args: [MACOS_KEYCHAIN_HELPER, operation, KEYCHAIN_SERVICE, this.account] };
    }
    if (this.platform === "linux") {
      const attributes = ["service", KEYCHAIN_SERVICE, "account", this.account];
      if (operation === "get") return { file: "secret-tool", args: ["lookup", ...attributes] };
      if (operation === "set") return { file: "secret-tool", args: ["store", `--label=Company OS CLI`, ...attributes] };
      return { file: "secret-tool", args: ["clear", ...attributes] };
    }
    if (this.platform === "win32") {
      const prefix = "$v=[Windows.Security.Credentials.PasswordVault,Windows.Security.Credentials,ContentType=WindowsRuntime]::new();";
      const resource = KEYCHAIN_SERVICE.replaceAll("'", "''");
      const account = this.account.replaceAll("'", "''");
      if (operation === "get") return { file: "powershell.exe", args: ["-NoProfile", "-NonInteractive", "-Command", `${prefix}$c=$v.Retrieve('${resource}','${account}');$c.RetrievePassword();[Console]::Out.Write($c.Password)`] };
      if (operation === "set") return { file: "powershell.exe", args: ["-NoProfile", "-NonInteractive", "-Command", `${prefix}$p=[Console]::In.ReadToEnd();try{$v.Remove($v.Retrieve('${resource}','${account}'))}catch{};$v.Add([Windows.Security.Credentials.PasswordCredential]::new('${resource}','${account}',$p))`] };
      return { file: "powershell.exe", args: ["-NoProfile", "-NonInteractive", "-Command", `${prefix}try{$v.Remove($v.Retrieve('${resource}','${account}'))}catch{}`] };
    }
    throw new Error(`Company OS CLI does not support an OS keychain on ${this.platform}`);
  }

  async get(): Promise<string | undefined> {
    const command = this.command("get");
    const result = await this.runner.run(command.file, command.args);
    if (this.platform === "darwin" && result.code === 3) return undefined;
    if (result.code !== 0) {
      if (this.platform === "darwin") throw new Error(`OS keychain read failed: ${result.stderr.trim() || `exit ${result.code}`}`);
      return undefined;
    }
    return result.stdout.replace(/[\r\n]+$/, "") || undefined;
  }

  async set(value: string): Promise<void> {
    const command = this.command("set");
    const result = await this.runner.run(command.file, command.args, value);
    if (result.code !== 0) throw new Error(`OS keychain write failed: ${result.stderr.trim() || `exit ${result.code}`}`);
    if (this.platform === "darwin" && await this.get() !== value) {
      throw new Error("OS keychain write could not be verified");
    }
  }

  async delete(): Promise<void> {
    const command = this.command("delete");
    const result = await this.runner.run(command.file, command.args);
    if (result.code !== 0 && !(this.platform === "darwin" && result.code === 3) && !/could not be found|not found/i.test(result.stderr)) {
      throw new Error(`OS keychain deletion failed: ${result.stderr.trim() || `exit ${result.code}`}`);
    }
  }
}

export class LoopbackBrowserAuthorization implements BrowserAuthorization {
  private readonly openBrowser: boolean;
  private readonly runner: CommandRunner;
  private readonly onAuthorizationUrl: (url: string) => void;

  constructor(options: {
    openBrowser?: boolean;
    runner?: CommandRunner;
    onAuthorizationUrl?: (url: string) => void;
  } = {}) {
    this.openBrowser = options.openBrowser ?? true;
    this.runner = options.runner ?? new SpawnCommandRunner();
    this.onAuthorizationUrl = options.onAuthorizationUrl ?? (() => {});
  }

  async authorize(url: string, expectedState: string): Promise<string> {
    return await new Promise((resolve, reject) => {
      let settled = false;
      const finish = (error?: Error, code?: string) => {
        if (settled) return;
        settled = true;
        clearTimeout(timeout);
        server.close();
        if (error) reject(error);
        else resolve(code ?? "");
      };
      const server = createServer((request, response) => {
        const callback = new URL(request.url ?? "/", "http://127.0.0.1");
        if (callback.pathname !== "/callback") {
          response.writeHead(404, { "content-type": "text/plain; charset=utf-8" });
          response.end("Not found");
          return;
        }
        const state = callback.searchParams.get("state") ?? "";
        const expected = Buffer.from(expectedState);
        const received = Buffer.from(state);
        if (expected.length !== received.length || !timingSafeEqual(expected, received)) {
          response.writeHead(400, { "content-type": "text/plain; charset=utf-8" });
          response.end("Invalid Company OS login state. You may close this window.");
          finish(new Error("Company OS login callback state did not match"));
          return;
        }
        const error = callback.searchParams.get("error");
        const code = callback.searchParams.get("code");
        if (error || !code) {
          response.writeHead(400, { "content-type": "text/plain; charset=utf-8" });
          response.end("Company OS login was not approved. You may close this window.");
          finish(new Error(`Company OS login was not approved${error ? `: ${error}` : ""}`));
          return;
        }
        response.writeHead(200, {
          "content-type": "text/html; charset=utf-8",
          "cache-control": "no-store",
          "content-security-policy": "default-src 'none'; style-src 'unsafe-inline'",
        });
        response.end("<!doctype html><title>Company OS CLI</title><main style=\"font:16px system-ui;padding:3rem\"><h1>Company OS CLI is connected</h1><p>You can close this window and return to your terminal.</p></main>");
        finish(undefined, code);
      });
      const timeout = setTimeout(() => finish(new Error("Company OS browser login timed out")), 5 * 60_000);
      server.once("error", (error) => finish(error));
      server.listen(0, "127.0.0.1", async () => {
        const address = server.address();
        if (!address || typeof address === "string") {
          finish(new Error("Company OS could not allocate a loopback login callback"));
          return;
        }
        const authorization = new URL(url);
        authorization.searchParams.set("redirect_uri", `http://127.0.0.1:${address.port}/callback`);
        const target = authorization.toString();
        this.onAuthorizationUrl(target);
        if (!this.openBrowser) return;
        const opener = process.platform === "darwin"
          ? { file: "/usr/bin/open", args: [target] }
          : process.platform === "win32"
            ? { file: "rundll32.exe", args: ["url.dll,FileProtocolHandler", target] }
            : { file: "xdg-open", args: [target] };
        const opened = await this.runner.run(opener.file, opener.args);
        if (opened.code !== 0) finish(new Error(`Could not open Company OS login in a browser: ${opened.stderr.trim() || `exit ${opened.code}`}`));
      });
    });
  }
}

export type CliLoginInput = {
  consoleUrl?: string;
  company?: string;
  /** Replace a live stored session instead of reporting it. */
  force?: boolean;
};

/** What the stored credential says about this console and company before a login. */
type LoginPreflight =
  | { kind: "none" }
  | { kind: "live"; status: Record<string, unknown> }
  | { kind: "lapsed"; companySlug: string };

/** What happened to a previously stored CLI session when a new one replaced it. */
type PreviousSessionOutcome = "revoked" | "already_ended" | "revoke_failed";

class CliAuthResponseError extends Error {
  readonly status: number;
  readonly detail: string;

  constructor(status: number, detail: string) {
    super(`Company OS authentication failed (${status}): ${detail}`);
    this.status = status;
    this.detail = detail;
    this.name = "CliAuthResponseError";
  }
}

function isEndedSessionError(error: unknown): error is CliAuthResponseError {
  return error instanceof CliAuthResponseError
    && error.status === 401
    && error.detail === "invalid, expired, or revoked CLI refresh credential";
}

function sessionAuthorizationError(error: CliAuthResponseError, action: string): Error {
  return new Error(
    `Company OS could not ${action} the CLI session (HTTP ${error.status}). Check Console access; if the session was revoked, run `
      + "`companyos login --force` to request a fresh session.",
  );
}

function endedSessionStatus(credential: RefreshEnvelope, storageType: string): Record<string, unknown> {
  return {
    authenticated: false,
    session_expired: true,
    company_id: credential.company_id,
    company_slug: credential.company_slug,
    credential_store: storageType,
    message: `The saved Company OS session for ${credential.company_slug} has expired or was revoked. Run \`companyos login\` to sign in again.`,
  };
}

function parseSessionStatus(value: unknown, storageType: string): Record<string, unknown> {
  if (!isRecord(value) || value.authenticated !== true) {
    throw new Error("Company OS returned an invalid CLI session status");
  }
  const scopes = value.scopes;
  if (!Array.isArray(scopes) || scopes.some((scope) => typeof scope !== "string")) {
    throw new Error("Company OS returned invalid CLI session scopes");
  }
  return {
    authenticated: true,
    company_id: stringField(value, "company_id"),
    company_slug: stringField(value, "company_slug"),
    principal: stringField(value, "principal"),
    scopes,
    refresh_expires_at: stringField(value, "refresh_expires_at"),
    credential_store: storageType,
  };
}

type TokenResponse = {
  token_type: "Bearer";
  access_token: string;
  expires_in: number;
  refresh_token: string;
  refresh_expires_at: string;
  session_id: string;
  company_id: string;
  company_slug: string;
  principal: string;
  scopes: string[];
};

type RefreshEnvelope = {
  schema: "hsm.company_os.cli_refresh.v1";
  console_url: string;
  session_id: string;
  company_id: string;
  company_slug: string;
  principal: string;
  scopes: string[];
  refresh_token: string;
  refresh_expires_at: string;
  /**
   * Every refresh revokes the session's other access tokens, so concurrent
   * commands share this one instead of each refreshing. It is no more
   * sensitive than the refresh token it sits beside.
   */
  cached_access?: CachedAccess;
};

type CachedAccess = {
  token: string;
  expires_at: string;
  api_base: string;
};

/** Reuse a cached access token only while it outlives a long command. */
const ACCESS_REUSE_MIN_REMAINING_MS = 10 * 60_000;
/** Reads of a credential that another command rotated mid-request. */
const ROTATED_CREDENTIAL_ATTEMPTS = 3;

function concurrentRotationError(): Error {
  return new Error("Another Company OS command kept rotating the CLI session; try again.");
}

export type CliAuthOptions = {
  credentialStore: CredentialStore;
  mcpCredentialStore?: CredentialStore;
  browserAuthorization: BrowserAuthorization;
  fetchImpl?: typeof fetch;
  wait?: (milliseconds: number) => Promise<void>;
  onDeviceCode?: (verificationUrl: string, userCode: string) => void;
};

function randomBase64Url(bytes = 32): string {
  return randomBytes(bytes).toString("base64url");
}

function consoleOrigin(raw?: string): string {
  const parsed = new URL(raw?.trim() || process.env.COMPANY_OS_CONSOLE_URL || "http://127.0.0.1:3050");
  const loopback = parsed.hostname === "127.0.0.1" || parsed.hostname === "localhost" || parsed.hostname === "[::1]";
  if (parsed.protocol !== "https:" && !(parsed.protocol === "http:" && loopback)) {
    throw new Error("Company OS Console login requires HTTPS or an HTTP loopback URL");
  }
  if (parsed.username || parsed.password || (parsed.pathname !== "/" && parsed.pathname !== "")) {
    throw new Error("Company OS Console URL must be an origin without credentials or a path");
  }
  return parsed.origin;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function stringField(value: Record<string, unknown>, key: string): string {
  const field = value[key];
  if (typeof field !== "string" || !field.trim()) throw new Error(`Company OS token response is missing ${key}`);
  return field;
}

function parseTokenResponse(value: unknown): TokenResponse {
  if (!isRecord(value)) throw new Error("Company OS token response must be an object");
  const expiresIn = value.expires_in;
  const scopes = value.scopes;
  if (value.token_type !== "Bearer" || typeof expiresIn !== "number" || expiresIn < 1 || expiresIn > 3600) {
    throw new Error("Company OS token response has invalid access-token metadata");
  }
  if (!Array.isArray(scopes) || scopes.some((scope) => typeof scope !== "string")) {
    throw new Error("Company OS token response has invalid scopes");
  }
  return {
    token_type: "Bearer",
    access_token: stringField(value, "access_token"),
    expires_in: expiresIn,
    refresh_token: stringField(value, "refresh_token"),
    refresh_expires_at: stringField(value, "refresh_expires_at"),
    session_id: stringField(value, "session_id"),
    company_id: stringField(value, "company_id"),
    company_slug: stringField(value, "company_slug"),
    principal: stringField(value, "principal"),
    scopes: scopes as string[],
  };
}

function parseRefreshEnvelope(raw: string): RefreshEnvelope {
  let value: unknown;
  try {
    value = JSON.parse(raw);
  } catch {
    throw new Error("Company OS CLI credential is not valid JSON; run `companyos logout` and sign in again");
  }
  if (!isRecord(value) || value.schema !== "hsm.company_os.cli_refresh.v1") {
    throw new Error("Company OS CLI credential has an unsupported schema");
  }
  const scopes = value.scopes;
  if (!Array.isArray(scopes) || scopes.some((scope) => typeof scope !== "string")) {
    throw new Error("Company OS CLI credential has invalid scopes");
  }
  const cachedAccess = parseCachedAccess(value.cached_access);
  return {
    schema: "hsm.company_os.cli_refresh.v1",
    console_url: consoleOrigin(stringField(value, "console_url")),
    session_id: stringField(value, "session_id"),
    company_id: stringField(value, "company_id"),
    company_slug: stringField(value, "company_slug"),
    principal: stringField(value, "principal"),
    scopes: scopes as string[],
    refresh_token: stringField(value, "refresh_token"),
    refresh_expires_at: stringField(value, "refresh_expires_at"),
    ...(cachedAccess ? { cached_access: cachedAccess } : {}),
  };
}

/** A malformed cache is ignored; the refresh token still works. */
function parseCachedAccess(value: unknown): CachedAccess | undefined {
  if (!isRecord(value)) return undefined;
  const { token, expires_at: expiresAt, api_base: apiBase } = value;
  if (typeof token !== "string" || !token || typeof apiBase !== "string" || !apiBase) return undefined;
  if (typeof expiresAt !== "string" || Number.isNaN(Date.parse(expiresAt))) return undefined;
  return { token, expires_at: expiresAt, api_base: apiBase };
}

async function jsonRequest(
  fetchImpl: typeof fetch,
  url: string,
  body: Record<string, unknown>,
  headers: Record<string, string> = {},
): Promise<unknown> {
  const response = await fetchImpl(url, {
    method: "POST",
    headers: { "content-type": "application/json", ...headers },
    body: JSON.stringify(body),
    redirect: "error",
    signal: AbortSignal.timeout(30_000),
  });
  const text = await response.text();
  if (text.length > 256 * 1024) throw new Error("Company OS authentication response exceeded 256 KiB");
  let value: unknown;
  try {
    value = text ? JSON.parse(text) : {};
  } catch {
    throw new Error("Company OS authentication response was not valid JSON");
  }
  if (!response.ok) {
    const message = isRecord(value) && typeof value.error === "string" ? value.error : `HTTP ${response.status}`;
    throw new CliAuthResponseError(response.status, message);
  }
  return value;
}

export class CompanyOsCliAuth {
  private readonly credentialStore: CredentialStore;
  private readonly mcpCredentialStore?: CredentialStore;
  private readonly browserAuthorization: BrowserAuthorization;
  private readonly fetchImpl: typeof fetch;
  private readonly wait: (milliseconds: number) => Promise<void>;

  private get credentialStoreType(): string {
    return this.credentialStore.storageType ?? "os_keychain";
  }
  private readonly onDeviceCode: (verificationUrl: string, userCode: string) => void;

  constructor(options: CliAuthOptions) {
    this.credentialStore = options.credentialStore;
    this.mcpCredentialStore = options.mcpCredentialStore;
    this.browserAuthorization = options.browserAuthorization;
    this.fetchImpl = options.fetchImpl ?? fetch;
    this.wait = options.wait ?? ((milliseconds) => new Promise((resolve) => setTimeout(resolve, milliseconds)));
    this.onDeviceCode = options.onDeviceCode ?? (() => {});
  }

  private async exclusive<T>(work: () => Promise<T>): Promise<T> {
    return this.credentialStore.exclusive ? await this.credentialStore.exclusive(work) : await work();
  }

  /**
   * A 401 for a refresh token proves only that this token ended. If another
   * command already stored a rotated one, deleting it would sign the user out.
   * Returns whether the ended credential was removed.
   */
  private async clearIfStill(raw: string): Promise<boolean> {
    if (await this.credentialStore.get() !== raw) return false;
    await this.credentialStore.delete();
    return true;
  }

  /**
   * Flow D: before opening a browser, ask the console whether the stored CLI
   * session for this console and company is still live. Only the CLI holds
   * the refresh credential, so only the CLI can answer this truthfully.
   */
  private async preflight(origin: string, company: string | undefined): Promise<LoginPreflight> {
    const raw = await this.credentialStore.get();
    if (!raw) return { kind: "none" };
    let credential: RefreshEnvelope;
    try {
      credential = parseRefreshEnvelope(raw);
    } catch {
      return { kind: "none" };
    }
    if (credential.console_url !== origin) return { kind: "none" };
    if (company && company !== credential.company_slug && company.toLowerCase() !== credential.company_id.toLowerCase()) {
      return { kind: "none" };
    }
    let response: Response;
    try {
      response = await this.fetchImpl(`${origin}/api/cli-auth/session`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ company_id: credential.company_id, refresh_token: credential.refresh_token }),
        redirect: "error",
        signal: AbortSignal.timeout(30_000),
      });
    } catch (error) {
      const reason = error instanceof Error ? error.message : String(error);
      throw new Error(`Company OS Console at ${origin} is unreachable; check that it is running and try again (${reason})`);
    }
    if (response.status === 401 || response.status === 403) return { kind: "lapsed", companySlug: credential.company_slug };
    if (!response.ok) return { kind: "none" };
    const text = await response.text();
    if (text.length > 256 * 1024) throw new Error("Company OS authentication response exceeded 256 KiB");
    return { kind: "live", status: parseSessionStatus(text ? JSON.parse(text) : {}, this.credentialStoreType) };
  }

  /**
   * Store a newly granted session. A different saved session would otherwise
   * be dropped while it stays live on its console
   * until expiry, so it is revoked first (best effort) and the outcome is
   * reported. The new session is stored even if that revoke fails.
   */
  private async storeReplacingPrevious(envelope: RefreshEnvelope): Promise<PreviousSessionOutcome | undefined> {
    return await this.exclusive(async () => await this.storeReplacingPreviousLocked(envelope));
  }

  private async storeReplacingPreviousLocked(envelope: RefreshEnvelope): Promise<PreviousSessionOutcome | undefined> {
    const raw = await this.credentialStore.get();
    let previous: RefreshEnvelope | undefined;
    try {
      previous = raw ? parseRefreshEnvelope(raw) : undefined;
    } catch {
      previous = undefined;
    }
    let outcome: PreviousSessionOutcome | undefined;
    if (previous && previous.session_id !== envelope.session_id) {
      try {
        const response = await this.fetchImpl(`${previous.console_url}/api/cli-auth/revoke`, {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ company_id: previous.company_id, refresh_token: previous.refresh_token }),
          redirect: "error",
          signal: AbortSignal.timeout(30_000),
        });
        outcome = response.ok ? "revoked" : response.status === 401 || response.status === 403 ? "already_ended" : "revoke_failed";
      } catch {
        outcome = "revoke_failed";
      }
    }
    await this.credentialStore.set(JSON.stringify(envelope));
    return outcome;
  }

  private alreadySignedIn(status: Record<string, unknown>): Record<string, unknown> {
    return {
      ...status,
      already_signed_in: true,
      message: `Already signed in to ${String(status.company_slug)} until ${String(status.refresh_expires_at)}. Use 'companyos logout' to end this session, or 'companyos login --force' to replace it.`,
    };
  }

  async login(input: CliLoginInput = {}): Promise<Record<string, unknown>> {
    const origin = consoleOrigin(input.consoleUrl);
    const preflight = input.force ? { kind: "none" as const } : await this.preflight(origin, input.company);
    if (preflight.kind === "live") return this.alreadySignedIn(preflight.status);
    const verifier = randomBase64Url();
    const challenge = createHash("sha256").update(verifier).digest("base64url");
    const state = randomBase64Url();
    const scopes = [...DEFAULT_CLI_SCOPES];
    const authorization = new URL("/cli/authorize", origin);
    authorization.searchParams.set("client_id", "companyos-cli");
    authorization.searchParams.set("response_type", "code");
    authorization.searchParams.set("code_challenge", challenge);
    authorization.searchParams.set("code_challenge_method", "S256");
    authorization.searchParams.set("state", state);
    authorization.searchParams.set("scopes", scopes.join(" "));
    if (input.company) authorization.searchParams.set("company", input.company);
    // A display hint only; the console never treats it as authority.
    if (preflight.kind === "lapsed") authorization.searchParams.set("reason", "lapsed");

    const code = await this.browserAuthorization.authorize(authorization.toString(), state);
    const token = parseTokenResponse(await jsonRequest(this.fetchImpl, `${origin}/api/cli-auth/token`, {
      grant_type: "authorization_code",
      code,
      code_verifier: verifier,
      client_id: "companyos-cli",
    }));
    const envelope: RefreshEnvelope = {
      schema: "hsm.company_os.cli_refresh.v1",
      console_url: origin,
      session_id: token.session_id,
      company_id: token.company_id,
      company_slug: token.company_slug,
      principal: token.principal,
      scopes: token.scopes,
      refresh_token: token.refresh_token,
      refresh_expires_at: token.refresh_expires_at,
    };
    const previousSession = await this.storeReplacingPrevious(envelope);
    return {
      authenticated: true,
      company_id: token.company_id,
      company_slug: token.company_slug,
      principal: token.principal,
      scopes: token.scopes,
      access_expires_in: token.expires_in,
      refresh_expires_at: token.refresh_expires_at,
      credential_store: this.credentialStoreType,
      ...(previousSession ? { previous_session: previousSession } : {}),
    };
  }

  async loginDevice(input: CliLoginInput = {}): Promise<Record<string, unknown>> {
    const origin = consoleOrigin(input.consoleUrl);
    const preflight = input.force ? { kind: "none" as const } : await this.preflight(origin, input.company);
    if (preflight.kind === "live") return this.alreadySignedIn(preflight.status);
    const requestedScopes = [...DEFAULT_CLI_SCOPES];
    const started = await jsonRequest(this.fetchImpl, `${origin}/api/cli-auth/device`, {
      client_id: "companyos-cli",
      company: input.company,
      scopes: requestedScopes,
    });
    if (!isRecord(started)) throw new Error("Company OS device authorization response must be an object");
    const deviceCode = stringField(started, "device_code");
    const userCode = stringField(started, "user_code");
    const verificationUri = stringField(started, "verification_uri");
    const expiresIn = typeof started.expires_in === "number" ? started.expires_in : 0;
    const interval = typeof started.interval === "number" ? started.interval : 5;
    if (expiresIn < 60 || expiresIn > 900 || interval < 1 || interval > 30) {
      throw new Error("Company OS device authorization response has invalid expiry metadata");
    }
    this.onDeviceCode(verificationUri, userCode);
    const deadline = Date.now() + expiresIn * 1000;
    let token: TokenResponse | undefined;
    while (Date.now() < deadline) {
      const response = await this.fetchImpl(`${origin}/api/cli-auth/token`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({
          grant_type: "urn:ietf:params:oauth:grant-type:device_code",
          device_code: deviceCode,
          client_id: "companyos-cli",
        }),
        redirect: "error",
        signal: AbortSignal.timeout(30_000),
      });
      const text = await response.text();
      if (text.length > 256 * 1024) throw new Error("Company OS authentication response exceeded 256 KiB");
      const value = text ? JSON.parse(text) as unknown : {};
      if (response.ok) {
        token = parseTokenResponse(value);
        break;
      }
      const pending = isRecord(value) && (value.error === "authorization_pending" || value.error === "slow_down");
      if (!pending) {
        const message = isRecord(value) && typeof value.error === "string" ? value.error : `HTTP ${response.status}`;
        throw new Error(`Company OS device authorization failed: ${message}`);
      }
      await this.wait(interval * 1000);
    }
    if (!token) throw new Error("Company OS device authorization expired before approval");
    const envelope: RefreshEnvelope = {
      schema: "hsm.company_os.cli_refresh.v1",
      console_url: origin,
      session_id: token.session_id,
      company_id: token.company_id,
      company_slug: token.company_slug,
      principal: token.principal,
      scopes: token.scopes,
      refresh_token: token.refresh_token,
      refresh_expires_at: token.refresh_expires_at,
    };
    const previousSession = await this.storeReplacingPrevious(envelope);
    return {
      authenticated: true,
      company_id: token.company_id,
      company_slug: token.company_slug,
      principal: token.principal,
      scopes: token.scopes,
      access_expires_in: token.expires_in,
      refresh_expires_at: token.refresh_expires_at,
      credential_store: this.credentialStoreType,
      ...(previousSession ? { previous_session: previousSession } : {}),
    };
  }

  async status(): Promise<Record<string, unknown>> {
    return await this.exclusive(async () => {
      for (let attempt = 1; ; attempt += 1) {
        const raw = await this.credentialStore.get();
        if (!raw) return { authenticated: false, credential_store: this.credentialStoreType };
        const credential = parseRefreshEnvelope(raw);
        try {
          return parseSessionStatus(await jsonRequest(this.fetchImpl, `${credential.console_url}/api/cli-auth/session`, {
            company_id: credential.company_id,
            refresh_token: credential.refresh_token,
          }), this.credentialStoreType);
        } catch (error) {
          if (isEndedSessionError(error)) {
            if (await this.clearIfStill(raw)) return endedSessionStatus(credential, this.credentialStoreType);
            if (attempt < ROTATED_CREDENTIAL_ATTEMPTS) continue;
            throw concurrentRotationError();
          }
          if (error instanceof CliAuthResponseError && (error.status === 401 || error.status === 403)) {
            throw sessionAuthorizationError(error, "validate");
          }
          throw error;
        }
      }
    });
  }

  async logout(): Promise<Record<string, unknown>> {
    return await this.exclusive(async () => {
      for (let attempt = 1; ; attempt += 1) {
        const raw = await this.credentialStore.get();
        if (!raw) return { authenticated: false, revoked: false, credential_store: this.credentialStoreType };
        const credential = parseRefreshEnvelope(raw);
        let value: unknown;
        try {
          value = await jsonRequest(this.fetchImpl, `${credential.console_url}/api/cli-auth/revoke`, {
            company_id: credential.company_id,
            refresh_token: credential.refresh_token,
          });
        } catch (error) {
          if (isEndedSessionError(error)) {
            if (await this.clearIfStill(raw)) {
              return {
                authenticated: false,
                revoked: false,
                already_ended: true,
                credential_store: this.credentialStoreType,
                message: "The Company OS session was already expired or revoked; removed the saved credential.",
              };
            }
            if (attempt < ROTATED_CREDENTIAL_ATTEMPTS) continue;
            throw concurrentRotationError();
          }
          if (error instanceof CliAuthResponseError && (error.status === 401 || error.status === 403)) {
            throw sessionAuthorizationError(error, "revoke");
          }
          throw error;
        }
        if (!isRecord(value) || value.revoked !== true) {
          throw new Error("Company OS did not confirm CLI session revocation");
        }
        await this.credentialStore.delete();
        return { authenticated: false, revoked: true, credential_store: this.credentialStoreType };
      }
    });
  }

  async access(options: {
    requireRemote?: boolean;
    requireLocal?: boolean;
    localHost?: () => { apiBase: string; bearerToken: string };
    /** An access token the server refused; never hand it out again from the cache. */
    rejectAccessToken?: string;
  } = {}): Promise<{ accessToken: string; apiBase: string; companyId: string; principal: string; scopes: string[] }> {
    return await this.exclusive(async () => {
      for (let attempt = 1; ; attempt += 1) {
        const raw = await this.credentialStore.get();
        if (!raw) throw new Error("Not logged in. Run `companyos login` first.");
        const credential = parseRefreshEnvelope(raw);
        const localConsole = isLoopbackHostname(new URL(credential.console_url).hostname);
        if (options.requireRemote) {
          if (localConsole) {
            throw new Error("Terminal chat requires a non-loopback Company OS endpoint. Set COMPANY_OS_CONSOLE_URL and run `company-os login` again.");
          }
        }
        if (options.requireLocal && !localConsole) {
          throw new Error("Governed terminal chat requires a loopback Company OS CLI session. Run `companyos login` against the local Company OS host.");
        }
        const localHost = localConsole && options.localHost ? options.localHost() : undefined;
        if (localHost && !isLoopbackHostname(new URL(localHost.apiBase).hostname)) {
          throw new Error("Local CLI refresh requires a loopback Company OS host");
        }
        const apiBase = localHost?.apiBase ?? `${credential.console_url}/api/cli-proxy`;
        const cached = credential.cached_access;
        if (cached && cached.api_base === apiBase && cached.token !== options.rejectAccessToken
            && Date.parse(cached.expires_at) - Date.now() >= ACCESS_REUSE_MIN_REMAINING_MS) {
          return {
            accessToken: cached.token,
            apiBase,
            companyId: credential.company_id,
            principal: credential.principal,
            scopes: credential.scopes,
          };
        }
        let tokenResponse: unknown;
        try {
          tokenResponse = await jsonRequest(
            this.fetchImpl,
            localHost ? `${localHost.apiBase}/api/company/cli-auth/refresh` : `${credential.console_url}/api/cli-auth/token`,
            localHost
              ? { company_id: credential.company_id, refresh_token: credential.refresh_token }
              : {
                  grant_type: "refresh_token",
                  company_id: credential.company_id,
                  refresh_token: credential.refresh_token,
                  client_id: "companyos-cli",
                },
            localHost ? { authorization: `Bearer ${localHost.bearerToken}` } : {},
          );
        } catch (error) {
          if (isEndedSessionError(error)) {
            if (await this.clearIfStill(raw)) {
              throw new Error("The Company OS session has expired or was revoked. Run `companyos login` to sign in again.");
            }
            if (attempt < ROTATED_CREDENTIAL_ATTEMPTS) continue;
            throw concurrentRotationError();
          }
          if (error instanceof CliAuthResponseError && (error.status === 401 || error.status === 403)) {
            throw sessionAuthorizationError(error, "refresh");
          }
          throw error;
        }
        const token = parseTokenResponse(tokenResponse);
        if (token.session_id !== credential.session_id || token.company_id !== credential.company_id) {
          throw new Error("Company OS refresh response changed the bound CLI session");
        }
        const rotated: RefreshEnvelope = {
          schema: "hsm.company_os.cli_refresh.v1",
          console_url: credential.console_url,
          session_id: token.session_id,
          company_id: token.company_id,
          company_slug: token.company_slug,
          principal: token.principal,
          scopes: token.scopes,
          refresh_token: token.refresh_token,
          refresh_expires_at: token.refresh_expires_at,
          cached_access: {
            token: token.access_token,
            expires_at: new Date(Date.now() + token.expires_in * 1000).toISOString(),
            api_base: apiBase,
          },
        };
        await this.credentialStore.set(JSON.stringify(rotated));
        return {
          accessToken: token.access_token,
          apiBase,
          companyId: token.company_id,
          principal: token.principal,
          scopes: token.scopes,
        };
      }
    });
  }

  /** The stdio MCP profile owns a separate server-issued refresh credential.
   * Its purpose is immutable on the host and survives every rotation. */
  async mcpAccess(options: Parameters<CompanyOsCliAuth["access"]>[0] = {}): ReturnType<CompanyOsCliAuth["access"]> {
    const store = this.mcpCredentialStore;
    if (!store || !options.localHost) {
      throw new Error("Company OS MCP refresh requires a local, CLI-bound host session");
    }
    const storedParent = await this.credentialStore.get();
    if (!storedParent || !isLoopbackHostname(new URL(parseRefreshEnvelope(storedParent).console_url).hostname)) {
      throw new Error("Company OS MCP refresh requires a loopback CLI session");
    }
    // Validate and, if necessary, rotate the CLI parent before minting the
    // separate MCP credential. Existing MCP credentials remain independent.
    const parent = await this.access(options);
    const parentRaw = await this.credentialStore.get();
    if (!parentRaw) throw new Error("Company OS CLI session ended during MCP setup");
    const parentCredential = parseRefreshEnvelope(parentRaw);
    const ensureMcpCredential = async () => {
      const currentRaw = await store.get();
      if (currentRaw) {
        try {
          const current = parseRefreshEnvelope(currentRaw);
          if (current.session_id === parentCredential.session_id
              && current.company_id === parentCredential.company_id
              && current.console_url === parentCredential.console_url) return;
        } catch {
          // A malformed child credential cannot be used as a CLI credential.
        }
        await store.delete();
      }
      const host = options.localHost!();
      if (!isLoopbackHostname(new URL(host.apiBase).hostname)) {
        throw new Error("Company OS MCP credential issuance requires a loopback host");
      }
      const issued = await jsonRequest(this.fetchImpl, `${host.apiBase}/api/company/cli-auth/mcp-credential`, {
        company_id: parentCredential.company_id,
        refresh_token: parentCredential.refresh_token,
      }, { authorization: `Bearer ${host.bearerToken}` });
      if (!isRecord(issued) || issued.session_id !== parentCredential.session_id
          || issued.company_id !== parentCredential.company_id) {
        throw new Error("Company OS MCP credential changed the bound CLI session");
      }
      const child: RefreshEnvelope = {
        ...parentCredential,
        refresh_token: stringField(issued, "refresh_token"),
        refresh_expires_at: stringField(issued, "refresh_expires_at"),
        cached_access: undefined,
      };
      await store.set(JSON.stringify(child));
    };
    if (store.exclusive) await store.exclusive(ensureMcpCredential);
    else await ensureMcpCredential();
    const mcpAuth = new CompanyOsCliAuth({
      credentialStore: store,
      browserAuthorization: this.browserAuthorization,
      fetchImpl: this.fetchImpl,
      wait: this.wait,
      onDeviceCode: this.onDeviceCode,
    });
    const access = await mcpAuth.access(options);
    if (access.companyId !== parent.companyId || access.principal !== parent.principal) {
      throw new Error("Company OS MCP credential changed the parent CLI identity");
    }
    return access;
  }
}
