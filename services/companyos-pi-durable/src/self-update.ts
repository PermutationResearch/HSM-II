// "Can hack itself", safely. The agent may propose a new version of its own
// prompt addendum and extension code. A proposal is an immutable, digested
// artifact. It becomes active only after Company OS reports a human-approved,
// one-shot grant for exactly that artifact; extension code then runs only in a
// Worker Loader isolate with no bindings and no network. Any previously
// approved version can be restored, and a version that fails to load is
// rolled back automatically. There is no path that activates unreviewed code.
import { type Authorization, type CompanyOsPlane, sha256Digest } from "./company-os.ts";

export const SELF_UPDATE_TOOL = "pi_durable_self_update";
export const EXTENSION_TOOL_PREFIX = "ext_";
const MAX_PROMPT_CHARS = 8_000;
const MAX_SOURCE_BYTES = 64 * 1024;
const MAX_TOOLS = 16;
const TOOL_NAME = /^ext_[a-z0-9_]{1,48}$/;
const CALL_TIMEOUT_MS = 10_000;
const MAX_RESULT_CHARS = 30_000;
const COMPATIBILITY_DATE = "2026-10-01";

export type VersionStatus = "staged" | "pending_approval" | "active" | "superseded" | "rejected" | "rolled_back" | "faulted";

export type ExtensionTool = {
  readonly name: string;
  readonly description: string;
  readonly parameters: Record<string, unknown>;
};

export type VersionRecord = {
  readonly version: number;
  readonly prompt: string;
  readonly extensionSource: string | null;
  readonly rationale: string;
  readonly digest: string;
  readonly manifest: readonly ExtensionTool[];
  readonly status: VersionStatus;
  readonly approvalRequestId: string | null;
  readonly reason: string | null;
  readonly createdAt: string;
  readonly activatedAt: string | null;
};

export class SelfUpdateError extends Error {
  constructor(
    message: string,
    readonly status = 400,
  ) {
    super(message);
  }
}

const SCHEMA = `
CREATE TABLE IF NOT EXISTS self_update_versions (
  version INTEGER PRIMARY KEY,
  prompt TEXT NOT NULL,
  extension_source TEXT,
  rationale TEXT NOT NULL,
  digest TEXT NOT NULL,
  manifest TEXT NOT NULL,
  status TEXT NOT NULL CHECK (status IN ('staged','pending_approval','active','superseded','rejected','rolled_back','faulted')),
  approval_request_id TEXT,
  reason TEXT,
  created_at TEXT NOT NULL,
  activated_at TEXT
);
CREATE UNIQUE INDEX IF NOT EXISTS self_update_one_active ON self_update_versions (status) WHERE status = 'active';
CREATE TRIGGER IF NOT EXISTS self_update_artifact_immutable BEFORE UPDATE ON self_update_versions
WHEN OLD.prompt IS NOT NEW.prompt OR OLD.extension_source IS NOT NEW.extension_source
  OR OLD.digest IS NOT NEW.digest OR OLD.manifest IS NOT NEW.manifest OR OLD.version IS NOT NEW.version
BEGIN SELECT RAISE(ABORT, 'self-update artifacts are immutable'); END;
CREATE TRIGGER IF NOT EXISTS self_update_no_delete BEFORE DELETE ON self_update_versions
BEGIN SELECT RAISE(ABORT, 'self-update artifacts are retained'); END;
CREATE TABLE IF NOT EXISTS self_update_events (
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  version INTEGER NOT NULL,
  event TEXT NOT NULL,
  detail TEXT NOT NULL,
  at TEXT NOT NULL
);
CREATE TRIGGER IF NOT EXISTS self_update_events_no_update BEFORE UPDATE ON self_update_events
BEGIN SELECT RAISE(ABORT, 'self-update events are append-only'); END;
CREATE TRIGGER IF NOT EXISTS self_update_events_no_delete BEFORE DELETE ON self_update_events
BEGIN SELECT RAISE(ABORT, 'self-update events are append-only'); END;
`;

