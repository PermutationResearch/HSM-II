import { readFile, readdir, stat } from "node:fs/promises";
import path from "node:path";

/**
 * Read-only Company OS data bridge.
 *
 * The injected renderer code never holds a credential. Instead the sidecar installs a CDP
 * binding; the page calls it with a query name, and the sidecar decides whether to answer.
 * Every answerable query is enumerated here as a fixed path template — the page supplies
 * values for placeholders, never a path, so a compromised renderer cannot reach an
 * arbitrary route.
 *
 * Mutations are deliberately absent. Company OS mutations must go through the governed
 * MCP surface (identify -> understand -> govern -> simulate -> authorize -> execute ->
 * verify -> record), which an injected UI cannot honour.
 */

export const BRIDGE_BINDING_NAME = "__companyOsAttuneBridge";

export interface BridgeConfig {
  apiBase: string;
  bearerToken?: string;
  principalToken?: string;
  principalCompanyId?: string;
  defaultCompanyId?: string;
  /** Root exposed by the fixed local project reads. Never supplied by the renderer. */
  projectRoot?: string;
  /** Codex-owned state file used as the project-id -> root allowlist. */
  codexStateFile?: string;
  timeoutMs?: number;
}

type QuerySpec = {
  /** Path template; `:name` segments are filled from caller-supplied params. */
  path: string;
  /** Query-string parameters the caller may set, with their coercion. */
  search?: Record<string, "string" | "number">;
};

/** The complete set of reads an attunement may perform. Additive changes only. */
export const READ_QUERIES: Record<string, QuerySpec> = {
  health: { path: "/api/company/health" },
  companies: { path: "/api/company/companies" },
  company: { path: "/api/company/companies/:companyId" },
  dashboard: { path: "/api/company/companies/:companyId/dashboard" },
  tasks: {
    path: "/api/company/companies/:companyId/tasks",
    search: { state: "string", agent: "string", limit: "number", offset: "number" },
  },
  task_events: {
    path: "/api/company/companies/:companyId/tasks/:taskId/events",
    search: { limit: "number" },
  },
  agent_runs: {
    path: "/api/company/companies/:companyId/agent-runs",
    search: { state: "string", limit: "number", offset: "number" },
  },
  agent_run: { path: "/api/company/companies/:companyId/agent-runs/:runId" },
  run_events: {
    path: "/api/company/companies/:companyId/agent-runs/:runId/execution-events",
    search: { limit: "number" },
  },
  projection_health: { path: "/api/company/companies/:companyId/flywheel/projection-health" },
};

const LOCAL_READ_QUERIES = ["project", "project_files", "project_file", "beads_tasks", "bead_detail"] as const;
const EXCLUDED_FILE_NAMES = new Set([
  ".git",
  "node_modules",
  "target",
  ".next",
  "dist",
  "build",
  ".br_history",
]);
const MAX_PROJECT_FILES = 800;
const MAX_FILE_BYTES = 256_000;
const MAX_BEAD_HISTORY = 8;
const MAX_BEAD_TEXT = 8_000;

export interface BridgeRequest {
  /** Correlates the response back to the page-side promise. */
  callId: string;
  query: string;
  params?: Record<string, unknown>;
}

export type BridgeResponse =
  | { callId: string; ok: true; data: unknown }
  | { callId: string; ok: false; error: string };

const SAFE_PARAM = /^[A-Za-z0-9_.:-]{1,128}$/;
/**
 * A value made only of dots is a path segment, not a value. `encodeURIComponent` leaves `.`
 * untouched, so a bare `..` survives substitution and `new URL()` then normalizes the template's
 * own fixed segments away — turning e.g. `/companies/../tasks/:taskId/events` into
 * `/tasks/:taskId/events`, a real route with no company scoping. Rejecting dot-only values closes
 * that; `assertPathUnchanged` below is the belt-and-braces check that no future encoding gap
 * reopens it.
 */
const DOT_SEGMENT = /^\.+$/;

function resolvePath(spec: QuerySpec, params: Record<string, unknown>, defaultCompanyId?: string): string {
  return spec.path.replace(/:([A-Za-z]+)/g, (_match, name: string) => {
    const raw = params[name] ?? (name === "companyId" ? defaultCompanyId : undefined);
    if (raw === undefined || raw === null || raw === "") {
      throw new Error(`query parameter "${name}" is required`);
    }
    const value = String(raw);
    if (!SAFE_PARAM.test(value) || DOT_SEGMENT.test(value)) {
      throw new Error(`query parameter "${name}" has an unsupported value`);
    }
    return encodeURIComponent(value);
  });
}

