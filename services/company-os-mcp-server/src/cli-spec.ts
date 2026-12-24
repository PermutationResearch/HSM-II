import type {
  CompanyOsCliCommand,
  CompletionResource,
  CompletionShell,
  HttpMethod,
  OperatorUtility,
} from "./cli-command.js";
import { CliUsageError } from "./cli-errors.js";
import { COMPANY_OS_HOSTS, isCompanyOsHost } from "./integration.js";
import { parseMcpArgs } from "./mcp-cli.js";
import { SETUP_AGENT_IDS, isSetupAgentId } from "./setup.js";

/**
 * The one definition of the operator CLI surface. Parsing, per-command help,
 * `company-os schema`, shell completions, the agent skill file, and the
 * reference tables are all generated from this table, so they cannot drift
 * from what the parser accepts.
 */

export type FlagType = "string" | "boolean" | "integer" | "enum" | "map";

/** What a value completes to. Resources are fetched from the host, cached, and time-bounded. */
export type Completer = CompletionResource | "shell" | "client" | "host" | "file";

export type FlagSpec = {
  name: string;
  type: FlagType;
  description: string;
  /** Other long spellings accepted for this flag, e.g. `company` for `company-id`. */
  aliases?: string[];
  /** One-letter short spelling, e.g. `f` for `--field`. */
  short?: string;
  valueName?: string;
  required?: boolean;
  min?: number;
  max?: number;
  values?: readonly string[];
  /** Environment variable that supplies the value when the flag is absent. */
  env?: string;
  complete?: Completer;
};

export type ArgSpec = {
  name: string;
  description: string;
  optional?: boolean;
  complete?: Completer;
};

/**
 * `read`: one host read. `write`: a governed host mutation. `stream`: NDJSON
 * until the subject ends. `session`: changes this machine's sign-in or agent
 * configuration. `local`: no network and no side effects. `launcher`: hands
 * off to the local stack launcher.
 */
export type CommandEffect = "read" | "write" | "stream" | "session" | "local" | "launcher";

export type MutationContract = {
  /** Strict mode refuses the command without --confirm; on a terminal the CLI previews and asks instead. */
  confirm: boolean;
  dryRun: boolean;
  idempotency?: "required" | "optional";
};

/** Rust `operator_vocabulary()` verbs, for the drift contract test. */
export type VocabularyVerb =
  | "ps"
  | "inspect"
  | "what"
  | "why"
  | "pause"
  | "resume"
  | "signal"
  | "steer"
  | "attach"
  | "timeline"
  | "diff"
  | "rewind"
  | "fork"
  | "replay";

export type ParsedInput = {
  /** Canonical command path. */
  path: readonly string[];
  /** The normalized words the caller actually typed for the path (an alias, maybe). */
  invokedAs: readonly string[];
  args: Record<string, string | undefined>;
  positionals: string[];
  /** Raw tokens after the command path, for passthrough commands. */
  tokens: string[];
  values: Record<string, string | number | boolean | Record<string, string> | undefined>;
};

export type CommandSpec = {
  id: string;
  path: readonly string[];
  aliases?: readonly (readonly string[])[];
  summary: string;
  description?: string;
  args?: readonly ArgSpec[];
  flags?: readonly FlagSpec[];
  effect: CommandEffect;
  mutation?: MutationContract;
  output: "object" | "list" | "ndjson" | "text";
  /** Offset pagination: `--all` follows `next_offset`. */
  paging?: "offset";
  /** The `company_os_*` handler this command calls. */
  tool?: string;
  verbs?: readonly VocabularyVerb[];
  /**
   * What the host currently refuses about this command, stated up front. The
   * vocabulary drift test requires it for verbs operator.rs marks Unsupported.
   */
  hostCaveat?: string;
  examples?: readonly string[];
  hidden?: boolean;
  /** The command's own parser takes every token after the path (`mcp`, `action`, launcher verbs). */
  passthrough?: boolean;
  /** Extra lines for per-command help, e.g. the sub-CLI's own usage. */
  usageLines?: readonly string[];
  build(input: ParsedInput): CompanyOsCliCommand;
};

/** Groups shown in the root help, in order. */
export const COMMAND_GROUPS: readonly { title: string; roots: readonly string[] }[] = [
  { title: "Start here", roots: ["today", "doctor", "login", "logout", "auth", "company"] },
  { title: "Work", roots: ["task", "run", "approval", "receipt", "verify", "memory"] },
  {
    title: "Reports",
    roots: ["usage", "cost", "stats", "operator-status", "context", "vocabulary", "utilities"],
  },
  { title: "Agents and MCP", roots: ["agent", "setup", "connect", "mcp", "action", "chat"] },
  {
    title: "Local stack",
    roots: [
      "stack",
      "up",
      "down",
      "desktop",
      "tui",
      "map",
      "pack",
      "install",
      "upgrade",
      "rollback",
      "uninstall",
      "purge",
      "registry",
      "external-runner",
    ],
  },
  { title: "Machine interface", roots: ["schema", "api", "completion", "help"] },
];

// ---------------------------------------------------------------------------
// Shared flags

const company: FlagSpec = {
  name: "company-id",
  aliases: ["company"],
  type: "string",
  valueName: "ID",
  env: "COS_COMPANY",
  description: "Company to act on. Defaults to the company bound to your session.",
  complete: "company",
};
const confirm: FlagSpec = {
  name: "confirm",
  type: "boolean",
  description:
    "Acknowledge that you asked for this mutation. Not an approval; the host still applies its own checks.",
};
const dryRun: FlagSpec = {
  name: "dry-run",
  type: "boolean",
  description:
    "Run the real handler (including reads) and print the planned request instead of sending it.",
};
const idempotencyKey = (required = false): FlagSpec => ({
  name: "idempotency-key",
  type: "string",
  valueName: "KEY",
  required,
  description:
    "Sent as the Idempotency-Key header so an exact retry is safe. Name the intent, e.g. task:ID:run:1.",
});
const limit = (max: number, min = 1): FlagSpec => ({
  name: "limit",
  type: "integer",
  min,
  max,
  valueName: "N",
  description: `Rows per page (${min}–${max}).`,
});
const offset = (max: number): FlagSpec => ({
  name: "offset",
  type: "integer",
  min: 0,
  max,
  valueName: "N",
  description: "Rows to skip. Prefer --all to read every page.",
});
const reason: FlagSpec = {
  name: "reason",
  type: "string",
  valueName: "TEXT",
  description: "Why, recorded with the action.",
};

const runId: ArgSpec = { name: "run_id", description: "Agent run id.", complete: "run" };
const taskId: ArgSpec = { name: "task_id", description: "Task id.", complete: "task" };
const approvalId: ArgSpec = {
  name: "approval_id",
  description: "Approval id.",
  complete: "approval",
};
const receiptId: ArgSpec = {
  name: "receipt_id",
  description: "Receipt id with its family prefix, exactly as `receipt list` prints it.",
  complete: "receipt",
};
const frameId: ArgSpec = {
  name: "frame_id",
  description: "Workflow frame id from `run timeline`.",
};

const WRITE: MutationContract = { confirm: true, dryRun: true };

// ---------------------------------------------------------------------------
// Value helpers for build functions. The generic parser already enforced
// types, ranges, enums, and required flags.