/** Main module of every extension isolate; the agent's code is `extension.js`. */
const WRAPPER = `import * as extension from "./extension.js";
export default {
  async fetch(request) {
    const url = new URL(request.url);
    if (request.method === "GET" && url.pathname === "/manifest") {
      return Response.json({ tools: extension.tools });
    }
    if (request.method === "POST" && url.pathname === "/call") {
      const { name, input } = await request.json();
      try {
        const out = await extension.call(name, input);
        return Response.json({ content: typeof out === "string" ? out : JSON.stringify(out) });
      } catch (error) {
        return Response.json({ content: String((error && error.message) || error), isError: true });
      }
    }
    return new Response("not found", { status: 404 });
  },
};
`;

type Row = {
  version: number;
  prompt: string;
  extension_source: string | null;
  rationale: string;
  digest: string;
  manifest: string;
  status: VersionStatus;
  approval_request_id: string | null;
  reason: string | null;
  created_at: string;
  activated_at: string | null;
};

function toRecord(row: Row): VersionRecord {
  return {
    version: Number(row.version),
    prompt: row.prompt,
    extensionSource: row.extension_source,
    rationale: row.rationale,
    digest: row.digest,
    manifest: JSON.parse(row.manifest) as ExtensionTool[],
    status: row.status,
    approvalRequestId: row.approval_request_id,
    reason: row.reason,
    createdAt: row.created_at,
    activatedAt: row.activated_at,
  };
}

function withTimeout<T>(promise: Promise<T>, ms: number, what: string): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  return Promise.race([
    promise,
    new Promise<never>((_, reject) => {
      timer = setTimeout(() => reject(new Error(`${what} timed out after ${ms} ms`)), ms);
    }),
  ]).finally(() => clearTimeout(timer));
}

function validateManifest(value: unknown): ExtensionTool[] {
  const tools = (value as { tools?: unknown } | null)?.tools;
  if (!Array.isArray(tools) || tools.length === 0 || tools.length > MAX_TOOLS) {
    throw new SelfUpdateError(`extension must export 1 to ${MAX_TOOLS} tools`);
  }
  const names = new Set<string>();
  return tools.map((tool: unknown) => {
    const candidate = tool as Partial<ExtensionTool> | null;
    if (!candidate || typeof candidate.name !== "string" || !TOOL_NAME.test(candidate.name)) {
      throw new SelfUpdateError("extension tool names must match ^ext_[a-z0-9_]{1,48}$");
    }
    if (names.has(candidate.name)) throw new SelfUpdateError(`duplicate extension tool ${candidate.name}`);
    names.add(candidate.name);
    if (typeof candidate.description !== "string" || candidate.description.length === 0 || candidate.description.length > 1000) {
      throw new SelfUpdateError(`extension tool ${candidate.name} needs a description of at most 1000 characters`);
    }
    const parameters = candidate.parameters as Record<string, unknown> | undefined;
    if (!parameters || typeof parameters !== "object" || parameters.type !== "object") {
      throw new SelfUpdateError(`extension tool ${candidate.name} parameters must be a JSON schema of type object`);
    }
    return { name: candidate.name, description: candidate.description, parameters };
  });
}

export class SelfUpdates {
  constructor(
    private readonly sql: SqlStorage,
    private readonly transaction: <T>(fn: () => T) => T,
    private readonly loader: WorkerLoader | undefined,
    private readonly companyOs: CompanyOsPlane,
    private readonly agentName: () => string,
  ) {
    this.sql.exec(SCHEMA);
    if (this.sql.exec("SELECT 1 FROM self_update_versions WHERE version = 0").toArray().length === 0) {
      const at = new Date().toISOString();
      this.sql.exec(
        `INSERT INTO self_update_versions (version, prompt, extension_source, rationale, digest, manifest, status, created_at, activated_at)
         VALUES (0, '', NULL, 'baseline', 'baseline', '[]', 'active', ?, ?)`,
        at,
        at,
      );
      this.event(0, "baseline", {});
    }
  }

