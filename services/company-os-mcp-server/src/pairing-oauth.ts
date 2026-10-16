import { createHash, createHmac, randomBytes, randomInt, timingSafeEqual } from "node:crypto";
import { existsSync, lstatSync, mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import type { IncomingMessage, ServerResponse } from "node:http";
import { dirname } from "node:path";

/**
 * Pairing-code sign-in for a remote MCP connector that only speaks OAuth
 * (grok.com custom connectors), for hosts where the Company OS agent-app
 * sign-in is not deployed.
 *
 * The bridge is its own authorization server: a client registers itself
 * (RFC 7591), a person approves on the bridge's page by typing a short code
 * that `scripts/company-os-grok.mjs pair` mints on the Company OS machine, and
 * the client gets PKCE-bound, rotating tokens for this resource only. Every
 * token acts as the bridge's server-held principal, so a connection adds a
 * way in, never new authority. Client ids are signed, so nothing about a
 * client is stored until a person approves it.
 */
export type PairingOAuthConfig = {
  /** Public origin of this bridge; also its OAuth issuer. */
  issuer: string;
  /** This MCP endpoint's public URL (issuer + path). */
  resource: string;
  path: string;
  /** Private (0600) file holding the signing key and approved connections. */
  stateFile: string;
};

export type PairedCaller = { grantId: string; clientName: string };

type Grant = {
  id: string;
  client_id: string;
  client_name: string;
  redirect_uri: string;
  created_at: string;
  access_hash: string;
  access_expires_at: number;
  refresh_hash: string;
  refresh_expires_at: number;
  previous_refresh_hash?: string;
};

type State = { schema: typeof STATE_SCHEMA; key: string; grants: Grant[] };
type Client = { name: string; redirectUris: string[] };
type AuthorizationCode = {
  clientId: string;
  redirectUri: string;
  challenge: string;
  clientName: string;
  expiresAt: number;
};

const STATE_SCHEMA = "hsm.company_os.pairing_oauth.v1";
const CLIENT_ID_PREFIX = "pc1";
const SCOPE = "company_os:read";
const ACCESS_PREFIX = "hsmgo_";
const REFRESH_PREFIX = "hsmgr_";
const ACCESS_TTL_MS = 60 * 60_000;
const REFRESH_TTL_MS = 30 * 24 * 60 * 60_000;
const CODE_TTL_MS = 5 * 60_000;
const PAIRING_TTL_MS = 10 * 60_000;
const MAX_PAIRING_CODES = 5;
const MAX_GUESSES = 10;
const GUESS_WINDOW_MS = 10 * 60_000;
const MAX_AUTH_CODES = 100;
const MAX_GRANTS = 64;
const MAX_BODY_BYTES = 16 * 1024;
const MAX_REDIRECT_URIS = 10;
const MAX_URI_LENGTH = 2048;
const MAX_NAME_LENGTH = 100;
/** Crockford base32 without I, L, O, U: unambiguous when read aloud or retyped. */
const CODE_ALPHABET = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const LOOPBACK_HOSTS = new Set(["127.0.0.1", "localhost", "[::1]"]);
const NO_STORE = { "cache-control": "no-store", pragma: "no-cache" };

class OAuthError extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    description: string,
  ) {
    super(description);
  }
}

const sha256 = (value: string): string => createHash("sha256").update(value).digest("hex");

function sameSecret(a: string, b: string): boolean {
  const left = Buffer.from(a);
  const right = Buffer.from(b);
  return left.byteLength === right.byteLength && timingSafeEqual(left, right);
}