function str(input: ParsedInput, name: string): string | undefined {
  const value = input.values[name];
  return typeof value === "string" ? value : undefined;
}

function req(input: ParsedInput, name: string): string {
  const value = str(input, name);
  if (value === undefined)
    throw new CliUsageError(`option --${name} is required`, input.path.join(" "));
  return value;
}

function int(input: ParsedInput, name: string): number | undefined {
  const value = input.values[name];
  return typeof value === "number" ? value : undefined;
}

function bool(input: ParsedInput, name: string): boolean {
  return input.values[name] === true;
}

function arg(input: ParsedInput, name: string): string {
  return input.args[name] as string;
}

function dry(input: ParsedInput): { dryRun?: true } {
  return bool(input, "dry-run") ? { dryRun: true as const } : {};
}

function optionalKey(input: ParsedInput): { idempotencyKey?: string } {
  const value = str(input, "idempotency-key");
  return value !== undefined ? { idempotencyKey: value } : {};
}

const MAX_HOLD_MS = 7 * 24 * 60 * 60 * 1_000;

export function holdDuration(raw: string | undefined): number | undefined {
  if (raw === undefined) return undefined;
  const match = /^(\d+)(m|h|d)$/.exec(raw);
  if (!match) throw new CliUsageError("--for must look like 30m, 2h, or 3d", "run pause");
  const unit = match[2] === "m" ? 60_000 : match[2] === "h" ? 3_600_000 : 86_400_000;
  const ms = Number(match[1]) * unit;
  if (!Number.isSafeInteger(ms) || ms <= 0 || ms > MAX_HOLD_MS) {
    throw new CliUsageError("--for must be a positive hold of at most 7d", "run pause");
  }
  return ms;
}