  private event(version: number, event: string, detail: Record<string, unknown>): void {
    this.sql.exec(
      "INSERT INTO self_update_events (version, event, detail, at) VALUES (?, ?, ?, ?)",
      version,
      event,
      JSON.stringify(detail),
      new Date().toISOString(),
    );
  }

  get(version: number): VersionRecord | undefined {
    const row = this.sql.exec<Row>("SELECT * FROM self_update_versions WHERE version = ?", version).toArray()[0];
    return row ? toRecord(row) : undefined;
  }

  active(): VersionRecord {
    const row = this.sql.exec<Row>("SELECT * FROM self_update_versions WHERE status = 'active'").toArray()[0];
    if (!row) throw new Error("no active self-update version");
    return toRecord(row);
  }

  list(): Omit<VersionRecord, "extensionSource">[] {
    return this.sql
      .exec<Row>("SELECT * FROM self_update_versions ORDER BY version")
      .toArray()
      .map((row) => {
        const { extensionSource: _source, ...rest } = toRecord(row);
        return rest;
      });
  }

  events(): { seq: number; version: number; event: string; detail: unknown; at: string }[] {
    return this.sql
      .exec<{ seq: number; version: number; event: string; detail: string; at: string }>("SELECT * FROM self_update_events ORDER BY seq")
      .toArray()
      .map((row) => ({ ...row, seq: Number(row.seq), version: Number(row.version), detail: JSON.parse(row.detail) }));
  }

  private target(version: number): string {
    return `/pi-durable/${this.agentName()}/versions/${version}`;
  }

  private intent(record: VersionRecord) {
    return {
      kind: "file_write" as const,
      tool_name: SELF_UPDATE_TOOL,
      targets: [this.target(record.version)],
      command: `activate ${record.digest}`,
      risk_score: 0.9,
    };
  }

  private requireLoader(): WorkerLoader {
    if (!this.loader) throw new SelfUpdateError("this deployment has no Worker Loader binding (LOADER); extension code cannot run", 503);
    return this.loader;
  }

  /** Load the extension of a version in its own isolate: no env, no network. */
  private isolate(record: Pick<VersionRecord, "digest" | "extensionSource">): Fetcher {
    const source = record.extensionSource;
    if (source === null) throw new SelfUpdateError("version has no extension code");
    const stub = this.requireLoader().get(`pi-ext-${record.digest.replace(/^sha256:/, "")}`, async () => ({
      compatibilityDate: COMPATIBILITY_DATE,
      mainModule: "main.js",
      modules: { "main.js": WRAPPER, "extension.js": source },
      env: {},
      globalOutbound: null,
    }));
    return stub.getEntrypoint();
  }

  private async manifestOf(record: Pick<VersionRecord, "digest" | "extensionSource">): Promise<ExtensionTool[]> {
    const response = await withTimeout(this.isolate(record).fetch("https://extension.invalid/manifest"), CALL_TIMEOUT_MS, "extension manifest");
    if (!response.ok) throw new SelfUpdateError(`extension manifest failed with HTTP ${response.status}`);
    return validateManifest(await response.json());
  }