function escapeHtml(value: string): string {
  return value.replace(/[&<>"']/g, (char) => `&#${char.charCodeAt(0)};`);
}

/** https, or http on a loopback host (native clients); no fragment or userinfo. */
function validRedirectUri(raw: unknown): raw is string {
  if (typeof raw !== "string" || !raw || raw.length > MAX_URI_LENGTH || /\s|#/.test(raw)) return false;
  try {
    const url = new URL(raw);
    if (url.username || url.password) return false;
    return url.protocol === "https:" || (url.protocol === "http:" && LOOPBACK_HOSTS.has(url.hostname));
  } catch {
    return false;
  }
}

function normalizeCode(raw: string): string {
  return raw.toUpperCase().replace(/[^0-9A-Z]/g, "");
}

function json(res: ServerResponse, status: number, body: unknown, headers: Record<string, string> = {}): void {
  res.writeHead(status, { "content-type": "application/json", ...NO_STORE, ...headers });
  res.end(JSON.stringify(body));
}

async function readBody(req: IncomingMessage): Promise<string> {
  let size = 0;
  const chunks: Buffer[] = [];
  for await (const chunk of req) {
    size += (chunk as Buffer).byteLength;
    if (size > MAX_BODY_BYTES) throw new OAuthError(413, "invalid_request", "Request body is too large");
    chunks.push(chunk as Buffer);
  }
  return Buffer.concat(chunks).toString("utf8");
}

/** Token and revoke endpoints accept the standard form encoding, or JSON. */
async function readParams(req: IncomingMessage): Promise<URLSearchParams> {
  const text = await readBody(req);
  if ((req.headers["content-type"] ?? "").includes("application/json")) {
    let parsed: unknown;
    try {
      parsed = JSON.parse(text);
    } catch {
      throw new OAuthError(400, "invalid_request", "Body must be JSON or form encoded");
    }
    const params = new URLSearchParams();
    if (parsed && typeof parsed === "object") {
      for (const [key, value] of Object.entries(parsed)) if (typeof value === "string") params.set(key, value);
    }
    return params;
  }
  return new URLSearchParams(text);
}

export class PairingOAuthServer {
  private state: State;
  private readonly pairingCodes = new Map<string, number>();
  private readonly authorizationCodes = new Map<string, AuthorizationCode>();
  private guesses: { since: number; count: number } = { since: 0, count: 0 };

  constructor(
    private readonly config: PairingOAuthConfig,
    private readonly now: () => number = Date.now,
  ) {
    this.state = this.load();
  }

  /** The challenge a 401 from the MCP endpoint carries (RFC 9728 §5.1). */
  challenge(invalidToken: boolean): string {
    const metadata = `resource_metadata="${this.config.issuer}/.well-known/oauth-protected-resource${this.config.path}"`;
    return invalidToken ? `Bearer error="invalid_token", ${metadata}` : `Bearer ${metadata}`;
  }

  /** The approved connection an access token belongs to, if it is live. */
  authenticate(token: string): PairedCaller | undefined {
    if (!token.startsWith(ACCESS_PREFIX)) return undefined;
    const hash = sha256(token);
    const grant = this.state.grants.find((entry) => sameSecret(entry.access_hash, hash));
    if (!grant || grant.access_expires_at <= this.now()) return undefined;
    return { grantId: grant.id, clientName: grant.client_name };
  }

  /** Whether this server answers the path (so the caller can rate-limit it first). */
  handles(path: string): boolean {
    return path.startsWith("/.well-known/oauth-") || path.startsWith("/.well-known/openid-configuration") || path.startsWith("/oauth/");
  }

  /** Answer one OAuth request. `isOperator` checks the operator bearer. */
  async handle(req: IncomingMessage, res: ServerResponse, path: string, isOperator: () => boolean): Promise<void> {
    try {
      await this.route(req, res, path, isOperator);
    } catch (error) {
      if (error instanceof OAuthError) {
        json(res, error.status, { error: error.code, error_description: error.message });
      } else {
        console.error("[company-os-mcp-http] pairing sign-in request failed");
        json(res, 500, { error: "server_error" });
      }
    }
    console.error(`[company-os-mcp-http] oauth ${req.method} ${path} -> ${res.statusCode}${this.describeRequest(req, path)}`);
  }

  /** Secret-free context for the access log: what kind of client, and where it returns. */
  private describeRequest(req: IncomingMessage, path: string): string {
    if (path !== "/oauth/authorize" || req.method !== "GET") return "";
    const params = new URL(req.url ?? "/", this.config.issuer).searchParams;
    const clientId = params.get("client_id") ?? "";
    const kind = clientId.startsWith(`${CLIENT_ID_PREFIX}.`)
      ? "registered"
      : /^https?:\/\//.test(clientId)
        ? `metadata-url ${clientId.slice(0, 120)}`
        : clientId
          ? `other(${clientId.length} chars)`
          : "missing";
    let redirect = "missing";
    try {
      redirect = new URL(params.get("redirect_uri") ?? "").host;
    } catch {}
    const keys = [...new Set(params.keys())].sort().join(",");
    return ` client=${kind} redirect=${redirect} params=${keys}`;
  }

  private async route(req: IncomingMessage, res: ServerResponse, path: string, isOperator: () => boolean): Promise<void> {
    const method = req.method ?? "GET";
    if (method === "GET" && (path === "/.well-known/oauth-protected-resource" || path === `/.well-known/oauth-protected-resource${this.config.path}`)) {
      json(res, 200, this.resourceMetadata(), { "access-control-allow-origin": "*" });
      return;
    }
    if (method === "GET" && (path === "/.well-known/oauth-authorization-server" || path === "/.well-known/openid-configuration")) {
      json(res, 200, this.authorizationServerMetadata(), { "access-control-allow-origin": "*" });
      return;
    }
    if (method === "POST" && path === "/oauth/register") return this.register(req, res);
    if (path === "/oauth/authorize" && (method === "GET" || method === "POST")) return this.authorize(req, res);
    if (method === "POST" && path === "/oauth/token") return this.token(req, res);
    if (method === "POST" && path === "/oauth/revoke") return this.revoke(req, res);
    if (path === "/oauth/pairing-codes" || path === "/oauth/grants") {
      if (!isOperator()) {
        json(res, 401, { error: "invalid_token" }, { "www-authenticate": "Bearer" });
        return;
      }
      if (method === "POST" && path === "/oauth/pairing-codes") return this.mintPairingCode(res);
      if (method === "GET" && path === "/oauth/grants") return this.listGrants(res);
      if (method === "DELETE" && path === "/oauth/grants") return this.revokeAll(res);
    }
    json(res, 404, { error: "not_found" });
  }

  private resourceMetadata() {
    return {
      resource: this.config.resource,
      authorization_servers: [this.config.issuer],
      scopes_supported: [SCOPE],
      bearer_methods_supported: ["header"],
      resource_name: "Company OS (read-only)",
    };
  }

  private authorizationServerMetadata() {
    const issuer = this.config.issuer;
    return {
      issuer,
      authorization_endpoint: `${issuer}/oauth/authorize`,
      token_endpoint: `${issuer}/oauth/token`,
      registration_endpoint: `${issuer}/oauth/register`,
      revocation_endpoint: `${issuer}/oauth/revoke`,
      response_types_supported: ["code"],
      grant_types_supported: ["authorization_code", "refresh_token"],
      code_challenge_methods_supported: ["S256"],
      token_endpoint_auth_methods_supported: ["none"],
      revocation_endpoint_auth_methods_supported: ["none"],
      authorization_response_iss_parameter_supported: true,
      scopes_supported: [SCOPE],
    };
  }

  // ── Dynamic client registration (RFC 7591) ─────────────────────────────────

  private signClient(payload: string): string {
    return createHmac("sha256", Buffer.from(this.state.key, "base64"))
      .update(`${STATE_SCHEMA}\nclient\n${payload}`)
      .digest()
      .subarray(0, 16)
      .toString("base64url");
  }

  private async register(req: IncomingMessage, res: ServerResponse): Promise<void> {
    let body: Record<string, unknown>;
    try {
      body = JSON.parse(await readBody(req)) as Record<string, unknown>;
    } catch {
      throw new OAuthError(400, "invalid_client_metadata", "Registration must be a JSON object");
    }
    const redirectUris = body.redirect_uris;
    if (!Array.isArray(redirectUris) || redirectUris.length < 1 || redirectUris.length > MAX_REDIRECT_URIS) {
      throw new OAuthError(400, "invalid_redirect_uri", "Register 1 to 10 redirect URIs");
    }
    if (!redirectUris.every(validRedirectUri)) {
      throw new OAuthError(400, "invalid_redirect_uri", "Redirect URIs must be https, or http on a loopback host");
    }
    const rawName = typeof body.client_name === "string" ? body.client_name.trim() : "";
    const name =
      rawName && rawName.length <= MAX_NAME_LENGTH && !/\p{Cc}/u.test(rawName) ? rawName : new URL(redirectUris[0]).host;
    // A public PKCE client: whatever authentication method was asked for, the
    // server registers `none` (RFC 7591 §3.2.1 lets it replace values).
    const payload = Buffer.from(JSON.stringify({ n: name, r: redirectUris })).toString("base64url");
    const clientId = `${CLIENT_ID_PREFIX}.${payload}.${this.signClient(payload)}`;
    console.error(`[company-os-mcp-http] pairing sign-in: registered client for ${new URL(redirectUris[0]).host}`);
    json(res, 201, {
      client_id: clientId,
      client_id_issued_at: Math.floor(this.now() / 1000),
      client_name: name,
      redirect_uris: redirectUris,
      grant_types: ["authorization_code", "refresh_token"],
      response_types: ["code"],
      token_endpoint_auth_method: "none",
      scope: SCOPE,
    });
  }

  private client(clientId: string): Client | undefined {
    const [prefix, payload, signature, extra] = clientId.split(".");
    if (prefix !== CLIENT_ID_PREFIX || !payload || !signature || extra !== undefined) return undefined;
    if (!sameSecret(signature, this.signClient(payload))) return undefined;
    try {
      const decoded = JSON.parse(Buffer.from(payload, "base64url").toString("utf8")) as { n?: unknown; r?: unknown };
      if (typeof decoded.n !== "string" || !Array.isArray(decoded.r) || !decoded.r.every(validRedirectUri)) return undefined;
      return { name: decoded.n, redirectUris: decoded.r };
    } catch {
      return undefined;
    }
  }

  // ── Authorization: the pairing page ────────────────────────────────────────

  private acceptsResource(resource: string | null): boolean {
    if (resource === null) return true;
    return [this.config.resource, this.config.issuer, `${this.config.issuer}/`].includes(resource);
  }

  private async authorize(req: IncomingMessage, res: ServerResponse): Promise<void> {
    const params =
      req.method === "POST"
        ? new URLSearchParams(await readBody(req))
        : new URL(req.url ?? "/", this.config.issuer).searchParams;
    const clientId = params.get("client_id") ?? "";
    const redirectUri = params.get("redirect_uri") ?? "";
    const client = this.client(clientId);
    // Nothing is sent to a redirect URI until it is known to be the client's own.
    if (!client) return this.page(res, 400, "This sign-in link is not valid", "The agent's registration could not be verified. Start connecting again from the agent.");
    if (!client.redirectUris.includes(redirectUri)) {
      return this.page(res, 400, "This sign-in link is not valid", "The agent asked to return somewhere it did not register.");
    }
    const state = params.get("state") ?? undefined;
    const fail = (error: string, description: string) => this.redirect(res, redirectUri, { error, error_description: description, state });
    if (params.get("response_type") !== "code") return fail("unsupported_response_type", "response_type must be code");
    const challenge = params.get("code_challenge") ?? "";
    if (params.get("code_challenge_method") !== "S256" || !/^[A-Za-z0-9_-]{43}$/.test(challenge)) {
      return fail("invalid_request", "PKCE with code_challenge_method S256 is required");
    }
    if (!this.acceptsResource(params.get("resource"))) return fail("invalid_target", "resource must name this MCP server");

    if (req.method === "GET") return this.consentPage(res, client, params);
    if (params.get("decision") === "deny") return fail("access_denied", "The person declined");
    if (!this.consumePairingCode(params.get("pairing_code") ?? "")) {
      return this.consentPage(res, client, params, "That code didn't work. Codes are single use and last 10 minutes; get a new one on your Mac.");
    }
    const code = randomBytes(32).toString("base64url");
    this.pruneCodes();
    if (this.authorizationCodes.size >= MAX_AUTH_CODES) throw new OAuthError(503, "temporarily_unavailable", "Too many pending sign-ins");
    this.authorizationCodes.set(sha256(code), {
      clientId,
      redirectUri,
      challenge,
      clientName: client.name,
      expiresAt: this.now() + CODE_TTL_MS,
    });
    console.error(`[company-os-mcp-http] pairing sign-in: approved ${client.name} (${new URL(redirectUri).host})`);
    this.redirect(res, redirectUri, { code, state });
  }

  private redirect(res: ServerResponse, redirectUri: string, fields: Record<string, string | undefined>): void {
    const url = new URL(redirectUri);
    for (const [key, value] of Object.entries(fields)) if (value) url.searchParams.set(key, value);
    url.searchParams.set("iss", this.config.issuer);
    res.writeHead(303, { location: url.toString(), ...NO_STORE, "referrer-policy": "no-referrer" });
    res.end();
  }

  private page(res: ServerResponse, status: number, title: string, body: string, form = ""): void {
    res.writeHead(status, {
      "content-type": "text/html; charset=utf-8",
      ...NO_STORE,
      "x-frame-options": "DENY",
      "referrer-policy": "no-referrer",
      // No form-action: Chrome applies it to the whole post-approval redirect
      // chain, and native clients (Cursor) hop from their https callback to an
      // app scheme. The page only ever redirects to a registered URI.
      "content-security-policy": "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'",
    });
    res.end(`<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>${escapeHtml(title)}</title><style>
body{font:16px/1.5 system-ui,sans-serif;margin:0;background:#f6f6f4;color:#1c1c1a}
main{max-width:26rem;margin:10vh auto;padding:1.5rem;background:#fff;border:1px solid #ddd;border-radius:12px}
h1{font-size:1.2rem;margin:0 0 .75rem}dl{margin:1rem 0}dt{font-size:.8rem;color:#666}dd{margin:0 0 .5rem;font-weight:600}
input{font:600 1.4rem ui-monospace,monospace;letter-spacing:.15em;width:100%;box-sizing:border-box;padding:.5rem;margin:.25rem 0 1rem;text-transform:uppercase}
button{font:inherit;padding:.6rem 1rem;border-radius:8px;border:1px solid #1c1c1a;background:#1c1c1a;color:#fff;margin-right:.5rem;cursor:pointer}
button.secondary{background:#fff;color:#1c1c1a}.error{color:#a3271f}code{background:#eee;padding:.1rem .3rem;border-radius:4px}
@media (prefers-color-scheme:dark){body{background:#151514;color:#eee}main{background:#1f1f1d;border-color:#333}dt{color:#aaa}code{background:#333}button.secondary{background:#1f1f1d;color:#eee;border-color:#eee}button{background:#eee;color:#151514}}
</style></head><body><main><h1>${escapeHtml(title)}</h1>${body.startsWith("<") ? body : `<p>${escapeHtml(body)}</p>`}${form}</main></body></html>`);
  }

  private consentPage(res: ServerResponse, client: Client, params: URLSearchParams, error?: string): void {
    const redirectUri = params.get("redirect_uri") ?? "";
    const redirect = new URL(redirectUri);
    const hidden = [...params.entries()]
      .filter(([key]) => key !== "pairing_code" && key !== "decision")
      .map(([key, value]) => `<input type="hidden" name="${escapeHtml(key)}" value="${escapeHtml(value)}">`)
      .join("");
    const body = `<p>Enter the pairing code to let this agent read your company in Company OS.</p>
<dl><dt>Agent (its own name)</dt><dd>${escapeHtml(client.name)}</dd>
<dt>Returns to</dt><dd>${escapeHtml(redirect.host)}</dd>
<dt>Access</dt><dd>Read only, as <code>grok-remote</code></dd></dl>
<p>Get a code on the Mac running Company OS:<br><code>node scripts/company-os-grok.mjs pair</code></p>
${error ? `<p class="error" role="alert">${escapeHtml(error)}</p>` : ""}`;
    const form = `<form method="post" action="/oauth/authorize">${hidden}
<label for="pairing_code">Pairing code</label>
<input id="pairing_code" name="pairing_code" autocomplete="one-time-code" autocapitalize="characters" spellcheck="false" required placeholder="XXXX-XXXX">
<button type="submit">Connect</button><button class="secondary" type="submit" name="decision" value="deny" formnovalidate>Cancel</button></form>`;
    this.page(res, error ? 400 : 200, `Connect ${client.name} to Company OS?`, body, form);
  }

  // ── Pairing codes ──────────────────────────────────────────────────────────

  private mintPairingCode(res: ServerResponse): void {
    const now = this.now();
    for (const [hash, expiresAt] of this.pairingCodes) if (expiresAt <= now) this.pairingCodes.delete(hash);
    if (this.pairingCodes.size >= MAX_PAIRING_CODES) {
      const oldest = this.pairingCodes.keys().next().value;
      if (oldest !== undefined) this.pairingCodes.delete(oldest);
    }
    const raw = Array.from({ length: 8 }, () => CODE_ALPHABET[randomInt(CODE_ALPHABET.length)]).join("");
    const expiresAt = now + PAIRING_TTL_MS;
    this.pairingCodes.set(sha256(raw), expiresAt);
    json(res, 201, { code: `${raw.slice(0, 4)}-${raw.slice(4)}`, expires_at: new Date(expiresAt).toISOString() });
  }

  /** Single use. Ten wrong guesses in ten minutes void every outstanding code. */
  private consumePairingCode(presented: string): boolean {
    const now = this.now();
    const hash = sha256(normalizeCode(presented));
    const expiresAt = this.pairingCodes.get(hash);
    if (expiresAt !== undefined && expiresAt > now) {
      this.pairingCodes.delete(hash);
      return true;
    }
    if (now - this.guesses.since > GUESS_WINDOW_MS) this.guesses = { since: now, count: 0 };
    this.guesses.count += 1;
    if (this.guesses.count >= MAX_GUESSES) {
      this.pairingCodes.clear();
      console.error("[company-os-mcp-http] pairing sign-in: too many wrong codes; outstanding codes voided");
    }
    return false;
  }

  // ── Token endpoint ─────────────────────────────────────────────────────────

  private pruneCodes(): void {
    const now = this.now();
    for (const [hash, code] of this.authorizationCodes) if (code.expiresAt <= now) this.authorizationCodes.delete(hash);
  }

  private async token(req: IncomingMessage, res: ServerResponse): Promise<void> {
    const params = await readParams(req);
    const grantType = params.get("grant_type");
    const clientId = params.get("client_id") ?? "";
    if (grantType === "authorization_code") return this.exchangeCode(res, params, clientId);
    if (grantType === "refresh_token") return this.refresh(res, params, clientId);
    throw new OAuthError(400, "unsupported_grant_type", "grant_type must be authorization_code or refresh_token");
  }

  private exchangeCode(res: ServerResponse, params: URLSearchParams, clientId: string): void {
    this.pruneCodes();
    const hash = sha256(params.get("code") ?? "");
    const pending = this.authorizationCodes.get(hash);
    // OAuth 2.1 §4.1.3: one attempt per code, whatever the outcome.
    this.authorizationCodes.delete(hash);
    const verifier = params.get("code_verifier") ?? "";
    if (
      !pending ||
      pending.clientId !== clientId ||
      pending.redirectUri !== params.get("redirect_uri") ||
      !/^[A-Za-z0-9._~-]{43,128}$/.test(verifier) ||
      createHash("sha256").update(verifier).digest("base64url") !== pending.challenge
    ) {
      throw new OAuthError(400, "invalid_grant", "The authorization code is invalid or expired");
    }
    if (!this.acceptsResource(params.get("resource"))) throw new OAuthError(400, "invalid_target", "resource must name this MCP server");
    const grant: Grant = {
      id: randomBytes(9).toString("base64url"),
      client_id: clientId,
      client_name: pending.clientName,
      redirect_uri: pending.redirectUri,
      created_at: new Date(this.now()).toISOString(),
      access_hash: "",
      access_expires_at: 0,
      refresh_hash: "",
      refresh_expires_at: 0,
    };
    this.state.grants.push(grant);
    this.issue(res, grant);
  }

  private refresh(res: ServerResponse, params: URLSearchParams, clientId: string): void {
    const hash = sha256(params.get("refresh_token") ?? "");
    const replayed = this.state.grants.find((entry) => entry.previous_refresh_hash && sameSecret(entry.previous_refresh_hash, hash));
    if (replayed) {
      // A rotated-away refresh token came back: it leaked. End the connection.
      this.state.grants = this.state.grants.filter((entry) => entry !== replayed);
      this.save();
      console.error(`[company-os-mcp-http] pairing sign-in: refresh token replayed; connection ${replayed.id} revoked`);
      throw new OAuthError(400, "invalid_grant", "The refresh token is invalid");
    }
    const grant = this.state.grants.find((entry) => sameSecret(entry.refresh_hash, hash));
    if (!grant || grant.client_id !== clientId || grant.refresh_expires_at <= this.now()) {
      throw new OAuthError(400, "invalid_grant", "The refresh token is invalid or expired");
    }
    if (!this.acceptsResource(params.get("resource"))) throw new OAuthError(400, "invalid_target", "resource must name this MCP server");
    grant.previous_refresh_hash = grant.refresh_hash;
    this.issue(res, grant);
  }

  private issue(res: ServerResponse, grant: Grant): void {
    const accessToken = `${ACCESS_PREFIX}${randomBytes(32).toString("base64url")}`;
    const refreshToken = `${REFRESH_PREFIX}${randomBytes(32).toString("base64url")}`;
    const now = this.now();
    grant.access_hash = sha256(accessToken);
    grant.access_expires_at = now + ACCESS_TTL_MS;
    grant.refresh_hash = sha256(refreshToken);
    grant.refresh_expires_at = now + REFRESH_TTL_MS;
    this.save();
    json(res, 200, {
      access_token: accessToken,
      token_type: "Bearer",
      expires_in: ACCESS_TTL_MS / 1000,
      refresh_token: refreshToken,
      scope: SCOPE,
    });
  }

  /** RFC 7009: answer 200 whether or not the token was known. */
  private async revoke(req: IncomingMessage, res: ServerResponse): Promise<void> {
    const params = await readParams(req);
    const hash = sha256(params.get("token") ?? "");
    const before = this.state.grants.length;
    this.state.grants = this.state.grants.filter(
      (entry) => !sameSecret(entry.refresh_hash, hash) && !sameSecret(entry.access_hash, hash),
    );
    if (this.state.grants.length !== before) this.save();
    json(res, 200, {});
  }

  private listGrants(res: ServerResponse): void {
    json(res, 200, {
      grants: this.state.grants.map((grant) => ({
        id: grant.id,
        client_name: grant.client_name,
        redirect_host: new URL(grant.redirect_uri).host,
        created_at: grant.created_at,
        expires_at: new Date(grant.refresh_expires_at).toISOString(),
      })),
    });
  }

  private revokeAll(res: ServerResponse): void {
    const revoked = this.state.grants.length;
    this.state.grants = [];
    this.pairingCodes.clear();
    this.authorizationCodes.clear();
    this.save();
    json(res, 200, { revoked });
  }

  // ── Private state file ─────────────────────────────────────────────────────

  private load(): State {
    const path = this.config.stateFile;
    if (!existsSync(path)) {
      const fresh: State = { schema: STATE_SCHEMA, key: randomBytes(32).toString("base64"), grants: [] };
      this.state = fresh;
      this.save();
      return fresh;
    }
    const stat = lstatSync(path);
    if (!stat.isFile() || stat.isSymbolicLink() || (stat.mode & 0o077) !== 0) {
      throw new Error(`pairing sign-in state must be a private (0600) regular file: ${path}`);
    }
    const parsed = JSON.parse(readFileSync(path, "utf8")) as State;
    if (parsed.schema !== STATE_SCHEMA || typeof parsed.key !== "string" || !Array.isArray(parsed.grants)) {
      throw new Error(`pairing sign-in state has an unsupported shape: ${path}`);
    }
    return parsed;
  }

  private save(): void {
    const now = this.now();
    this.state.grants = this.state.grants.filter((grant) => grant.refresh_expires_at > now).slice(-MAX_GRANTS);
    const path = this.config.stateFile;
    mkdirSync(dirname(path), { recursive: true, mode: 0o700 });
    const temporary = `${path}.${process.pid}.${randomBytes(4).toString("hex")}.tmp`;
    writeFileSync(temporary, `${JSON.stringify(this.state, null, 2)}\n`, { mode: 0o600, flag: "wx" });
    renameSync(temporary, path);
  }
}