/**
 * The allowlist only means anything if the URL we actually fetch still has the path we built.
 * URL parsing normalizes dot segments and some encodings, so compare after construction: if the
 * resolved pathname differs from the substituted template, the request escapes its query spec
 * and must not be sent — with the bearer attached, it would reach an unintended route.
 */
function assertPathUnchanged(url: URL, expectedPath: string, apiBasePath: string): void {
  const expected = `${apiBasePath}${expectedPath}`.replace(/\/{2,}/g, "/");
  if (url.pathname !== expected) {
    throw new Error(
      `resolved path "${url.pathname}" does not match its query template "${expected}" — refusing to send`,
    );
  }
}

function resolveSearch(spec: QuerySpec, params: Record<string, unknown>): URLSearchParams {
  const search = new URLSearchParams();
  for (const [key, kind] of Object.entries(spec.search ?? {})) {
    const raw = params[key];
    if (raw === undefined || raw === null || raw === "") continue;
    if (kind === "number") {
      const numeric = Number(raw);
      if (!Number.isFinite(numeric)) throw new Error(`query parameter "${key}" must be a number`);
      search.set(key, String(Math.trunc(numeric)));
      continue;
    }
    const value = String(raw);
    if (!SAFE_PARAM.test(value)) throw new Error(`query parameter "${key}" has an unsupported value`);
    search.set(key, value);
  }
  return search;
}

export class CompanyOsReadBridge {
  private readonly apiBase: string;
  private readonly apiOrigin: string;
  private readonly timeoutMs: number;

  constructor(
    private readonly config: BridgeConfig,
    private readonly fetchImpl: typeof fetch = fetch,
  ) {
    this.apiBase = config.apiBase.replace(/\/+$/, "");
    this.apiOrigin = new URL(this.apiBase).origin;
    this.timeoutMs = config.timeoutMs ?? 15_000;
  }

  get queryNames(): string[] {
    return [...Object.keys(READ_QUERIES), ...LOCAL_READ_QUERIES];
  }

  async handle(request: BridgeRequest): Promise<BridgeResponse> {
    try {
      const data = await this.read(request.query, request.params ?? {});
      return { callId: request.callId, ok: true, data };
    } catch (error) {
      return {
        callId: request.callId,
        ok: false,
        error: error instanceof Error ? error.message : String(error),
      };
    }
  }

  async read(query: string, params: Record<string, unknown> = {}): Promise<unknown> {
    if ((LOCAL_READ_QUERIES as readonly string[]).includes(query)) {
      return this.readLocal(query, params);
    }
    const spec = Object.prototype.hasOwnProperty.call(READ_QUERIES, query)
      ? READ_QUERIES[query]
      : undefined;
    if (!spec) {
      throw new Error(`unknown query "${query}". Allowed: ${this.queryNames.join(", ")}`);
    }
    const path = resolvePath(spec, params, this.config.defaultCompanyId);
    const search = resolveSearch(spec, params);
    const url = new URL(`${this.apiBase}${path}`);
    url.search = search.toString();
    assertPathUnchanged(url, path, new URL(this.apiBase).pathname);

    const headers = new Headers({ Accept: "application/json" });
    if (this.config.bearerToken) headers.set("Authorization", `Bearer ${this.config.bearerToken}`);
    // Mirror the MCP client's constraint: the principal credential is only ever attached to
    // the configured origin, under /api/company/, for the company it was scoped to.
    // The company list has no company in its path; Company OS answers it only for a principal
    // bound to a company, so it is scoped to the principal's own company.
    const companyId = query === "companies"
      ? String(this.config.principalCompanyId ?? "")
      : String(params.companyId ?? this.config.defaultCompanyId ?? "");
    if (
      this.config.principalToken &&
      this.config.principalCompanyId &&
      url.origin === this.apiOrigin &&
      url.pathname.startsWith("/api/company/") &&
      companyId === this.config.principalCompanyId
    ) {
      headers.set("x-hsm-principal-token", this.config.principalToken);
      headers.set("x-hsm-principal-company-id", this.config.principalCompanyId);
    }

    const response = await this.fetchImpl(url, {
      method: "GET",
      headers,
      redirect: "error",
      signal: AbortSignal.timeout(this.timeoutMs),
    });
    const text = await response.text();
    if (!response.ok) {
      throw new Error(`Company OS read "${query}" failed — HTTP ${response.status}: ${text.slice(0, 300)}`);
    }
    try {
      return JSON.parse(text);
    } catch {
      return { warning: "response body was not valid JSON", body: text.slice(0, 2_000) };
    }
  }