  /**
   * Stage a proposal and ask Company OS for a human approval. Returns the
   * version record after the request.
   */
  async propose(input: { prompt?: unknown; extension_source?: unknown; rationale?: unknown }): Promise<VersionRecord> {
    const current = this.active();
    const prompt = input.prompt === undefined ? current.prompt : input.prompt;
    const extensionSource = input.extension_source === undefined ? current.extensionSource : input.extension_source;
    if (typeof prompt !== "string" || prompt.length > MAX_PROMPT_CHARS) {
      throw new SelfUpdateError(`prompt must be a string of at most ${MAX_PROMPT_CHARS} characters`);
    }
    if (extensionSource !== null && (typeof extensionSource !== "string" || new TextEncoder().encode(extensionSource).length > MAX_SOURCE_BYTES)) {
      throw new SelfUpdateError(`extension_source must be an ES module of at most ${MAX_SOURCE_BYTES} bytes, or null`);
    }
    if (typeof input.rationale !== "string" || input.rationale.trim().length === 0 || input.rationale.length > 2000) {
      throw new SelfUpdateError("rationale is required (at most 2000 characters)");
    }
    const digest = await sha256Digest({ prompt, extension_source: extensionSource });
    if (digest === current.digest || (current.version === 0 && prompt === "" && extensionSource === null)) {
      throw new SelfUpdateError("the proposal is identical to the active version");
    }
    let manifest: ExtensionTool[] = [];
    if (extensionSource !== null) {
      try {
        manifest = await this.manifestOf({ digest, extensionSource });
      } catch (error) {
        if (error instanceof SelfUpdateError) throw error;
        throw new SelfUpdateError(`extension failed to load in its sandbox: ${error instanceof Error ? error.message : String(error)}`);
      }
    }
    const version = Number(this.sql.exec<{ v: number }>("SELECT MAX(version) + 1 AS v FROM self_update_versions").one().v);
    this.sql.exec(
      `INSERT INTO self_update_versions (version, prompt, extension_source, rationale, digest, manifest, status, created_at)
       VALUES (?, ?, ?, ?, ?, ?, 'staged', ?)`,
      version,
      prompt,
      extensionSource,
      input.rationale,
      digest,
      JSON.stringify(manifest),
      new Date().toISOString(),
    );
    this.event(version, "staged", { digest, tools: manifest.map((tool) => tool.name), from_version: current.version });
    return this.requestApproval(version);
  }

  /** Ask (or ask again) whether a human approved this exact artifact; activate when so. */
  async requestApproval(version: number): Promise<VersionRecord> {
    const record = this.get(version);
    if (!record) throw new SelfUpdateError(`no version ${version}`, 404);
    if (record.status !== "staged" && record.status !== "pending_approval") {
      throw new SelfUpdateError(`version ${version} is ${record.status}`, 409);
    }
    const authorization = await this.companyOs.authorize(this.intent(record));
    return this.apply(record, authorization);
  }

  private async apply(record: VersionRecord, authorization: Authorization): Promise<VersionRecord> {
    const version = record.version;
    if (authorization.decision === "require_approval") {
      this.sql.exec(
        "UPDATE self_update_versions SET status = 'pending_approval', approval_request_id = ?, reason = ? WHERE version = ?",
        authorization.approvalRequestId,
        authorization.reason ?? null,
        version,
      );
      this.event(version, "approval_requested", {
        approval_request_id: authorization.approvalRequestId,
        receipt_event_id: authorization.receiptEventId ?? null,
        decide_path: authorization.decidePath ?? null,
      });
      return this.get(version)!;
    }
    if (authorization.decision === "deny") {
      this.sql.exec("UPDATE self_update_versions SET status = 'rejected', reason = ? WHERE version = ?", authorization.reason, version);
      this.event(version, "rejected", { reason: authorization.reason, receipt_event_id: authorization.receiptEventId ?? null });
      return this.get(version)!;
    }
    // "allow" counts only when it consumed a human approval of this artifact.
    if (!authorization.oneShot || !authorization.approvalRequestId) {
      const reason = "Company OS allowed the self-update without a human approval; self-modification requires one";
      await this.companyOs.settle(authorization, "error", { refused: reason });
      this.sql.exec("UPDATE self_update_versions SET status = 'rejected', reason = ? WHERE version = ?", reason, version);
      this.event(version, "refused_unapproved_allow", { receipt_event_id: authorization.receiptEventId ?? null });
      return this.get(version)!;
    }
    const previous = this.active();
    const at = new Date().toISOString();
    this.transaction(() => {
      this.sql.exec("UPDATE self_update_versions SET status = 'superseded' WHERE version = ?", previous.version);
      this.sql.exec(
        "UPDATE self_update_versions SET status = 'active', activated_at = ?, approval_request_id = ?, reason = NULL WHERE version = ?",
        at,
        authorization.approvalRequestId,
        version,
      );
      this.event(version, "activated", {
        approval_request_id: authorization.approvalRequestId,
        receipt_event_id: authorization.receiptEventId ?? null,
        previous_version: previous.version,
      });
    });
    await this.companyOs.settle(authorization, "success", { activated_version: version, digest: record.digest });
    return this.get(version)!;
  }