export function parseBranches(
  raw: string,
): Array<{ label: string; workspace_slug: string; budget_scope: string }> {
  const fail = (message: string) => new CliUsageError(message, "run fork");
  if (raw.length > 16_000) throw fail("--branches JSON is too large");
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch (error) {
    throw fail(
      `--branches must be valid JSON: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  if (!Array.isArray(parsed) || parsed.length < 2 || parsed.length > 16) {
    throw fail("--branches must contain between 2 and 16 branch objects");
  }
  return parsed.map((branch, index) => {
    if (!branch || typeof branch !== "object" || Array.isArray(branch)) {
      throw fail(`branch ${index + 1} must be an object`);
    }
    const candidate = branch as Record<string, unknown>;
    const label = typeof candidate.label === "string" ? candidate.label.trim() : "";
    const workspaceSlug =
      typeof candidate.workspace_slug === "string" ? candidate.workspace_slug.trim() : "";
    const budgetScope =
      typeof candidate.budget_scope === "string" ? candidate.budget_scope.trim() : "";
    if (
      !label ||
      label.length > 128 ||
      !workspaceSlug ||
      workspaceSlug.length > 256 ||
      !budgetScope ||
      budgetScope.length > 256
    ) {
      throw fail(
        `branch ${index + 1} requires bounded label, workspace_slug, and budget_scope strings`,
      );
    }
    return { label, workspace_slug: workspaceSlug, budget_scope: budgetScope };
  });
}

const API_PATH = /^\/api\/[A-Za-z0-9._~\-/%:@!$&'()*+,;=]*$/;

/** `company-os api` may name only host API paths: no traversal, query strings, or control characters. */
export function validateApiPath(raw: string): string {
  const path = raw.trim();
  if (path.length > 2048) throw new CliUsageError("api path is too long", "api");
  if (!API_PATH.test(path)) {
    throw new CliUsageError(
      "api path must start with /api/ and contain no query string, fragment, spaces, or control characters; pass parameters with --query",
      "api",
    );
  }
  const segments = path.split("/");
  if (
    segments.some((segment) => {
      let decoded = segment;
      try {
        decoded = decodeURIComponent(segment);
      } catch {
        return true;
      }
      return (
        decoded === ".." ||
        decoded === "." ||
        decoded.includes("/") ||
        /[\u0000-\u001f\u007f]/.test(decoded)
      );
    })
  ) {
    throw new CliUsageError("api path must not contain dot segments or encoded separators", "api");
  }
  return path;
}

function utility(
  name: string,
  utilityName: OperatorUtility,
  summary: string,
  extra: Partial<CommandSpec> = {},
): CommandSpec {
  return {
    id: name,
    path: [name],
    summary,
    flags: [company, limit(200)],
    effect: "read",
    output: "object",
    tool: "company_os_operator_utility",
    build: (input) => ({
      kind: "utility",
      utility: utilityName,
      companyId: str(input, "company-id"),
      runId: undefined,
      limit: int(input, "limit"),
    }),
    ...extra,
  };
}

function launcherVerb(
  path: readonly string[],
  summary: string,
  launcherArgs: readonly string[],
  extra: Partial<CommandSpec> = {},
): CommandSpec {
  return {
    id: path.join("."),
    path,
    summary,
    effect: "launcher",
    output: "text",
    passthrough: true,
    build: (input) => ({ kind: "launcher", args: [...launcherArgs, ...input.tokens] }),
    ...extra,
  };
}

// ---------------------------------------------------------------------------
// The surface

export const COMMANDS: readonly CommandSpec[] = [
  // Start here
  {
    id: "today",
    path: ["today"],
    summary:
      "What needs you now: pending approvals, failed runs, waiting tasks, and running agents.",
    description:
      "One read-only list, most urgent first, each row with the command that acts on it. Off a terminal it prints the same rows as JSON.",
    flags: [company, limit(50)],
    effect: "read",
    output: "object",
    examples: ["company-os today", "company-os today --json"],
    build: (input) => ({
      kind: "today",
      companyId: str(input, "company-id"),
      limit: int(input, "limit"),
    }),
  },
  {
    id: "doctor",
    path: ["doctor"],
    summary: "Check credentials, the company binding, and the host; exit 10 if any check fails.",
    description:
      "Client preflight plus the host's authoritative checks. With --execution-path codex it runs the static native-Codex host check instead, which needs no running stack.",
    flags: [
      company,
      limit(200),
      {
        name: "execution-path",
        type: "enum",
        values: ["codex"],
        description: "Run the static host check for this native execution path.",
      },
      {
        name: "offline",
        type: "boolean",
        description: "With --execution-path: skip checks that need the network.",
      },
    ],
    effect: "read",
    output: "object",
    examples: ["company-os doctor", "company-os doctor --execution-path codex --offline"],
    build: (input) => {
      if (str(input, "execution-path") !== undefined) {
        return { kind: "launcher", args: ["doctor", ...input.tokens] };
      }
      if (bool(input, "offline"))
        throw new CliUsageError("--offline needs --execution-path", "doctor");
      return {
        kind: "utility",
        utility: "doctor",
        companyId: str(input, "company-id"),
        runId: undefined,
        limit: int(input, "limit"),
      };
    },
  },
  {
    id: "login",
    path: ["login"],
    aliases: [["auth", "login"]],
    summary: "Sign this CLI in to a local or remote Company OS host.",
    description:
      "Browser sign-in with PKCE; --device prints a URL and one-time code for a headless terminal. Only a refresh credential is stored, in the OS keychain or a 0600 file.",
    flags: [
      {
        name: "console-url",
        type: "string",
        valueName: "URL",
        description:
          "Console origin. Default COMPANY_OS_CONSOLE_URL or http://127.0.0.1:3050. Remote hosts need HTTPS.",
      },
      {
        name: "company",
        type: "string",
        valueName: "ID_OR_SLUG",
        description: "Company to bind the session to.",
        complete: "company",
      },
      { name: "force", type: "boolean", description: "Replace an existing session." },
      { name: "device", type: "boolean", description: "Use the device-code flow (headless)." },
      {
        name: "no-open",
        type: "boolean",
        description: "Print the authorization URL instead of opening a browser.",
      },
    ],
    effect: "session",
    output: "object",
    examples: ["company-os login", "company-os login --console-url https://HOST --device"],
    build: (input) => ({
      kind: "login",
      consoleUrl: str(input, "console-url"),
      company: str(input, "company"),
      force: bool(input, "force"),
      device: bool(input, "device"),
      openBrowser: !bool(input, "no-open"),
    }),
  },
  {
    id: "logout",
    path: ["logout"],
    aliases: [["auth", "logout"]],
    summary: "Revoke this CLI's session on the host and delete the local credential.",
    effect: "session",
    output: "object",
    build: () => ({ kind: "logout" }),
  },
  {
    id: "auth.status",
    path: ["auth", "status"],
    aliases: [["status"], ["whoami"]],
    summary: "Show whether this CLI is signed in, as whom, and to which company.",
    description:
      "From a source checkout, `company-os status` is the launcher's workspace check (see `stack status`); use `auth status` for sign-in state.",
    effect: "read",
    output: "object",
    build: () => ({ kind: "auth_status" }),
  },
  {
    id: "company.list",
    path: ["company", "list"],
    summary: "List the companies you can reach.",
    effect: "read",
    output: "list",
    tool: "company_os_list_companies",
    build: () => ({ kind: "company_list" }),
  },
  {
    id: "company.use",
    path: ["company", "use"],
    summary: "Bind this CLI session to another company (runs a new authorization).",
    args: [{ name: "company", description: "Company id or slug.", complete: "company" }],
    effect: "session",
    output: "object",
    build: (input) => ({ kind: "company_use", company: arg(input, "company") }),
  },
  {
    id: "company.profile.show",
    path: ["company", "profile", "show"],
    summary: "Show the active document brand profile.",
    flags: [company],
    effect: "read",
    output: "object",
    tool: "company_os_get_document_profile",
    build: (input) => ({
      kind: "document_profile_show",
      companyId: str(input, "company-id"),
      section: "profile",
    }),
  },
  {
    id: "company.profile.set",
    path: ["company", "profile", "set"],
    summary: "Store a governed document brand profile override from a JSON file (128 KiB max).",
    flags: [
      company,
      {
        name: "file",
        type: "string",
        valueName: "PROFILE.json",
        required: true,
        description: "A company_os.document_brand_profile.v1 JSON file.",
        complete: "file",
      },
      confirm,
      dryRun,
    ],
    effect: "write",
    mutation: WRITE,
    output: "object",
    tool: "company_os_set_document_profile",
    examples: ["company-os company profile set --file PROFILE.json --dry-run"],
    build: (input) => ({
      kind: "document_profile_set",
      companyId: str(input, "company-id"),
      section: "profile",
      file: req(input, "file"),
      confirm: bool(input, "confirm"),
      ...dry(input),
    }),
  },
  {
    id: "company.invoice-format.show",
    path: ["company", "invoice-format", "show"],
    summary: "Show the invoice format section of the document profile.",
    flags: [company],
    effect: "read",
    output: "object",
    tool: "company_os_get_document_profile",
    build: (input) => ({
      kind: "document_profile_show",
      companyId: str(input, "company-id"),
      section: "invoice_format",
    }),
  },
  {
    id: "company.invoice-format.set",
    path: ["company", "invoice-format", "set"],
    summary: "Store an invoice format from a full profile or a format-only JSON file.",
    flags: [
      company,
      {
        name: "file",
        type: "string",
        valueName: "FILE.json",
        required: true,
        description: "A full profile or an invoice format JSON file.",
        complete: "file",
      },
      confirm,
      dryRun,
    ],
    effect: "write",
    mutation: WRITE,
    output: "object",
    tool: "company_os_set_document_profile",
    build: (input) => ({
      kind: "document_profile_set",
      companyId: str(input, "company-id"),
      section: "invoice_format",
      file: req(input, "file"),
      confirm: bool(input, "confirm"),
      ...dry(input),
    }),
  },

  // Work: tasks
  {
    id: "task.list",
    path: ["task", "list"],
    aliases: [["tasks"]],
    summary: "List tasks.",
    flags: [
      company,
      {
        name: "state",
        type: "string",
        valueName: "STATE",
        description: "Only tasks in this state, e.g. open, waiting_admin.",
      },
      {
        name: "agent",
        type: "string",
        valueName: "REF",
        description: "Only tasks assigned to this agent.",
      },
      limit(200),
      offset(100_000),
    ],
    effect: "read",
    output: "list",
    paging: "offset",
    tool: "company_os_list_tasks",
    examples: [
      "company-os task list --state open",
      "company-os task list --all --fields id,title,state",
    ],
    build: (input) => ({
      kind: "task_list",
      companyId: str(input, "company-id"),
      state: str(input, "state"),
      agent: str(input, "agent"),
      limit: int(input, "limit"),
      offset: int(input, "offset"),
    }),
  },
  {
    id: "task.show",
    path: ["task", "show"],
    summary: "Show one task.",
    args: [taskId],
    flags: [company],
    effect: "read",
    output: "object",
    tool: "company_os_get_task",
    build: (input) => ({
      kind: "task_show",
      companyId: str(input, "company-id"),
      taskId: arg(input, "task_id"),
    }),
  },
  {
    id: "task.create",
    path: ["task", "create"],
    summary: "Create a task.",
    flags: [
      company,
      {
        name: "title",
        type: "string",
        valueName: "TEXT",
        required: true,
        description: "Task title.",
      },
      {
        name: "specification",
        type: "string",
        valueName: "TEXT",
        description: "What done looks like.",
      },
      { name: "owner", type: "string", valueName: "REF", description: "Owning persona or agent." },
      {
        name: "priority",
        type: "integer",
        min: 0,
        max: 100,
        valueName: "N",
        description: "Priority (0–100).",
      },
      idempotencyKey(),
      confirm,
      dryRun,
    ],
    effect: "write",
    mutation: { ...WRITE, idempotency: "optional" },
    output: "object",
    tool: "company_os_create_task",
    examples: ['company-os task create --title "Investigate deployment" --confirm'],
    build: (input) => ({
      kind: "task_create",
      companyId: str(input, "company-id"),
      title: req(input, "title"),
      specification: str(input, "specification"),
      ownerPersona: str(input, "owner"),
      priority: int(input, "priority"),
      confirm: bool(input, "confirm"),
      ...dry(input),
      ...optionalKey(input),
    }),
  },
  {
    id: "task.assign",
    path: ["task", "assign"],
    summary: "Assign a task to an agent.",
    args: [taskId],
    flags: [
      company,
      {
        name: "agent",
        type: "string",
        valueName: "REF",
        required: true,
        description: "Agent to assign.",
      },
      confirm,
      dryRun,
    ],
    effect: "write",
    mutation: WRITE,
    output: "object",
    tool: "company_os_assign_task",
    build: (input) => ({
      kind: "task_assign",
      companyId: str(input, "company-id"),
      taskId: arg(input, "task_id"),
      agent: req(input, "agent"),
      confirm: bool(input, "confirm"),
      ...dry(input),
    }),
  },
  {
    id: "task.events",
    path: ["task", "events"],
    summary: "Page through a task's events.",
    args: [taskId],
    flags: [
      company,
      {
        name: "after-seq",
        type: "integer",
        min: 0,
        max: Number.MAX_SAFE_INTEGER,
        valueName: "N",
        description: "Only events after this sequence number.",
      },
      limit(200),
    ],
    effect: "read",
    output: "list",
    tool: "company_os_list_task_events",
    build: (input) => ({
      kind: "task_events",
      companyId: str(input, "company-id"),
      taskId: arg(input, "task_id"),
      afterSeq: int(input, "after-seq"),
      limit: int(input, "limit"),
    }),
  },
  {
    id: "task.run",
    path: ["task", "run"],
    summary: "Start an agent run for a task; --watch follows it to the end.",
    args: [taskId],
    flags: [
      company,
      {
        name: "prompt",
        type: "string",
        valueName: "TEXT",
        description: "Instruction for this run.",
      },
      { name: "skill", type: "string", valueName: "SLUG", description: "Skill to run." },
      { name: "risk", type: "string", valueName: "LEVEL", description: "Declared risk level." },
      { name: "backend", type: "string", valueName: "NAME", description: "Execution backend." },
      { name: "worker-lane", type: "string", valueName: "NAME", description: "Worker lane." },
      {
        name: "resume-if-stale",
        type: "boolean",
        description: "Resume a stale run for the same intent instead of refusing.",
      },
      {
        name: "watch",
        type: "boolean",
        description:
          "Print the start response, then stream the run's events as NDJSON until it ends.",
      },
      idempotencyKey(true),
      confirm,
      dryRun,
    ],
    effect: "write",
    mutation: { ...WRITE, idempotency: "required" },
    output: "object",
    tool: "company_os_execute_task",
    examples: [
      'company-os task run TASK_ID --prompt "Collect evidence" --idempotency-key task:TASK_ID:run:1 --confirm --watch',
    ],
    build: (input) => ({
      kind: "task_run",
      companyId: str(input, "company-id"),
      taskId: arg(input, "task_id"),
      prompt: str(input, "prompt"),
      skillSlug: str(input, "skill"),
      riskLevel: str(input, "risk"),
      backend: str(input, "backend"),
      workerLane: str(input, "worker-lane"),
      resumeIfStale: bool(input, "resume-if-stale"),
      watch: bool(input, "watch"),
      confirm: bool(input, "confirm"),
      ...dry(input),
      idempotencyKey: req(input, "idempotency-key"),
    }),
  },
  {
    id: "task.cancel",
    path: ["task", "cancel"],
    summary: "Cancel a task.",
    args: [taskId],
    flags: [company, reason, confirm, dryRun],
    effect: "write",
    mutation: WRITE,
    output: "object",
    tool: "company_os_set_task_state",
    build: (input) => ({
      kind: "task_cancel",
      companyId: str(input, "company-id"),
      taskId: arg(input, "task_id"),
      reason: str(input, "reason"),
      confirm: bool(input, "confirm"),
      ...dry(input),
    }),
  },

  // Work: runs
  {
    id: "run.list",
    path: ["run", "list"],
    aliases: [["ps"], ["runs"]],
    summary: "List agent runs.",
    flags: [
      company,
      {
        name: "task-id",
        type: "string",
        valueName: "ID",
        description: "Only runs of this task.",
        complete: "task",
      },
      {
        name: "status",
        type: "string",
        valueName: "STATUS",
        description: "Only runs in this status, e.g. running, error.",
      },
      limit(200),
      offset(100_000),
    ],
    effect: "read",
    output: "list",
    paging: "offset",
    tool: "company_os_list_agent_runs",
    verbs: ["ps"],
    examples: ["company-os run list --status running", "company-os ps --status error --limit 5"],
    build: (input) => ({
      kind: "ps",
      companyId: str(input, "company-id"),
      taskId: str(input, "task-id"),
      status: str(input, "status"),
      limit: int(input, "limit"),
      offset: int(input, "offset"),
    }),
  },
  {
    id: "run.show",
    path: ["run", "show"],
    aliases: [["inspect"], ["what"], ["why"]],
    summary:
      "The run story: canonical status, recorded steps, blockers, and receipt-backed causes.",
    args: [runId],
    flags: [company],
    effect: "read",
    output: "object",
    tool: "company_os_run_story",
    verbs: ["inspect", "what", "why"],
    build: (input) => {
      const view = input.invokedAs[0];
      return {
        kind: "run_story",
        view: view === "what" || view === "why" ? view : "inspect",
        companyId: str(input, "company-id"),
        runId: arg(input, "run_id"),
      };
    },
  },
  {
    id: "run.events",
    path: ["run", "events"],
    aliases: [["events"]],
    summary: "Page through a run's execution events, or stream them with --follow.",
    description:
      "--follow prints one JSON event per line, advancing by the host's last_seq, drains once after the run ends, then prints one summary line.",
    args: [runId],
    flags: [
      company,
      {
        name: "after-seq",
        type: "integer",
        min: 0,
        max: Number.MAX_SAFE_INTEGER,
        valueName: "N",
        description:
          "Only events after this sequence number. Resume a stream from the last summary's last_seq.",
      },
      {
        name: "through-seq",
        type: "integer",
        min: 0,
        max: Number.MAX_SAFE_INTEGER,
        valueName: "N",
        description: "Stop at this sequence number (not with --follow).",
      },
      limit(200, 0),
      {
        name: "follow",
        type: "boolean",
        description: "Stream NDJSON until the run reaches a terminal status.",
      },
      {
        name: "poll-ms",
        type: "integer",
        min: 100,
        max: 60_000,
        valueName: "N",
        description: "Polling interval while following (default 1000).",
      },
    ],
    effect: "stream",
    output: "ndjson",
    tool: "company_os_list_run_events",
    examples: [
      "company-os run events RUN_ID --follow",
      "company-os run events RUN_ID --follow --after-seq 120",
    ],
    build: (input) => {
      const throughSeq = int(input, "through-seq");
      const follow = bool(input, "follow");
      if (follow && throughSeq !== undefined)
        throw new CliUsageError("--through-seq cannot be combined with --follow", "run events");
      const pageLimit = int(input, "limit");
      if (follow && pageLimit === 0)
        throw new CliUsageError("--limit 0 cannot be combined with --follow", "run events");
      return {
        kind: "run_events",
        companyId: str(input, "company-id"),
        runId: arg(input, "run_id"),
        afterSeq: int(input, "after-seq"),
        throughSeq,
        limit: pageLimit,
        follow,
        pollMs: int(input, "poll-ms"),
      };
    },
  },
  {
    id: "run.timeline",
    path: ["run", "timeline"],
    aliases: [["timeline"]],
    summary: "The run's ordered workflow frames.",
    args: [runId],
    flags: [company],
    effect: "read",
    output: "object",
    tool: "company_os_workflow_frame_timeline",
    verbs: ["timeline"],
    build: (input) => ({
      kind: "timeline",
      companyId: str(input, "company-id"),
      runId: arg(input, "run_id"),
    }),
  },
  {
    id: "run.diff",
    path: ["run", "diff"],
    aliases: [["diff"]],
    summary: "Compare two workflow frames of a run.",
    args: [
      runId,
      { name: "from_frame_id", description: "Earlier frame id." },
      { name: "to_frame_id", description: "Later frame id." },
    ],
    flags: [company],
    effect: "read",
    output: "object",
    tool: "company_os_workflow_frame_diff",
    verbs: ["diff"],
    build: (input) => ({
      kind: "diff",
      companyId: str(input, "company-id"),
      runId: arg(input, "run_id"),
      fromFrameId: arg(input, "from_frame_id"),
      toFrameId: arg(input, "to_frame_id"),
    }),
  },
  {
    id: "run.preview",
    path: ["run", "preview"],
    aliases: [["preview"]],
    summary: "Preview a rewind, fork, or replay from a frame before proposing it.",
    args: [runId, frameId],
    flags: [
      company,
      {
        name: "operation",
        type: "enum",
        values: ["rewind", "fork", "replay"],
        required: true,
        description: "Frame operation to preview.",
      },
    ],
    effect: "read",
    output: "object",
    tool: "company_os_workflow_frame_operation_preview",
    build: (input) => ({
      kind: "preview",
      companyId: str(input, "company-id"),
      runId: arg(input, "run_id"),
      frameId: arg(input, "frame_id"),
      operation: req(input, "operation") as "rewind" | "fork" | "replay",
    }),
  },
  {
    id: "run.rewind",
    path: ["run", "rewind"],
    aliases: [["rewind"]],
    summary: "Rewind a run to a frame. The host decides; run `run preview` first.",
    args: [runId, frameId],
    flags: [company],
    effect: "write",
    output: "object",
    tool: "company_os_rewind",
    verbs: ["rewind"],
    build: (input) => ({
      kind: "frame_operation",
      companyId: str(input, "company-id"),
      runId: arg(input, "run_id"),
      frameId: arg(input, "frame_id"),
      operation: "rewind",
    }),
  },
  {
    id: "run.replay",
    path: ["run", "replay"],
    aliases: [["replay"]],
    summary: "Replay a run from a frame. The host decides; run `run preview` first.",
    args: [runId, frameId],
    flags: [company],
    effect: "write",
    output: "object",
    tool: "company_os_replay",
    verbs: ["replay"],
    build: (input) => ({
      kind: "frame_operation",
      companyId: str(input, "company-id"),
      runId: arg(input, "run_id"),
      frameId: arg(input, "frame_id"),
      operation: "replay",
    }),
  },
  {
    id: "run.steer",
    path: ["run", "steer"],
    aliases: [["steer"]],
    summary: "Send guidance to a live run.",
    args: [runId],
    flags: [
      company,
      {
        name: "text",
        type: "string",
        valueName: "TEXT",
        required: true,
        description: "Guidance for the run.",
      },
      confirm,
      dryRun,
    ],
    effect: "write",
    mutation: WRITE,
    output: "object",
    tool: "company_os_steer",
    verbs: ["steer"],
    build: (input) => ({
      kind: "steer",
      companyId: str(input, "company-id"),
      runId: arg(input, "run_id"),
      text: req(input, "text"),
      confirm: bool(input, "confirm"),
      ...dry(input),
    }),
  },
  {
    id: "run.pause",
    path: ["run", "pause"],
    summary: "Pause a run, optionally with a hold of up to 7 days.",
    args: [runId],
    flags: [
      company,
      reason,
      {
        name: "for",
        type: "string",
        valueName: "30m|2h|3d",
        description: "Hold duration, at most 7d.",
      },
      idempotencyKey(),
      confirm,
      dryRun,
    ],
    effect: "write",
    mutation: { ...WRITE, idempotency: "optional" },
    output: "object",
    tool: "company_os_pause_run",
    verbs: ["pause"],
    hostCaveat:
      "The host refuses to pause a running worker until the cooperative yield lands (exit 7, error pause_pending_worker_yield); nothing is recorded. Use `run steer` to redirect, `task cancel` to stop, or have the agent park itself on operator_release. `run resume` releases such a hold.",
    examples: ['company-os run pause RUN_ID --for 2h --reason "Waiting on data" --confirm'],
    build: (input) => {
      const holdMs = holdDuration(str(input, "for"));
      return {
        kind: "run_pause",
        companyId: str(input, "company-id"),
        runId: arg(input, "run_id"),
        reason: str(input, "reason"),
        confirm: bool(input, "confirm"),
        ...dry(input),
        ...optionalKey(input),
        ...(holdMs !== undefined ? { holdMs } : {}),
      };
    },
  },
  {
    id: "run.resume",
    path: ["run", "resume"],
    summary: "Release a run's operator hold so the wait poller re-admits it.",
    args: [runId],
    flags: [company, reason, idempotencyKey(), confirm, dryRun],
    effect: "write",
    mutation: { ...WRITE, idempotency: "optional" },
    output: "object",
    tool: "company_os_resume_run",
    verbs: ["resume"],
    build: (input) => ({
      kind: "run_resume",
      companyId: str(input, "company-id"),
      runId: arg(input, "run_id"),
      reason: str(input, "reason"),
      confirm: bool(input, "confirm"),
      ...dry(input),
      ...optionalKey(input),
    }),
  },
  {
    id: "run.fork",
    path: ["run", "fork"],
    aliases: [["prepare-fork"]],
    summary: "Prepare a successor fork with 2–16 branches.",
    args: [runId, frameId],
    flags: [
      company,
      {
        name: "source-checkpoint-id",
        type: "string",
        valueName: "ID",
        required: true,
        description: "Checkpoint to fork from.",
      },
      {
        name: "branches",
        type: "string",
        valueName: "JSON",
        required: true,
        description: "JSON array of {label, workspace_slug, budget_scope}.",
      },
      confirm,
      dryRun,
    ],
    effect: "write",
    mutation: WRITE,
    output: "object",
    tool: "company_os_prepare_successor_fork",
    verbs: ["fork"],
    build: (input) => ({
      kind: "prepare_fork",
      companyId: str(input, "company-id"),
      runId: arg(input, "run_id"),
      frameId: arg(input, "frame_id"),
      sourceCheckpointId: req(input, "source-checkpoint-id"),
      branches: parseBranches(req(input, "branches")),
      confirm: bool(input, "confirm"),
      ...dry(input),
    }),
  },
  {
    id: "run.select-winner",
    path: ["run", "select-winner"],
    aliases: [["select-winner"]],
    summary: "Pick the winning branch of a fork.",
    args: [
      { name: "fork_id", description: "Fork id." },
      { name: "winner_branch_id", description: "Winning branch id." },
    ],
    flags: [
      company,
      {
        name: "rationale",
        type: "string",
        valueName: "TEXT",
        required: true,
        description: "Why this branch won.",
      },
      confirm,
      dryRun,
    ],
    effect: "write",
    mutation: WRITE,
    output: "object",
    tool: "company_os_select_run_fork_winner",
    build: (input) => ({
      kind: "select_winner",
      companyId: str(input, "company-id"),
      forkId: arg(input, "fork_id"),
      winnerBranchId: arg(input, "winner_branch_id"),
      rationale: req(input, "rationale"),
      confirm: bool(input, "confirm"),
      ...dry(input),
    }),
  },
  launcherVerb(
    ["run", "dump"],
    "Print everything recorded about one run as JSON, straight from the database (source checkout).",
    ["run"],
    {
      usageLines: ["company-os run dump RUN_ID [--company ID] [--database-url URL]"],
    },
  ),

  // Work: approvals
  {
    id: "approval.list",
    path: ["approval", "list"],
    aliases: [["approvals"]],
    summary: "List the approval inbox.",
    flags: [
      company,
      {
        name: "status",
        type: "string",
        valueName: "STATUS",
        description: "Only approvals in this status, e.g. pending.",
      },
      limit(200),
      offset(10_000),
    ],
    effect: "read",
    output: "list",
    paging: "offset",
    tool: "company_os_list_approvals",
    examples: ["company-os approval list --status pending"],
    build: (input) => ({
      kind: "approval_list",
      companyId: str(input, "company-id"),
      status: str(input, "status"),
      limit: int(input, "limit"),
      offset: int(input, "offset"),
    }),
  },
  {
    id: "approval.show",
    path: ["approval", "show"],
    summary: "Show one approval: the proposed action, its digests, and the policy reason.",
    args: [approvalId],
    flags: [company],
    effect: "read",
    output: "object",
    tool: "company_os_show_approval",
    build: (input) => ({
      kind: "approval_show",
      companyId: str(input, "company-id"),
      approvalId: arg(input, "approval_id"),
    }),
  },
  ...(["approve", "reject"] as const).map((verb): CommandSpec => ({
    id: `approval.${verb}`,
    path: ["approval", verb],
    summary: verb === "approve" ? "Approve an approval request." : "Reject an approval request.",
    description:
      "The CLI refreshes the inbox first and binds your choice to the stored presentation, subject, and request digests. Read `approval show` first.",
    args: [approvalId],
    flags: [company, reason, confirm, dryRun],
    effect: "write",
    mutation: WRITE,
    output: "object",
    tool: "company_os_decide_approval",
    examples: [`company-os approval ${verb} APPROVAL_ID --reason "Checked the draft" --confirm`],
    build: (input) => ({
      kind: "approval_decide",
      companyId: str(input, "company-id"),
      approvalId: arg(input, "approval_id"),
      decision: verb === "approve" ? "approved" : "rejected",
      reason: str(input, "reason"),
      confirm: bool(input, "confirm"),
      ...dry(input),
    }),
  })),
  {
    id: "approval.decide",
    path: ["approval", "decide"],
    summary: "Record approved or rejected for an approval request.",
    args: [approvalId],
    flags: [
      company,
      {
        name: "decision",
        type: "enum",
        values: ["approved", "rejected"],
        required: true,
        description: "The decision.",
      },
      reason,
      confirm,
      dryRun,
    ],
    effect: "write",
    mutation: WRITE,
    output: "object",
    tool: "company_os_decide_approval",
    build: (input) => ({
      kind: "approval_decide",
      companyId: str(input, "company-id"),
      approvalId: arg(input, "approval_id"),
      decision: req(input, "decision") as "approved" | "rejected",
      reason: str(input, "reason"),
      confirm: bool(input, "confirm"),
      ...dry(input),
    }),
  },

  // Work: receipts and verification
  {
    id: "receipt.list",
    path: ["receipt", "list"],
    aliases: [["receipts"]],
    summary: "List receipts, newest first.",
    flags: [company, limit(500)],
    effect: "read",
    output: "list",
    tool: "company_os_list_receipts",
    build: (input) => ({
      kind: "receipt_list",
      companyId: str(input, "company-id"),
      limit: int(input, "limit"),
    }),
  },
  {
    id: "receipt.show",
    path: ["receipt", "show"],
    summary: "Show one receipt.",
    args: [receiptId],
    flags: [company],
    effect: "read",
    output: "object",
    tool: "company_os_show_receipt",
    build: (input) => ({
      kind: "receipt_show",
      companyId: str(input, "company-id"),
      receiptId: arg(input, "receipt_id"),
    }),
  },
  {
    id: "receipt.verify",
    path: ["receipt", "verify"],
    summary:
      "Check a receipt against its source. verification_supported=false means unverifiable, never verified.",
    args: [receiptId],
    flags: [company],
    effect: "read",
    output: "object",
    tool: "company_os_verify_receipt",
    build: (input) => ({
      kind: "receipt_verify",
      companyId: str(input, "company-id"),
      receiptId: arg(input, "receipt_id"),
    }),
  },
  {
    id: "verify.task",
    path: ["verify", "task"],
    summary: "Replay a task's lifecycle history against the live projection; exit 10 on drift.",
    args: [taskId],
    flags: [company],
    effect: "read",
    output: "object",
    tool: "company_os_verify_task",
    build: (input) => ({
      kind: "verify_task",
      companyId: str(input, "company-id"),
      taskId: arg(input, "task_id"),
    }),
  },
  {
    id: "verify.run",
    path: ["verify", "run"],
    summary: "Replay a run's history against the live projection; exit 10 on drift.",
    args: [runId],
    flags: [company],
    effect: "read",
    output: "object",
    tool: "company_os_verify_run",
    build: (input) => ({
      kind: "verify_run",
      companyId: str(input, "company-id"),
      runId: arg(input, "run_id"),
    }),
  },
  {
    id: "memory.search",
    path: ["memory", "search"],
    summary: "Search company memory.",
    args: [{ name: "query", description: "Search text.", optional: true }],
    flags: [
      company,
      { name: "scope", type: "string", valueName: "SCOPE", description: "Memory scope." },
      {
        name: "latest-only",
        type: "boolean",
        description: "Only the latest version of each entry.",
      },
      {
        name: "artifact-type",
        type: "string",
        valueName: "TYPE",
        description: "Only this artifact type.",
      },
    ],
    effect: "read",
    output: "list",
    tool: "company_os_search_memory",
    examples: ["company-os memory search pricing --latest-only"],
    build: (input) => ({
      kind: "memory_search",
      companyId: str(input, "company-id"),
      query: input.args.query?.trim() || undefined,
      scope: str(input, "scope"),
      latestOnly: bool(input, "latest-only"),
      artifactType: str(input, "artifact-type"),
    }),
  },

  // Reports
  utility("usage", "usage", "Usage report from the host."),
  utility("cost", "cost", "Cost report from the host."),
  utility("stats", "stats", "Operator statistics from the host."),
  utility("operator-status", "status", "The host's operator status utility."),
  {
    id: "context",
    path: ["context"],
    summary: "The host's context utility output for one run.",
    flags: [
      company,
      {
        name: "run-id",
        type: "string",
        valueName: "RUN_ID",
        required: true,
        description: "Run to inspect.",
        complete: "run",
      },
      limit(200),
    ],
    effect: "read",
    output: "object",
    tool: "company_os_operator_utility",
    build: (input) => ({
      kind: "utility",
      utility: "context",
      companyId: str(input, "company-id"),
      runId: req(input, "run-id"),
      limit: int(input, "limit"),
    }),
  },
  {
    id: "vocabulary",
    path: ["vocabulary"],
    aliases: [["operator-vocabulary"]],
    summary: "The host's operator verb vocabulary and each verb's disposition.",
    effect: "read",
    output: "object",
    tool: "company_os_operator_vocabulary",
    build: () => ({ kind: "vocabulary" }),
  },
  {
    id: "utilities",
    path: ["utilities"],
    aliases: [["operator-utilities"]],
    summary: "The operator utilities the host offers.",
    effect: "read",
    output: "object",
    tool: "company_os_operator_utilities",
    build: () => ({ kind: "utilities" }),
  },

  // Agents and MCP
  {
    id: "agent.setup",
    path: ["agent", "setup"],
    summary:
      "Connect one coding agent: register the Company OS MCP server and install the CLI skill.",
    description:
      "Writes the agent's MCP config (as `setup` does) and, for agents with a skills directory (claude-code, codex), a short SKILL.md generated from this CLI's spec. --status and --dry-run change nothing.",
    flags: [
      {
        name: "client",
        type: "enum",
        values: SETUP_AGENT_IDS,
        required: true,
        description: "The agent to connect.",
        complete: "client",
      },
      {
        name: "api-base",
        type: "string",
        valueName: "URL",
        description: "Company OS API origin (default http://127.0.0.1:3847).",
      },
      { name: "yes", type: "boolean", description: "Write without asking." },
      {
        name: "status",
        type: "boolean",
        description: "Report what is installed and what would change; write nothing.",
      },
      { name: "no-skill", type: "boolean", description: "Only register the MCP server." },
      dryRun,
    ],
    effect: "session",
    output: "object",
    examples: [
      "company-os agent setup --client claude-code --yes",
      "company-os agent setup --client codex --status",
    ],
    build: (input) => {
      const client = req(input, "client");
      if (!isSetupAgentId(client))
        throw new CliUsageError(`--client must be ${orList(SETUP_AGENT_IDS)}`, "agent setup");
      return {
        kind: "agent_setup",
        client,
        apiBase: str(input, "api-base"),
        yes: bool(input, "yes"),
        dryRun: bool(input, "dry-run"),
        status: bool(input, "status"),
        skill: !bool(input, "no-skill"),
      };
    },
  },
  {
    id: "agent.skill",
    path: ["agent", "skill"],
    summary:
      "Print the Company OS CLI skill (SKILL.md) for any agent that reads skills or rules files.",
    effect: "local",
    output: "text",
    build: () => ({ kind: "agent_skill" }),
  },
  {
    id: "setup",
    path: ["setup"],
    summary: "Register company-os with every detected coding agent (guided on a terminal).",
    flags: [
      {
        name: "agents",
        type: "string",
        valueName: "LIST",
        description: `detected, all, or a comma list of ${SETUP_AGENT_IDS.join(", ")}.`,
      },
      { name: "api-base", type: "string", valueName: "URL", description: "Company OS API origin." },
      {
        name: "hsmii-home",
        type: "string",
        valueName: "PATH",
        description: "Install home holding the host binding.",
      },
      { name: "yes", type: "boolean", description: "Write without asking." },
      dryRun,
    ],
    effect: "session",
    output: "object",
    build: (input) => ({
      kind: "setup",
      agents: str(input, "agents"),
      apiBase: str(input, "api-base"),
      authHome: str(input, "hsmii-home"),
      yes: bool(input, "yes"),
      dryRun: bool(input, "dry-run"),
    }),
  },
  {
    id: "connect",
    path: ["connect"],
    summary:
      "Configure one MCP client for this host, starting the local companion unless --no-start.",
    args: [
      { name: "host", description: `One of ${COMPANY_OS_HOSTS.join(", ")}.`, complete: "host" },
    ],
    flags: [
      {
        name: "project-dir",
        type: "string",
        valueName: "PATH",
        description: "Project to configure.",
        complete: "file",
      },
      { name: "api-base", type: "string", valueName: "URL", description: "Company OS API origin." },
      {
        name: "install-dir",
        type: "string",
        valueName: "PATH",
        description: "Companion install directory.",
        complete: "file",
      },
      {
        name: "installer",
        type: "string",
        valueName: "PATH",
        description: "Installer to run.",
        complete: "file",
      },
      { name: "no-start", type: "boolean", description: "Generate the host config only." },
      { name: "open", type: "boolean", description: "Open the Console in a browser afterwards." },
      { name: "no-open", type: "boolean", description: "Never open a browser (default)." },
    ],
    effect: "session",
    output: "object",
    build: (input) => {
      const host = arg(input, "host").toLowerCase();
      if (!isCompanyOsHost(host)) {
        throw new CliUsageError(
          `connect host must be one of ${COMPANY_OS_HOSTS.join(", ")}`,
          "connect",
        );
      }
      return {
        kind: "connect",
        host,
        projectDir: str(input, "project-dir"),
        apiBase: str(input, "api-base"),
        installDir: str(input, "install-dir"),
        installer: str(input, "installer"),
        start: !bool(input, "no-start"),
        // `connect` is a harness-first command. Keep the optional Console
        // available, but never surprise the operator by leaving their terminal
        // for a browser unless they explicitly request it.
        openBrowser: bool(input, "open") && !bool(input, "no-open"),
      };
    },
  },
  {
    id: "connect.omp",
    path: ["connect", "omp"],
    summary: "Fresh CLI session, read-only MCP probe, OMP profile, and doctor.",
    flags: [
      {
        name: "agent-dir",
        type: "string",
        valueName: "PATH",
        description: "OMP agent directory.",
        complete: "file",
      },
    ],
    effect: "session",
    output: "object",
    build: (input) => ({ kind: "connect_omp", agentDir: str(input, "agent-dir") }),
  },
  {
    id: "mcp",
    path: ["mcp"],
    summary: "MCP health, the tools this session exposes, governed connectors, and stdio serving.",
    effect: "read",
    output: "object",
    passthrough: true,
    usageLines: [
      "company-os mcp [status] [--company-id ID] [--json]",
      "company-os mcp doctor [--client omp] [--json]",
      "company-os mcp tools [--search QUERY] [--json|--table|--quiet]",
      "company-os mcp connect CLIENT [options]",
      "company-os mcp connectors list|show ID|resources ID|prompts ID",
      "company-os mcp connectors enable|disable ID --confirm [--idempotency-key KEY]",
      "company-os mcp serve --stdio",
      "Run `company-os mcp --help` for the MCP sub-CLI's own help.",
    ],
    build: (input) => ({ kind: "mcp", command: parseMcpArgs(input.tokens) }),
  },
  {
    id: "action",
    path: ["action"],
    summary: "The fixed, allow-listed action catalog for model-driven callers.",
    effect: "write",
    output: "object",
    passthrough: true,
    usageLines: [
      "company-os action list",
      "company-os action invoke cockpit.refresh|workspace.start",
      "company-os action invoke command.dispatch --operation ID [--company-id ID] [--confirm] [-- ARGS]",
    ],
    build: (input) => ({ kind: "action", args: input.tokens }),
  },
  {
    id: "chat",
    path: ["chat"],
    summary: "Chat with the authenticated host in this terminal.",
    description:
      "From a source checkout, `company-os chat` opens the host-governed OMP terminal UI instead.",
    flags: [
      {
        name: "thread-id",
        type: "string",
        valueName: "ID",
        description: "Resume this hosted thread.",
      },
    ],
    effect: "session",
    output: "text",
    build: (input) => ({ kind: "chat", threadId: str(input, "thread-id") }),
  },

  // Local stack (handed to the launcher)
  launcherVerb(
    ["stack", "status"],
    "Print the workspace URL when the API, runtime, and Workspace are healthy.",
    ["status"],
  ),
  launcherVerb(["stack", "up"], "Start or reuse the local workspace.", ["up"], {
    aliases: [["up"]],
    usageLines: ["company-os up [--no-open] [--force-restart] [--smoke]"],
  }),
  launcherVerb(["stack", "down"], "Stop local services started from this checkout.", ["down"], {
    aliases: [["down"], ["stop"]],
  }),
  launcherVerb(
    ["stack", "install"],
    "Install or reinstall the local stack (install.sh).",
    ["install"],
    { aliases: [["install"]] },
  ),
  launcherVerb(["stack", "upgrade"], "Upgrade the local stack.", ["upgrade"], {
    aliases: [["upgrade"]],
  }),
  launcherVerb(["stack", "rollback"], "Restore the previous stack and desktop.", ["rollback"], {
    aliases: [["rollback"]],
  }),
  launcherVerb(["stack", "uninstall"], "Stop the stack and keep data volumes.", ["uninstall"], {
    aliases: [["uninstall"]],
  }),
  launcherVerb(
    ["stack", "purge"],
    "Remove the stack, data volumes, desktop app, and config.",
    ["purge"],
    { aliases: [["purge"]] },
  ),
  launcherVerb(["desktop"], "Start or reuse Company OS through the Zeron desktop app.", [
    "desktop",
  ]),
  launcherVerb(["tui"], "Open the Zeron terminal projection.", ["tui"]),
  launcherVerb(["map"], "Measure source lines, tests, and recent edits as JSON.", ["map"]),
  launcherVerb(["pack"], "Offline pack tooling: validate, preview, test, export.", ["pack"]),
  launcherVerb(["registry"], "Command-registry policy and validation (needs cargo).", ["registry"]),
  launcherVerb(["external-runner"], "Drive an external runner lane.", ["external-runner"]),

  // Machine interface
  {
    id: "schema",
    path: ["schema"],
    summary:
      "Print this CLI's command tree, flags, effects, and exit codes as versioned JSON. Works offline.",
    args: [
      {
        name: "command",
        description: "Limit to one command path, e.g. `task run`.",
        optional: true,
      },
    ],
    effect: "local",
    output: "object",
    passthrough: true,
    examples: ["company-os schema", "company-os schema task run"],
    build: (input) => ({ kind: "schema", ...(input.tokens.length ? { topic: input.tokens } : {}) }),
  },
  {
    id: "api",
    path: ["api"],
    summary: "Call any host API path with this session's credentials. Mutations need --confirm.",
    description:
      "The escape hatch for routes without a command. The path must start with /api/. GET is the default method; any other method is a mutation and follows --confirm and --dry-run like every other write.",
    args: [
      {
        name: "method_or_path",
        description: "GET, POST, PUT, PATCH, or DELETE, or the path for a GET.",
      },
      {
        name: "path",
        description: "API path, e.g. /api/company/companies/ID/tasks.",
        optional: true,
      },
    ],
    flags: [
      {
        name: "query",
        type: "map",
        valueName: "KEY=VALUE",
        description: "Query parameter (repeatable).",
      },
      {
        name: "field",
        short: "f",
        type: "map",
        valueName: "KEY=VALUE",
        description: "String field of the JSON body (repeatable).",
      },
      {
        name: "input",
        type: "string",
        valueName: "FILE|-",
        description: "JSON body from a file or stdin; --field values are merged over it.",
        complete: "file",
      },
      idempotencyKey(),
      confirm,
      dryRun,
    ],
    effect: "write",
    mutation: { ...WRITE, idempotency: "optional" },
    output: "object",
    examples: [
      "company-os api /api/company/operator-vocabulary",
      "company-os api GET /api/company/companies/ID/tasks --query state=open",
      "company-os api POST /api/company/companies/ID/tasks -f title=Draft --dry-run",
    ],
    build: (input) => {
      const methods: readonly HttpMethod[] = ["GET", "POST", "PUT", "PATCH", "DELETE"];
      const first = arg(input, "method_or_path");
      const second = input.args.path;
      const method = (second === undefined ? "GET" : first.toUpperCase()) as HttpMethod;
      if (!methods.includes(method))
        throw new CliUsageError(`api method must be ${orList(methods)}`, "api");
      const path = validateApiPath(second ?? first);
      const fields = (input.values.field as Record<string, string> | undefined) ?? {};
      const inputFile = str(input, "input");
      if (method === "GET" && (Object.keys(fields).length > 0 || inputFile !== undefined)) {
        throw new CliUsageError("GET takes no body; use --query for parameters", "api");
      }
      return {
        kind: "api",
        method,
        path,
        query: (input.values.query as Record<string, string> | undefined) ?? {},
        fields,
        ...(inputFile !== undefined ? { input: inputFile } : {}),
        confirm: bool(input, "confirm"),
        ...dry(input),
        ...optionalKey(input),
      };
    },
  },
  {
    id: "completion",
    path: ["completion"],
    aliases: [["completions"]],
    summary:
      "Print a shell completion script (bash, zsh, or fish). Ids complete from the host, cached.",
    args: [{ name: "shell", description: "bash, zsh, or fish.", complete: "shell" }],
    effect: "local",
    output: "text",
    examples: [
      'company-os completion zsh > "${fpath[1]}/_company-os"',
      "company-os completion bash > ~/.local/share/bash-completion/completions/company-os",
      "company-os completion fish > ~/.config/fish/completions/company-os.fish",
    ],
    build: (input) => {
      const shell = arg(input, "shell").toLowerCase();
      if (shell !== "zsh" && shell !== "bash" && shell !== "fish") {
        throw new CliUsageError("completion shell must be bash, zsh, or fish", "completion");
      }
      return { kind: "completions", shell: shell as CompletionShell };
    },
  },
  {
    id: "__complete",
    path: ["__complete"],
    summary:
      "Shell completion candidates for the words typed so far. Silent on failure; never prompts.",
    effect: "read",
    output: "text",
    hidden: true,
    passthrough: true,
    build: (input) => ({ kind: "complete", words: input.tokens }),
  },
  {
    id: "help",
    path: ["help"],
    summary: "Help for a command. `help --json` prints the same as `schema`.",
    args: [{ name: "command", description: "Command path.", optional: true }],
    effect: "local",
    output: "text",
    passthrough: true,
    build: (input) =>
      input.tokens.length ? { kind: "help", topic: input.tokens } : { kind: "help" },
  },
];

export function orList(values: readonly string[]): string {
  if (values.length <= 1) return values.join("");
  if (values.length === 2) return `${values[0]} or ${values[1]}`;
  return `${values.slice(0, -1).join(", ")}, or ${values[values.length - 1]}`;
}

export function commandById(id: string): CommandSpec | undefined {
  return COMMANDS.find((command) => command.id === id);
}