  private async resolveLocalProject(
    params: Record<string, unknown>,
  ): Promise<{ projectId?: string; name: string; root: string }> {
    const requestedProjectId = params.projectId === undefined ? undefined : String(params.projectId);
    if (requestedProjectId && (!SAFE_PARAM.test(requestedProjectId) || DOT_SEGMENT.test(requestedProjectId))) {
      throw new Error("projectId has an unsupported value");
    }

    if (this.config.codexStateFile) {
      try {
        const raw = await readFile(this.config.codexStateFile, "utf8");
        const state = JSON.parse(raw) as Record<string, unknown>;
        const selected = state["selected-project"] as { projectId?: unknown } | undefined;
        const projectId = requestedProjectId ?? String(selected?.projectId ?? "");
        const projects = state["local-projects"] as Record<string, unknown> | undefined;
        const project = projects?.[projectId] as
          | { id?: unknown; name?: unknown; rootPaths?: unknown }
          | undefined;
        const rootPaths = Array.isArray(project?.rootPaths) ? project.rootPaths : [];
        const root = rootPaths.find((entry): entry is string => typeof entry === "string" && path.isAbsolute(entry));
        if (projectId && project && root) {
          return {
            projectId,
            name: String(project.name || path.basename(root)),
            root: path.resolve(root),
          };
        }
        if (requestedProjectId) {
          throw new Error(`project "${requestedProjectId}" is not present in the Codex project registry`);
        }
      } catch (error) {
        if (requestedProjectId || !this.config.projectRoot) throw error;
      }
    }

    if (!this.config.projectRoot) {
      throw new Error("local project reads require a Codex project registry or HSM_ATTUNE_PROJECT_ROOT");
    }
    const root = path.resolve(this.config.projectRoot);
    return { name: path.basename(root), root };
  }

  private async readLocal(query: string, params: Record<string, unknown>): Promise<unknown> {
    const project = await this.resolveLocalProject(params);
    const { root } = project;
    switch (query) {
      case "project":
        return project;
      case "project_files":
        return { root, files: await listProjectFiles(root) };
      case "project_file":
        return readProjectFile(root, String(params.path ?? ""));
      case "beads_tasks":
        return readBeadsTasks(root);
      case "bead_detail":
        return readBeadDetail(root, String(params.issueId ?? ""));
      default:
        throw new Error(`unknown local query "${query}"`);
    }
  }
}

async function listProjectFiles(root: string): Promise<Array<Record<string, unknown>>> {
  const files: Array<Record<string, unknown>> = [];
  const walk = async (directory: string, relative: string, depth: number): Promise<void> => {
    if (files.length >= MAX_PROJECT_FILES || depth > 4) return;
    const entries = await readdir(directory, { withFileTypes: true });
    entries.sort((left, right) => {
      if (left.isDirectory() !== right.isDirectory()) return left.isDirectory() ? -1 : 1;
      return left.name.localeCompare(right.name);
    });
    for (const entry of entries) {
      if (files.length >= MAX_PROJECT_FILES) break;
      if (EXCLUDED_FILE_NAMES.has(entry.name)) continue;
      const entryRelative = relative ? `${relative}/${entry.name}` : entry.name;
      const type = entry.isDirectory() ? "directory" : entry.isSymbolicLink() ? "symlink" : "file";
      files.push({ path: entryRelative, name: entry.name, type, depth });
      if (entry.isDirectory()) await walk(path.join(directory, entry.name), entryRelative, depth + 1);
    }
  };
  await walk(root, "", 0);
  return files;
}

function resolveProjectPath(root: string, relative: string): string {
  if (!relative || relative.includes("\0") || path.isAbsolute(relative)) {
    throw new Error("project file path must be a non-empty relative path");
  }
  const resolved = path.resolve(root, relative);
  const withinRoot = path.relative(root, resolved);
  if (withinRoot.startsWith("..") || path.isAbsolute(withinRoot)) {
    throw new Error("project file path escapes the configured root");
  }
  return resolved;
}

async function readProjectFile(root: string, relative: string): Promise<Record<string, unknown>> {
  const resolved = resolveProjectPath(root, relative);
  const info = await stat(resolved);
  if (!info.isFile()) throw new Error("project file path is not a regular file");
  if (info.size > MAX_FILE_BYTES) {
    throw new Error(`project file is larger than ${MAX_FILE_BYTES} bytes`);
  }
  const content = await readFile(resolved, "utf8");
  return { path: relative, size: info.size, content };
}