  /** Restore a version that a human approved before (or the baseline). */
  rollback(toVersion: number, reason: string): VersionRecord {
    const target = this.get(toVersion);
    if (!target) throw new SelfUpdateError(`no version ${toVersion}`, 404);
    if (target.status === "active") throw new SelfUpdateError(`version ${toVersion} is already active`, 409);
    if (target.activatedAt === null || target.status === "faulted") {
      throw new SelfUpdateError(`version ${toVersion} was never approved and activated; only previously active versions can be restored`, 409);
    }
    const current = this.active();
    this.transaction(() => {
      this.sql.exec("UPDATE self_update_versions SET status = 'rolled_back', reason = ? WHERE version = ?", reason, current.version);
      this.sql.exec("UPDATE self_update_versions SET status = 'active', activated_at = ? WHERE version = ?", new Date().toISOString(), toVersion);
      this.event(toVersion, "rolled_back_to", { from_version: current.version, reason });
    });
    return this.get(toVersion)!;
  }

  /** The active version failed to load: mark it faulted and restore the last good one. */
  private autoRollback(error: unknown): VersionRecord {
    const current = this.active();
    const fallback = this.sql
      .exec<Row>(
        `SELECT * FROM self_update_versions WHERE status IN ('superseded','rolled_back') AND activated_at IS NOT NULL
         ORDER BY activated_at DESC, version DESC LIMIT 1`,
      )
      .toArray()[0];
    const target = fallback ? Number(fallback.version) : 0;
    const reason = `extension failed to load: ${error instanceof Error ? error.message : String(error)}`;
    this.transaction(() => {
      this.sql.exec("UPDATE self_update_versions SET status = 'faulted', reason = ? WHERE version = ?", reason, current.version);
      this.sql.exec("UPDATE self_update_versions SET status = 'active', activated_at = ? WHERE version = ?", new Date().toISOString(), target);
      this.event(target, "auto_rollback", { from_version: current.version, reason });
    });
    return this.get(target)!;
  }

  /** The active version, checked: if its extension no longer loads, roll back first. */
  async activeChecked(): Promise<VersionRecord> {
    for (;;) {
      const current = this.active();
      if (current.extensionSource === null) return current;
      try {
        const manifest = await this.manifestOf(current);
        if (JSON.stringify(manifest) !== JSON.stringify(current.manifest)) throw new Error("extension manifest changed since approval");
        return current;
      } catch (error) {
        this.autoRollback(error);
      }
    }
  }

  /** Run one extension tool of the active version in its sandbox. */
  async call(name: string, input: unknown): Promise<{ content: string; isError: boolean }> {
    const current = this.active();
    if (!current.manifest.some((tool) => tool.name === name)) {
      return { content: `No active extension tool ${name}.`, isError: true };
    }
    const response = await withTimeout(
      this.isolate(current).fetch("https://extension.invalid/call", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ name, input }),
      }),
      CALL_TIMEOUT_MS,
      `extension tool ${name}`,
    );
    const body = (await response.json()) as { content?: unknown; isError?: unknown };
    const content = typeof body.content === "string" ? body.content : JSON.stringify(body.content ?? null);
    return { content: content.slice(0, MAX_RESULT_CHARS), isError: body.isError === true };
  }
}