async function readBeadsTasks(root: string): Promise<Record<string, unknown>> {
  const ledger = path.join(root, ".beads", "issues.jsonl");
  let raw: string;
  try {
    raw = await readFile(ledger, "utf8");
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") {
      return { root, ledgerPresent: false, tasks: [] };
    }
    throw error;
  }
  const tasks: Array<Record<string, unknown>> = [];
  for (const [index, line] of raw.split("\n").entries()) {
    if (!line.trim()) continue;
    let issue: Record<string, unknown>;
    try {
      issue = JSON.parse(line) as Record<string, unknown>;
    } catch {
      throw new Error(`invalid Beads JSONL at line ${index + 1}`);
    }
    if (issue.deleted === true) continue;
    tasks.push({
      id: issue.id,
      title: issue.title,
      status: issue.status,
      priority: issue.priority,
      issue_type: issue.issue_type,
      assignee: issue.assignee,
      external_ref: issue.external_ref,
      labels: issue.labels,
      updated_at: issue.updated_at,
      dependency_count: issue.dependency_count,
      source_repo: issue.source_repo,
      source_repo_path: issue.source_repo_path,
    });
  }
  return { root, ledgerPresent: true, tasks };
}

function extractNextAction(value: unknown): string | undefined {
  const text = String(value ?? "").slice(0, MAX_BEAD_TEXT);
  const match = text.match(
    /(?:^|[.\n]\s*)((?:next|remaining|todo|before completion|blocked|needs|required?)[^.\n]*(?:\.|$))/i,
  );
  return match?.[1]?.trim();
}

async function readBeadDetail(root: string, issueId: string): Promise<Record<string, unknown>> {
  if (!SAFE_PARAM.test(issueId) || DOT_SEGMENT.test(issueId)) {
    throw new Error("issueId has an unsupported value");
  }
  const raw = await readFile(path.join(root, ".beads", "issues.jsonl"), "utf8");
  const issues: Array<Record<string, unknown>> = [];
  for (const [index, line] of raw.split("\n").entries()) {
    if (!line.trim()) continue;
    let candidate: Record<string, unknown>;
    try {
      candidate = JSON.parse(line) as Record<string, unknown>;
    } catch {
      throw new Error(`invalid Beads JSONL at line ${index + 1}`);
    }
    if (candidate.deleted !== true) issues.push(candidate);
  }
  const issue = issues.find((candidate) => candidate.id === issueId);
  if (!issue) throw new Error(`Bead "${issueId}" was not found`);

  const history = (Array.isArray(issue.comments) ? issue.comments : [])
    .map((entry) => entry as Record<string, unknown>)
    .sort((left, right) => String(right.created_at ?? "").localeCompare(String(left.created_at ?? "")))
    .slice(0, MAX_BEAD_HISTORY)
    .map((entry) => ({
      author: String(entry.author ?? "unknown").slice(0, 80),
      text: String(entry.text ?? "").slice(0, MAX_BEAD_TEXT),
      created_at: entry.created_at,
    }));
  const terminalStatuses = new Set(["closed", "done", "completed", "cancelled", "tombstone"]);
  const blockers = (Array.isArray(issue.dependencies) ? issue.dependencies : [])
    .map((entry) => entry as Record<string, unknown>)
    .filter((entry) => entry.type === "blocks")
    .map((entry) => {
      const dependency = issues.find((candidate) => candidate.id === entry.depends_on_id);
      if (!dependency || terminalStatuses.has(String(dependency.status ?? "").toLowerCase())) return undefined;
      return {
        id: dependency.id,
        title: dependency.title,
        status: dependency.status,
        type: entry.type,
      };
    })
    .filter((entry): entry is NonNullable<typeof entry> => entry !== undefined);
  const status = String(issue.status ?? "open").toLowerCase();
  const nextAction = terminalStatuses.has(status)
    ? `Completed${issue.close_reason ? ` — ${String(issue.close_reason).slice(0, MAX_BEAD_TEXT)}` : ""}`
    : blockers.length > 0
      ? `Unblock ${String(blockers[0].id)} — ${String(blockers[0].title ?? "dependency")}`
      : history.map((entry) => extractNextAction(entry.text)).find(Boolean) ??
        extractNextAction(issue.notes) ??
        extractNextAction(issue.description) ??
        "Review the remaining acceptance criteria, run verification, then close the Bead.";

  return {
    id: issue.id,
    title: issue.title,
    status: issue.status,
    priority: issue.priority,
    issue_type: issue.issue_type,
    assignee: issue.assignee,
    description: String(issue.description ?? "").slice(0, MAX_BEAD_TEXT),
    notes: String(issue.notes ?? "").slice(0, MAX_BEAD_TEXT),
    close_reason: issue.close_reason,
    created_at: issue.created_at,
    updated_at: issue.updated_at,
    closed_at: issue.closed_at,
    history,
    latestUpdate: history[0],
    blockers,
    nextAction,
  };
}
