import { parseSentinelReputation, type ReputationSnapshot } from "@/app/lib/sentinel-reputation";
import { spawn, spawnSync, type SpawnSyncReturns } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { join, resolve } from "node:path";
import { tmpdir } from "node:os";

import { NextResponse } from "next/server";

import { unauthorizedResponse, verifyOperatorToken } from "@/app/lib/auth";
import {
  beadsMutationReceipt,
  failingGateNames,
  forbiddenIdentityKey,
  resolveBeadsPrincipalSession,
  type PrincipalSessionRef,
  type SessionValidation,
} from "@/app/lib/beads-governance";
import { companyOsServerFetch, withCompanyOsPrincipal } from "@/app/lib/company-os-server-auth";
import { resolveCompanyPrincipalSession } from "@/app/lib/human-session";
import { readKnownValue } from "@/app/lib/known-value";
import { normalizeCompanyId } from "@/app/lib/proxy-safety";
import {
  isBooleanValue,
  isNumberValue,
  isRecordValue,
  isStringValue,
  type JsonObject,
  type JsonValue,
} from "@/app/lib/json-value";
import {
  GRAPH_EXPORT_ITEM_LIMIT,
  graphTruncationNotice,
  summarizeGraphTruncation,
  type GraphTruncation,
} from "@/app/lib/beads-graph-truncation";
import { mapWithConcurrency, resolveTtlMs, SingleflightCache } from "@/app/lib/command-cache";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const COMPANY_OS_UPSTREAM = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(
  /\/+$/,
  "",
);

const COMMAND_TIMEOUT_MS = 5_000;
const MAX_OUTPUT_BYTES = 768 * 1024;
const MAX_ERROR_CHARS = 2_000;
const MAX_REPUTATION_CANDIDATES = 12;
const MAX_GRAPH_EXPORT_ITEMS = GRAPH_EXPORT_ITEM_LIMIT;
// Wide modes fan out to two dozen subprocesses; running them all at once trades
// one bottleneck for another.
const BEADS_COMMAND_CONCURRENCY = 6;
const BEADS_COMMAND_CACHE_DEFAULT_MS = 10_000;

type JsonCommandResult = {
  ok: boolean;
  command: string;
  duration_ms: number;
  status?: number | null;
  data?: unknown;
  error?: string;
  stderr?: string;
  raw?: string;
};

type CommandSpec = {
  key: string;
  label: string;
  area: "core" | "graph" | "planning" | "labels" | "history" | "forecast" | "exports" | "system";
  command: string;
  args: string[];
  required?: boolean;
  okStatuses?: number[];
};

type BeadCandidate = {
  id: string;
  title?: string;
};

type GraphNode = {
  id: string;
  label: string;
  attributes: Record<string, string>;
};

type GraphEdge = {
  from: string;
  to: string;
  relation: string;
  attributes: Record<string, string>;
};

type GraphProjection = {
  source: "bv-robot-graph" | "fallback";
  nodes: GraphNode[];
  edges: GraphEdge[];
  truncation: GraphTruncation;
  density?: number;
  topological_order?: string[];
  metric_summary?: Record<string, string | number | boolean | string[]>;
};

type BeadsRuntimeCompatibility = {
  installed_version: string | null;
  raw_version: string | null;
  reference_version: string;
  reference_commit: string;
  command_contract_version: string;
  available_upstream_commands: string[];
  missing_upstream_commands: string[];
  upgrade_recommended: boolean;
  notes: string[];
};

type BeadsActionResult = JsonCommandResult & {
  action: string;
};

const BEAD_ID_RE = /^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$/;
const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const MAX_ACTION_BODY_BYTES = 32 * 1024;
const UPSTREAM_BR_REFERENCE = {
  version: "0.2.16",
  commit: "24983391",
  contract: "br.capabilities.v1",
};
const UPSTREAM_BR_COMMANDS = [
  "capabilities",
  "coordination",
  "gate",
  "robot-docs",
  "scheduler",
] as const;

const COMMAND_SPECS: CommandSpec[] = [
  {
    key: "ready",
    label: "Ready ledger",
    area: "core",
    command: "br",
    args: ["ready", "--json"],
    required: true,
  },
  {
    key: "brCapabilities",
    label: "Upstream capabilities",
    area: "system",
    command: "br",
    args: ["capabilities", "--format", "json"],
  },
  {
    key: "brRobotDocs",
    label: "Upstream robot docs",
    area: "system",
    command: "br",
    args: ["robot-docs", "guide", "--format", "json"],
  },
  {
    key: "coordination",
    label: "Coordination status",
    area: "planning",
    command: "br",
    args: ["coordination", "status", "--json"],
  },
  {
    key: "scheduler",
    label: "Scheduler evidence",
    area: "planning",
    command: "br",
    args: ["scheduler", "--json", "--limit", "10"],
  },
  {
    key: "blocked",
    label: "Blocked work",
    area: "planning",
    command: "br",
    args: ["blocked", "--json"],
  },
  {
    key: "recentlyClosed",
    label: "Recently closed",
    area: "planning",
    command: "br",
    args: ["list", "--status", "closed", "--sort", "updated_at", "--limit", "25", "--json"],
  },
  {
    key: "docs",
    label: "Robot docs",
    area: "system",
    command: "bv",
    args: ["-robot-docs", "commands"],
  },
  { key: "schema", label: "Robot schema", area: "system", command: "bv", args: ["-robot-schema"] },
  {
    key: "next",
    label: "Next bead",
    area: "core",
    command: "bv",
    args: ["-robot-next", "-format", "json"],
    required: true,
  },
  {
    key: "triage",
    label: "Unified triage",
    area: "core",
    command: "bv",
    args: ["-robot-triage", "-format", "json"],
    required: true,
  },
  {
    key: "triageByLabel",
    label: "Triage by label",
    area: "labels",
    command: "bv",
    args: ["-robot-triage-by-label", "-format", "json"],
  },
  {
    key: "triageByTrack",
    label: "Triage by track",
    area: "planning",
    command: "bv",
    args: ["-robot-triage-by-track", "-format", "json"],
  },
  {
    key: "graph",
    label: "Dependency graph",
    area: "graph",
    command: "bv",
    args: ["-robot-graph", "-format", "json"],
  },
  {
    key: "insights",
    label: "Graph insights",
    area: "graph",
    command: "bv",
    args: ["-robot-insights", "-format", "json"],
  },
  {
    key: "plan",
    label: "Execution plan",
    area: "planning",
    command: "bv",
    args: ["-robot-plan", "-format", "json"],
  },
  {
    key: "priority",
    label: "Priority analysis",
    area: "planning",
    command: "bv",
    args: ["-robot-priority", "-format", "json"],
  },
  {
    key: "suggest",
    label: "Smart suggestions",
    area: "planning",
    command: "bv",
    args: ["-robot-suggest", "-format", "json"],
  },
  {
    key: "alerts",
    label: "Alerts",
    area: "planning",
    command: "bv",
    args: ["-robot-alerts", "-format", "json"],
  },
  {
    key: "labelHealth",
    label: "Label health",
    area: "labels",
    command: "bv",
    args: ["-robot-label-health", "-format", "json"],
  },
  {
    key: "labelFlow",
    label: "Label flow",
    area: "labels",
    command: "bv",
    args: ["-robot-label-flow", "-format", "json"],
  },
  {
    key: "labelAttention",
    label: "Label attention",
    area: "labels",
    command: "bv",
    args: ["-robot-label-attention", "-format", "json"],
  },
  {
    key: "history",
    label: "Git history",
    area: "history",
    command: "bv",
    args: ["-robot-history", "-format", "json"],
  },
  {
    key: "orphans",
    label: "Orphan commits",
    area: "history",
    command: "bv",
    args: ["-robot-orphans", "-format", "json"],
  },
  {
    key: "drift",
    label: "Baseline drift",
    area: "history",
    command: "bv",
    args: ["-check-drift", "-robot-drift", "-format", "json"],
    okStatuses: [0, 1, 2],
  },
  {
    key: "fileHotspots",
    label: "File hotspots",
    area: "history",
    command: "bv",
    args: ["-robot-file-hotspots", "-format", "json"],
  },
  {
    key: "forecast",
    label: "Forecast",
    area: "forecast",
    command: "bv",
    args: ["-robot-forecast", "all", "-format", "json"],
  },
  {
    key: "capacity",
    label: "Capacity",
    area: "forecast",
    command: "bv",
    args: ["-robot-capacity", "-format", "json"],
  },
  {
    key: "sprints",
    label: "Sprints",
    area: "forecast",
    command: "bv",
    args: ["-robot-sprint-list", "-format", "json"],
  },
  {
    key: "metrics",
    label: "Runtime metrics",
    area: "system",
    command: "bv",
    args: ["-robot-metrics", "-format", "json"],
  },
];

const CORE_COMMAND_KEYS = ["ready", "next", "triage", "metrics"] as const;
const GRAPH_COMMAND_KEYS = ["ready", "next", "triage", "graph", "insights"] as const;
const MODE_COMMAND_KEYS = {
  fast: CORE_COMMAND_KEYS,
  graph: GRAPH_COMMAND_KEYS,
  planning: [
    "ready",
    "next",
    "triage",
    "scheduler",
    "coordination",
    "plan",
    "priority",
    "suggest",
    "triageByTrack",
    "alerts",
  ],
  // The Agent work page: who holds what, what is ready, blocked, and just closed.
  agents: ["coordination", "ready", "blocked", "recentlyClosed"],
  labels: ["triageByLabel", "labelHealth", "labelFlow", "labelAttention"],
  history: ["history", "orphans", "drift", "fileHotspots"],
  forecast: ["forecast", "capacity", "sprints"],
  system: ["brCapabilities", "brRobotDocs", "docs", "schema", "metrics"],
  full: COMMAND_SPECS.map((spec) => spec.key),
} satisfies Record<string, readonly string[]>;

// Contract anchors for older surface tests:
// br", ["ready", "--json"] / bv", ["-robot-next"] / bv", ["-robot-triage"] / bv", ["-robot-graph"]

function repoRootFromCwd(): string {
  const cwd = process.cwd();
  if (existsSync(resolve(cwd, ".beads")) || existsSync(resolve(cwd, "scripts", "company-os-up.sh")))
    return cwd;

  const parent = resolve(cwd, "..", "..");
  if (
    existsSync(resolve(parent, ".beads")) ||
    existsSync(resolve(parent, "scripts", "company-os-up.sh"))
  ) {
    return parent;
  }

  return cwd;
}

function truncate(value: string, maxChars = MAX_ERROR_CHARS): string {
  return value.length > maxChars ? `${value.slice(0, maxChars)}...` : value;
}

// Raw process outcome, shared by the sync path (mutations) and the async path
// (reads). Both shape their results through the same functions below so the two
// cannot drift apart.
type RawCommandOutcome = {
  status: number | null;
  stdout: string;
  stderr: string;
  error: Error | null;
};

function interpretJsonOutcome(
  display: string,
  duration_ms: number,
  outcome: RawCommandOutcome,
  okStatuses: number[],
): JsonCommandResult {
  const { stdout, stderr } = outcome;

  if (outcome.error) {
    return {
      ok: false,
      command: display,
      duration_ms,
      status: outcome.status,
      error: outcome.error.message,
      stderr: truncate(stderr),
    };
  }

  if (!okStatuses.includes(outcome.status ?? -1)) {
    return {
      ok: false,
      command: display,
      duration_ms,
      status: outcome.status,
      error: `command exited with status ${outcome.status}`,
      stderr: truncate(stderr),
      raw: truncate(stdout),
    };
  }

  try {
    return {
      ok: true,
      command: display,
      duration_ms,
      status: outcome.status,
      data: stdout.trim() ? JSON.parse(stdout) : null,
      stderr: stderr.trim() ? truncate(stderr) : undefined,
    };
  } catch (error) {
    return {
      ok: false,
      command: display,
      duration_ms,
      status: outcome.status,
      error: error instanceof Error ? error.message : "failed to parse JSON output",
      stderr: truncate(stderr),
      raw: truncate(stdout),
    };
  }
}

function interpretTextOutcome(
  display: string,
  duration_ms: number,
  outcome: RawCommandOutcome,
  okStatuses: number[],
): JsonCommandResult {
  const { stdout, stderr } = outcome;

  if (outcome.error) {
    return {
      ok: false,
      command: display,
      duration_ms,
      status: outcome.status,
      error: outcome.error.message,
      stderr: truncate(stderr),
    };
  }
  if (!okStatuses.includes(outcome.status ?? -1)) {
    return {
      ok: false,
      command: display,
      duration_ms,
      status: outcome.status,
      error: `command exited with status ${outcome.status}`,
      stderr: truncate(stderr),
      raw: truncate(stdout),
    };
  }

  return {
    ok: true,
    command: display,
    duration_ms,
    status: outcome.status,
    raw: truncate(stdout, 24_000),
    stderr: stderr.trim() ? truncate(stderr) : undefined,
  };
}

// The utf8 encoding passed at every call site is what makes these strings, so
// the typed parameter carries that instead of asserting it later.
function syncOutcome(result: SpawnSyncReturns<string>): RawCommandOutcome {
  return {
    status: result.status,
    stdout: result.stdout ?? "",
    stderr: result.stderr ?? "",
    error: result.error ?? null,
  };
}

// Async twin of spawnSync's capture semantics: same timeout, same output cap,
// same "an error field wins over an exit status" ordering.
function spawnCapture(command: string, args: string[], cwd: string): Promise<RawCommandOutcome> {
  return new Promise((settle) => {
    let stdout = "";
    let stderr = "";
    let stdoutBytes = 0;
    let overflowError: Error | null = null;
    let done = false;
    let timer: ReturnType<typeof setTimeout> | undefined;

    const finish = (outcome: RawCommandOutcome) => {
      if (done) return;
      done = true;
      if (timer) clearTimeout(timer);
      settle(outcome);
    };

    let child: ReturnType<typeof spawn>;
    try {
      child = spawn(command, args, { cwd });
    } catch (error) {
      finish({
        status: null,
        stdout: "",
        stderr: "",
        error: error instanceof Error ? error : new Error(String(error)),
      });
      return;
    }

    timer = setTimeout(() => {
      child.kill("SIGTERM");
      finish({
        status: null,
        stdout,
        stderr,
        error: new Error(`command timed out after ${COMMAND_TIMEOUT_MS}ms`),
      });
    }, COMMAND_TIMEOUT_MS);

    child.stdout?.setEncoding("utf8");
    child.stderr?.setEncoding("utf8");
    child.stdout?.on("data", (chunk: string) => {
      stdoutBytes += Buffer.byteLength(chunk, "utf8");
      if (stdoutBytes > MAX_OUTPUT_BYTES) {
        overflowError ??= new Error(`command output exceeded ${MAX_OUTPUT_BYTES} bytes`);
        child.kill("SIGTERM");
        return;
      }
      stdout += chunk;
    });
    child.stderr?.on("data", (chunk: string) => {
      stderr += chunk;
    });
    child.on("error", (error) => finish({ status: null, stdout, stderr, error }));
    child.on("close", (code) => finish({ status: code, stdout, stderr, error: overflowError }));
  });
}

const beadsCommandCache = new SingleflightCache({
  ttlMs: resolveTtlMs(process.env.HSM_BEADS_VIEWER_CACHE_MS, BEADS_COMMAND_CACHE_DEFAULT_MS),
});

// Everything the result depends on: where it ran, the exact argv, and which
// exit statuses count as success.
function commandCacheKey(
  cwd: string,
  command: string,
  args: string[],
  okStatuses: number[],
): string {
  return JSON.stringify([cwd, command, args, okStatuses]);
}

function parseJsonCommand(
  command: string,
  args: string[],
  cwd: string,
  okStatuses = [0],
): JsonCommandResult {
  const started = Date.now();
  const display = [command, ...args].join(" ");
  const result = spawnSync(command, args, {
    cwd,
    encoding: "utf8",
    maxBuffer: MAX_OUTPUT_BYTES,
    timeout: COMMAND_TIMEOUT_MS,
  });
  return interpretJsonOutcome(display, Date.now() - started, syncOutcome(result), okStatuses);
}

async function readJsonCommand(
  command: string,
  args: string[],
  cwd: string,
  okStatuses = [0],
): Promise<JsonCommandResult> {
  return beadsCommandCache.run(commandCacheKey(cwd, command, args, okStatuses), async () => {
    const started = Date.now();
    const outcome = await spawnCapture(command, args, cwd);
    return interpretJsonOutcome(
      [command, ...args].join(" "),
      Date.now() - started,
      outcome,
      okStatuses,
    );
  });
}

async function readTextCommand(
  command: string,
  args: string[],
  cwd: string,
  okStatuses = [0],
): Promise<JsonCommandResult> {
  return beadsCommandCache.run(commandCacheKey(cwd, command, args, okStatuses), async () => {
    const started = Date.now();
    const outcome = await spawnCapture(command, args, cwd);
    return interpretTextOutcome(
      [command, ...args].join(" "),
      Date.now() - started,
      outcome,
      okStatuses,
    );
  });
}

function parseSemver(raw: string | null | undefined): [number, number, number] | null {
  const match = raw?.match(/(\d+)\.(\d+)\.(\d+)/);
  if (!match) return null;
  return [Number(match[1]), Number(match[2]), Number(match[3])];
}

function semverLt(left: string | null, right: string): boolean {
  const a = parseSemver(left);
  const b = parseSemver(right);
  if (!a || !b) return true;
  for (let i = 0; i < 3; i += 1) {
    if (a[i] !== b[i]) return a[i] < b[i];
  }
  return false;
}

function brCommandAvailable(helpText: string, command: string): boolean {
  return new RegExp(`(^|\\s)${command.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}(\\s|$)`, "m").test(
    helpText,
  );
}

async function detectBeadsRuntime(cwd: string): Promise<BeadsRuntimeCompatibility> {
  const [versionResult, helpResult] = await Promise.all([
    readTextCommand("br", ["--version"], cwd),
    readTextCommand("br", ["--help"], cwd),
  ]);
  const rawVersion = versionResult.ok ? (versionResult.raw ?? "").trim() : null;
  const installedVersion = parseSemver(rawVersion)?.join(".") ?? null;
  const helpText = helpResult.ok ? (helpResult.raw ?? "") : "";
  const available = UPSTREAM_BR_COMMANDS.filter((command) => brCommandAvailable(helpText, command));
  const missing = UPSTREAM_BR_COMMANDS.filter((command) => !available.includes(command));
  const notes = [
    "Company OS uses a bounded API wrapper and auto-detects upstream-only br commands.",
    missing.length
      ? `Upgrade br to ${UPSTREAM_BR_REFERENCE.version}+ to enable: ${missing.join(", ")}.`
      : "Installed br exposes the upstream robot-oriented command set.",
  ];

  return {
    installed_version: installedVersion,
    raw_version: rawVersion,
    reference_version: UPSTREAM_BR_REFERENCE.version,
    reference_commit: UPSTREAM_BR_REFERENCE.commit,
    command_contract_version: UPSTREAM_BR_REFERENCE.contract,
    available_upstream_commands: available,
    missing_upstream_commands: missing,
    upgrade_recommended:
      semverLt(installedVersion, UPSTREAM_BR_REFERENCE.version) || missing.length > 0,
    notes,
  };
}

function actionString(payload: JsonObject, key: string, max = 1000): string | null {
  const value = payload[key];
  if (!isStringValue(value)) return null;
  const trimmed = value.trim();
  return trimmed ? trimmed.slice(0, max) : null;
}

function actionBool(payload: JsonObject, key: string): boolean {
  return payload[key] === true;
}

function actionId(payload: JsonObject, key = "id"): string | null {
  const value = actionString(payload, key, 128);
  return value && BEAD_ID_RE.test(value) ? value : null;
}

function actionTaskId(payload: JsonObject): string | null {
  const value = actionString(payload, "task_id", 36);
  return value && UUID_RE.test(value) ? value : null;
}

function actionPriority(payload: JsonObject): string | null {
  const value = payload.priority;
  if (isNumberValue(value) && Number.isInteger(value) && value >= 0 && value <= 4)
    return String(value);
  if (!isStringValue(value)) return null;
  const trimmed = value.trim().toUpperCase();
  if (/^P?[0-4]$/.test(trimmed)) return trimmed.replace(/^P/, "");
  return null;
}

function buildBeadsAction(
  payload: JsonObject,
  actor: string,
): { action: string; command: string; args: string[] } | { error: string } {
  const action = actionString(payload, "action", 64);
  if (!action) return { error: "missing action" };
  // `actor` is the authenticated Company OS principal resolved by the POST
  // handler. Payload-supplied identities are rejected before this point.
  const jsonActorArgs = ["--actor", actor, "--json"];
  const id = actionId(payload);
  const governed = (args: string[]) => ({
    action,
    command: process.execPath,
    args: [resolve(repoRootFromCwd(), "scripts/br-governed.mjs"), ...args],
  });
  const rankingDoctor = () => ({
    action,
    command: process.execPath,
    args: [resolve(repoRootFromCwd(), "scripts/verify-beads-ranking-consistency.mjs")],
  });

  if (
    [
      "claim",
      "close",
      "reopen",
      "update",
      "add_dependency",
      "add_comment",
      "defer",
      "undefer",
      "gate_list",
      "gate_report",
    ].includes(action) &&
    !id
  ) {
    return { error: "valid bead id is required" };
  }

  switch (action) {
    case "create": {
      const title = actionString(payload, "title", 240);
      if (!title) return { error: "title is required" };
      const args = ["create", title, ...jsonActorArgs];
      const type = actionString(payload, "issue_type", 40);
      const description = actionString(payload, "description", 4000);
      const labels = actionString(payload, "labels", 500);
      const priority = actionPriority(payload);
      if (type) args.push("--type", type);
      if (description) args.push("--description", description);
      if (labels) args.push("--labels", labels);
      if (priority) args.push("--priority", priority);
      return governed(args);
    }
    case "claim":
      return governed(["update", id!, "--claim", ...jsonActorArgs]);
    case "close": {
      const args = ["close", id!, ...jsonActorArgs];
      const reason = actionString(payload, "reason", 1000);
      if (reason) args.push("--reason", reason);
      if (actionBool(payload, "force")) args.push("--force");
      return governed(args);
    }
    case "reopen": {
      const args = ["reopen", id!, ...jsonActorArgs];
      const reason = actionString(payload, "reason", 1000);
      if (reason) args.push("--reason", reason);
      return governed(args);
    }
    case "update": {
      const args = ["update", id!, ...jsonActorArgs];
      const title = actionString(payload, "title", 240);
      const description = actionString(payload, "description", 4000);
      const status = actionString(payload, "status", 40);
      const labels = actionString(payload, "labels", 500);
      const priority = actionPriority(payload);
      if (title) args.push("--title", title);
      if (description) args.push("--description", description);
      if (status) args.push("--status", status);
      if (priority) args.push("--priority", priority);
      if (labels != null) args.push("--set-labels", labels);
      if (args.length === 6) return { error: "update needs at least one field" };
      return governed(args);
    }
    case "add_dependency": {
      const dependsOn = actionId(payload, "depends_on");
      if (!dependsOn) return { error: "valid depends_on bead id is required" };
      const depType = actionString(payload, "dep_type", 40) ?? "blocks";
      return governed(["dep", "add", id!, dependsOn, "--type", depType, ...jsonActorArgs]);
    }
    case "add_comment": {
      const comment = actionString(payload, "comment", 4000);
      if (!comment) return { error: "comment is required" };
      return governed(["comments", "add", id!, "--message", comment, ...jsonActorArgs]);
    }
    case "defer": {
      const until = actionString(payload, "until", 120);
      if (!until) return { error: "until is required" };
      return governed(["defer", id!, "--until", until, ...jsonActorArgs]);
    }
    case "undefer":
      return governed(["undefer", id!, ...jsonActorArgs]);
    case "gate_list":
      return governed(["gate", "list", id!, "--robot", "--actor", actor]);
    case "gate_report": {
      const gate = actionString(payload, "gate", 80);
      const provider = actionString(payload, "provider", 80) ?? actor;
      const status = actionString(payload, "status", 16);
      const note = actionString(payload, "note", 1000);
      if (!gate) return { error: "gate is required" };
      if (status !== "pass" && status !== "fail")
        return { error: "gate status must be pass or fail" };
      const args = [
        "gate",
        "report",
        id!,
        "--gate",
        gate,
        "--provider",
        provider,
        "--status",
        status,
        "--robot",
        "--actor",
        actor,
      ];
      if (note) args.push("--note", note);
      return governed(args);
    }
    case "doctor":
      return rankingDoctor();
    case "sync_status":
      return governed(["sync", "--status", ...jsonActorArgs]);
    case "sync_flush":
      return governed(["sync", "--flush-only", ...jsonActorArgs]);
    case "sync_import":
      return governed(["sync", "--import-only", ...jsonActorArgs]);
    default:
      return { error: `unsupported action: ${action}` };
  }
}

function runBeadsAction(
  cwd: string,
  spec: { action: string; command: string; args: string[] },
): BeadsActionResult {
  return { ...parseJsonCommand(spec.command, spec.args, cwd), action: spec.action };
}

/** Validate the HttpOnly principal session against Company OS (fail closed). */
async function validatePrincipalSession(session: PrincipalSessionRef): Promise<SessionValidation> {
  const url = `${COMPANY_OS_UPSTREAM}/api/company/companies/${encodeURIComponent(session.companyId)}/work-packages/principal-session`;
  const response = await withCompanyOsPrincipal(
    session.token,
    () =>
      companyOsServerFetch(url, {
        method: "GET",
        cache: "no-store",
        signal: AbortSignal.timeout(10_000),
      }),
    session.companyId,
  );
  const body = await responseJsonObject(response);
  if (!response.ok) {
    return {
      ok: false,
      status: response.status === 401 || response.status === 403 ? response.status : 502,
      error: isStringValue(body.error) ? body.error : "principal session rejected",
    };
  }
  const upstreamCompanyId = normalizeCompanyId(
    isStringValue(body.company_id) ? body.company_id : null,
  );
  if (upstreamCompanyId !== session.companyId || !isStringValue(body.principal)) {
    return {
      ok: false,
      status: 502,
      error: "Company OS returned an invalid principal-session binding",
    };
  }
  return { ok: true, principal: body.principal };
}

/**
 * Persist the mutation receipt in the Company OS governance ledger before the
 * `br` mutation runs. Fail closed: if the receipt cannot be written, the
 * mutation is refused.
 */
async function persistMutationReceipt(
  session: { token: string; companyId: string },
  receipt: ReturnType<typeof beadsMutationReceipt>,
): Promise<{ ok: true } | { ok: false; error: string }> {
  const url = `${COMPANY_OS_UPSTREAM}/api/company/companies/${encodeURIComponent(session.companyId)}/governance/events`;
  try {
    const response = await withCompanyOsPrincipal(
      session.token,
      () =>
        companyOsServerFetch(url, {
          method: "POST",
          cache: "no-store",
          headers: { "content-type": "application/json" },
          body: JSON.stringify(receipt),
          signal: AbortSignal.timeout(10_000),
        }),
      session.companyId,
    );
    if (!response.ok) {
      const body = await responseJsonObject(response);
      return {
        ok: false,
        error: isStringValue(body.error)
          ? body.error
          : `governance receipt rejected (${response.status})`,
      };
    }
    return { ok: true };
  } catch (error) {
    return { ok: false, error: error instanceof Error ? error.message : String(error) };
  }
}

async function prepareOutbox(
  session: { token: string; companyId: string },
  action: "claim" | "close",
  beadId: string,
  taskId: string,
  idempotencyKey: string,
  runId?: string,
): Promise<{ ok: true; operationId: string } | { ok: false; error: string }> {
  const url = `${COMPANY_OS_UPSTREAM}/api/company/companies/${encodeURIComponent(session.companyId)}/beads/outbox/prepare`;
  try {
    const response = await withCompanyOsPrincipal(
      session.token,
      () =>
        companyOsServerFetch(url, {
          method: "POST",
          cache: "no-store",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({
            bead_id: beadId,
            task_id: taskId,
            run_id: runId,
            operation: action,
            idempotency_key: idempotencyKey,
          }),
          signal: AbortSignal.timeout(10_000),
        }),
      session.companyId,
    );
    const body = await responseJsonObject(response);
    const operation = asRecord(body.operation);
    const operationId = isStringValue(operation?.id) ? operation.id : "";
    return response.ok && UUID_RE.test(operationId)
      ? { ok: true, operationId }
      : { ok: false, error: isStringValue(body.error) ? body.error : `HTTP ${response.status}` };
  } catch (error) {
    return { ok: false, error: error instanceof Error ? error.message : String(error) };
  }
}

async function beginOutbox(
  session: { token: string; companyId: string },
  operationId: string,
  executionKey: string,
): Promise<
  | { ok: true; created: boolean; attemptId: string; operationStatus: string }
  | { ok: false; error: string }
> {
  const token = process.env.HSM_BEADS_OUTBOX_EXECUTOR_TOKEN ?? "";
  if (!token) return { ok: false, error: "HSM_BEADS_OUTBOX_EXECUTOR_TOKEN is not configured" };
  const url = `${COMPANY_OS_UPSTREAM}/api/company/companies/${encodeURIComponent(session.companyId)}/beads/outbox/${encodeURIComponent(operationId)}/begin`;
  try {
    const response = await companyOsServerFetch(url, {
      method: "POST",
      cache: "no-store",
      headers: {
        "content-type": "application/json",
        "x-hsm-beads-outbox-executor": token,
        "x-hsm-principal-token": session.token,
      },
      body: JSON.stringify({ execution_key: executionKey, executor_version: "v1" }),
      signal: AbortSignal.timeout(10_000),
    });
    const body = await responseJsonObject(response);
    const attempt = asRecord(body.attempt);
    const attemptId = isStringValue(attempt?.id) ? attempt.id : "";
    const operationStatus = isStringValue(body.operation_status) ? body.operation_status : "";
    return response.ok && UUID_RE.test(attemptId)
      ? { ok: true, created: body.created === true, attemptId, operationStatus }
      : { ok: false, error: isStringValue(body.error) ? body.error : `HTTP ${response.status}` };
  } catch (error) {
    return { ok: false, error: error instanceof Error ? error.message : String(error) };
  }
}

type OutboxObservation = {
  classification: "applied" | "ambiguous" | "command_failed" | "gate_failed";
  external_status: "in_progress" | "closed" | "unknown";
  exit_code: number | null;
  result_digest: string;
  gate_evidence_digest?: string;
};

async function observeOutbox(
  session: { token: string; companyId: string },
  operationId: string,
  observation: OutboxObservation,
): Promise<{ ok: true } | { ok: false; error: string }> {
  const token = process.env.HSM_BEADS_OUTBOX_EXECUTOR_TOKEN ?? "";
  if (!token) return { ok: false, error: "HSM_BEADS_OUTBOX_EXECUTOR_TOKEN is not configured" };
  const url = `${COMPANY_OS_UPSTREAM}/api/company/companies/${encodeURIComponent(session.companyId)}/beads/outbox/${encodeURIComponent(operationId)}/observe`;
  try {
    const response = await companyOsServerFetch(url, {
      method: "POST",
      cache: "no-store",
      headers: {
        "content-type": "application/json",
        "x-hsm-beads-outbox-executor": token,
        "x-hsm-principal-token": session.token,
      },
      body: JSON.stringify(observation),
      signal: AbortSignal.timeout(10_000),
    });
    const body = await responseJsonObject(response);
    return response.ok
      ? { ok: true }
      : { ok: false, error: isStringValue(body.error) ? body.error : `HTTP ${response.status}` };
  } catch (error) {
    return { ok: false, error: error instanceof Error ? error.message : String(error) };
  }
}

async function responseJsonObject(response: Response): Promise<JsonObject> {
  const raw = await response.json().catch(() => ({}));
  return isRecordValue(raw) ? raw : {};
}

function evidenceDigest<T>(value: T): string {
  return createHash("sha256").update(JSON.stringify(value)).digest("hex");
}

function commandSpecsForMode(mode: string, format: string): CommandSpec[] {
  if (format !== "json") {
    return COMMAND_SPECS.filter((spec) => GRAPH_COMMAND_KEYS.some((key) => key === spec.key));
  }
  const keys = new Set(readKnownValue(MODE_COMMAND_KEYS, mode) ?? MODE_COMMAND_KEYS.fast);
  return COMMAND_SPECS.filter((spec) => keys.has(spec.key));
}

async function buildCommands(
  cwd: string,
  specs: CommandSpec[],
): Promise<Record<string, JsonCommandResult>> {
  const entries = await mapWithConcurrency(specs, BEADS_COMMAND_CONCURRENCY, async (spec) => {
    const result = await readJsonCommand(spec.command, spec.args, cwd, spec.okStatuses);
    return [spec.key, result] as const;
  });
  return Object.fromEntries(entries);
}

function collectBeadCandidates<T>(
  value: T,
  out = new Map<string, BeadCandidate>(),
): Map<string, BeadCandidate> {
  if (!value || out.size >= MAX_REPUTATION_CANDIDATES) return out;
  if (Array.isArray(value)) {
    for (const item of value) collectBeadCandidates(item, out);
    return out;
  }
  if (!isRecordValue(value)) return out;
  const obj = value;
  const id = isStringValue(obj.id) ? obj.id : isStringValue(obj.bead) ? obj.bead : undefined;
  if (id && !out.has(id)) {
    out.set(id, {
      id,
      title: isStringValue(obj.title)
        ? obj.title
        : isStringValue(obj.summary)
          ? obj.summary
          : undefined,
    });
  }
  for (const nested of Object.values(obj)) collectBeadCandidates(nested, out);
  return out;
}

function asRecord<T>(value: T): JsonObject | null {
  return isRecordValue(value) ? value : null;
}

function asArray<T>(value: T): JsonValue[] {
  return Array.isArray(value) ? value : [];
}

function asNumber<T>(value: T): number | null {
  if (isNumberValue(value) && Number.isFinite(value)) return value;
  if (isStringValue(value) && value.trim()) {
    const parsed = Number(value);
    if (Number.isFinite(parsed)) return parsed;
  }
  return null;
}

function stringArray<T>(value: T): string[] {
  return Array.isArray(value)
    ? value.filter((item): item is string => isStringValue(item) && item.trim().length > 0)
    : [];
}

function idArray<T>(value: T): string[] {
  if (!Array.isArray(value)) return [];
  return value
    .map((item) => {
      if (isStringValue(item) && item.trim()) return item.trim();
      const record = asRecord(item);
      return record
        ? firstString(
            record.ID,
            record.id,
            record.bead,
            record.bead_id,
            record.task_id,
            record.key,
            record.ref,
          )
        : null;
    })
    .filter((item): item is string => Boolean(item));
}

function metricMap<T>(...values: T[]) {
  const out: Record<string, number> = {};
  for (const value of values) {
    const record = asRecord(value);
    if (record) {
      for (const [key, raw] of Object.entries(record)) {
        const number = asNumber(raw);
        if (number != null) out[key] = number;
      }
      continue;
    }
    for (const item of asArray(value)) {
      const itemRecord = asRecord(item);
      if (!itemRecord) continue;
      const id = firstString(
        itemRecord.ID,
        itemRecord.id,
        itemRecord.bead,
        itemRecord.bead_id,
        itemRecord.task_id,
        itemRecord.key,
        itemRecord.ref,
      );
      const number =
        asNumber(itemRecord.Value) ??
        asNumber(itemRecord.value) ??
        asNumber(itemRecord.score) ??
        asNumber(itemRecord.rank);
      if (id && number != null) out[id] = number;
    }
  }
  return out;
}

function metricValue(map: Record<string, number>, id: string): number | null {
  return Object.prototype.hasOwnProperty.call(map, id) ? map[id] : null;
}

function setMetric(
  attrs: Record<string, string>,
  key: string,
  value: number | null,
  precision = 4,
) {
  if (value == null) return;
  attrs[key] = Number.isInteger(value) ? String(value) : value.toFixed(precision);
}

function topMetricId(map: Record<string, number>): string | undefined {
  return Object.entries(map)
    .sort((a, b) => b[1] - a[1])
    .at(0)?.[0];
}

function maxMetricValue(map: Record<string, number>): number | undefined {
  const values = Object.values(map).filter((value) => Number.isFinite(value));
  return values.length > 0 ? Math.max(...values) : undefined;
}

function metricComputed(status: JsonObject | null, key: string): boolean {
  const entry = asRecord(status?.[key]);
  const state = firstString(entry?.state, entry?.State);
  return state === "computed" || state === "available";
}

function cycleMembers<T>(value: T): Set<string> {
  const members = new Set<string>();
  const visit = (item: T | JsonValue) => {
    if (isStringValue(item) && item.trim()) {
      members.add(item.trim());
      return;
    }
    if (Array.isArray(item)) {
      for (const nested of item) visit(nested);
      return;
    }
    const record = asRecord(item);
    if (!record) return;
    const id = firstString(record.ID, record.id, record.bead, record.bead_id, record.task_id);
    if (id) members.add(id);
    for (const nested of Object.values(record)) visit(nested);
  };
  visit(value);
  return members;
}

function firstString<T>(...values: T[]): string | null {
  for (const value of values) {
    if (isStringValue(value) && value.trim()) return value.trim();
    if (isNumberValue(value) && Number.isFinite(value)) return String(value);
  }
  return null;
}

function scalarAttributes(record: JsonObject, keys: string[]) {
  const attrs: Record<string, string> = {};
  for (const key of keys) {
    const value = record[key];
    if (isStringValue(value) && value.trim()) attrs[key] = value.trim();
    if (isNumberValue(value) && Number.isFinite(value)) attrs[key] = String(value);
    if (isBooleanValue(value)) attrs[key] = String(value);
  }
  return attrs;
}

function itemId<T>(value: T): string | null {
  const record = asRecord(value);
  if (!record) return firstString(value);
  return firstString(
    record.id,
    record.bead,
    record.bead_id,
    record.task_id,
    record.key,
    record.ref,
  );
}

type GraphAccumulator = {
  nodes: Map<string, GraphNode>;
  edges: GraphEdge[];
  // Distinct ids and edge writes the cap refused, so an export can say
  // "500 of 912" instead of presenting a capped graph as a complete one.
  omittedNodeIds: Set<string>;
  omittedEdges: number;
  // Set when the cap stopped traversal, which makes the totals a lower bound.
  traversalStopped: boolean;
};

function newGraphAccumulator(): GraphAccumulator {
  return {
    nodes: new Map(),
    edges: [],
    omittedNodeIds: new Set(),
    omittedEdges: 0,
    traversalStopped: false,
  };
}

function truncationOf(acc: GraphAccumulator): GraphTruncation {
  return summarizeGraphTruncation({
    nodesShown: acc.nodes.size,
    edgesShown: acc.edges.length,
    omittedNodes: acc.omittedNodeIds.size,
    omittedEdges: acc.omittedEdges,
    totalsExact: !acc.traversalStopped,
  });
}

function addNode(
  acc: GraphAccumulator,
  id: string,
  label?: string | null,
  attributes: Record<string, string> = {},
) {
  if (!id) return;
  if (acc.nodes.size >= MAX_GRAPH_EXPORT_ITEMS) {
    // An id already in the map is shown, not dropped; only new ids are losses.
    if (!acc.nodes.has(id)) acc.omittedNodeIds.add(id);
    return;
  }
  const existing = acc.nodes.get(id);
  if (existing) {
    acc.nodes.set(id, {
      ...existing,
      label: existing.label || label || id,
      attributes: { ...existing.attributes, ...attributes },
    });
    return;
  }
  acc.nodes.set(id, { id, label: label || id, attributes });
}

function addEdge(
  acc: GraphAccumulator,
  from: string | null,
  relation: string | null,
  to: string | null,
  attributes: Record<string, string> = {},
) {
  // A half-specified edge is malformed input, not a capped one.
  if (!from || !to) return;
  if (acc.edges.length >= MAX_GRAPH_EXPORT_ITEMS) {
    acc.omittedEdges += 1;
    return;
  }
  const rel = relation || "related_to";
  addNode(acc, from);
  addNode(acc, to);
  acc.edges.push({ from, to, relation: rel, attributes });
}

function addArrayEdges(acc: GraphAccumulator, from: string, relation: string, values: JsonValue) {
  for (const value of asArray(values)) addEdge(acc, from, relation, itemId(value));
}

function collectGraphValue<T>(value: T, acc: GraphAccumulator) {
  if (!value) return;
  if (acc.nodes.size >= MAX_GRAPH_EXPORT_ITEMS || acc.edges.length >= MAX_GRAPH_EXPORT_ITEMS) {
    // Traversal stops here exactly as it did before the counters existed, so
    // the totals it reports are a floor rather than a count.
    acc.traversalStopped = true;
    return;
  }
  if (Array.isArray(value)) {
    for (const item of value) collectGraphValue(item, acc);
    return;
  }
  const record = asRecord(value);
  if (!record) return;

  const id = firstString(
    record.id,
    record.bead,
    record.bead_id,
    record.task_id,
    record.key,
    record.ref,
  );
  if (id) {
    addNode(
      acc,
      id,
      firstString(record.title, record.summary, record.name, record.label),
      scalarAttributes(record, [
        "status",
        "priority",
        "score",
        "issue_type",
        "type",
        "assignee",
        "labels",
        "label",
        "parent",
        "parent_id",
        "epic",
        "epic_id",
        "track",
      ]),
    );
    addArrayEdges(acc, id, "blocks", record.blocks ?? record.blocking);
    addArrayEdges(
      acc,
      id,
      "depends_on",
      record.depends_on ?? record.dependencies ?? record.blocked_by,
    );
    addArrayEdges(acc, id, "related_to", record.related ?? record.related_to);
    addArrayEdges(acc, id, "child_of", record.parents ?? record.parent_ids);
    addArrayEdges(acc, id, "parent_of", record.children ?? record.child_ids);
    const parent = firstString(record.parent, record.parent_id);
    if (parent) addEdge(acc, id, "child_of", parent);
  }

  const from = firstString(
    record.from,
    record.source,
    record.from_id,
    record.source_id,
    record.parent,
    record.blocker,
  );
  const to = firstString(
    record.to,
    record.target,
    record.to_id,
    record.target_id,
    record.child,
    record.blocked,
  );
  const relation = firstString(
    record.relation,
    record.rel,
    record.edge_type,
    record.kind,
    record.type,
  );
  addEdge(
    acc,
    from,
    relation,
    to,
    scalarAttributes(record, ["status", "weight", "score", "reason"]),
  );

  for (const nested of Object.values(record)) collectGraphValue(nested, acc);
}

function buildGraphProjection(commands: Record<string, JsonCommandResult>): GraphProjection {
  const acc = newGraphAccumulator();
  const graph = asRecord(commands.graph?.data);
  const adjacency = asRecord(graph?.adjacency);
  const insightData = asRecord(commands.insights?.data);
  const fullStats = asRecord(insightData?.full_stats);
  const stats = asRecord(insightData?.Stats);
  const status = asRecord(insightData?.status);
  const advancedInsights = asRecord(insightData?.advanced_insights);
  const cycleBreak = asRecord(advancedInsights?.cycle_break);
  const pagerank = metricMap(fullStats?.pagerank);
  const betweenness = metricMap(fullStats?.betweenness, insightData?.Bottlenecks);
  const eigenvector = metricMap(fullStats?.eigenvector, insightData?.Influencers);
  const hubs = metricMap(fullStats?.hubs, insightData?.Hubs);
  const authorities = metricMap(fullStats?.authorities, insightData?.Authorities);
  const criticalPath = metricMap(
    fullStats?.critical_path_score,
    insightData?.CriticalPath,
    insightData?.Keystones,
  );
  const coreNumber = metricMap(fullStats?.core_number, insightData?.Cores);
  const slack = metricMap(fullStats?.slack, insightData?.Slack);
  const inDegree = metricMap(stats?.InDegree);
  const outDegree = metricMap(stats?.OutDegree);
  const topologicalOrder = stringArray(stats?.TopologicalOrder);
  const density = asNumber(stats?.Density) ?? asNumber(insightData?.ClusterDensity) ?? undefined;
  const cycleMemberIds = cycleMembers(insightData?.Cycles);
  const cycleCount =
    asArray(insightData?.Cycles).length > 0
      ? asArray(insightData?.Cycles).length
      : (asNumber(cycleBreak?.cycle_count) ?? 0);
  const insightSets = [
    ["orphan", idArray(insightData?.Orphans)],
    ["bottleneck", idArray(insightData?.Bottlenecks)],
    ["keystone", idArray(insightData?.Keystones)],
    ["influencer", idArray(insightData?.Influencers)],
    ["hub", idArray(insightData?.Hubs)],
    ["authority", idArray(insightData?.Authorities)],
    ["core", idArray(insightData?.Cores)],
    ["articulation", idArray(insightData?.Articulation ?? fullStats?.articulation_points)],
    ["cycle", Array.from(cycleMemberIds)],
  ] as const;
  const computedMetrics = [
    ["PageRank", Object.keys(pagerank).length > 0 || metricComputed(status, "PageRank")],
    ["Betweenness", Object.keys(betweenness).length > 0 || metricComputed(status, "Betweenness")],
    [
      "HITS",
      Object.keys(hubs).length > 0 ||
        Object.keys(authorities).length > 0 ||
        metricComputed(status, "HITS"),
    ],
    ["Critical Path", Object.keys(criticalPath).length > 0 || metricComputed(status, "Critical")],
    ["Eigenvector", Object.keys(eigenvector).length > 0 || metricComputed(status, "Eigenvector")],
    ["Degree", Object.keys(inDegree).length > 0 || Object.keys(outDegree).length > 0],
    ["Density", density != null],
    ["Cycles", metricComputed(status, "Cycles") || cycleCount >= 0],
    ["Topo Sort", topologicalOrder.length > 0],
  ] as const;

  if (adjacency) {
    for (const item of asArray(adjacency.nodes)) {
      const record = asRecord(item);
      const id = firstString(record?.id);
      if (!record || !id) continue;
      const labels = stringArray(record.labels);
      const nodeInsights = insightSets.filter(([, ids]) => ids.includes(id)).map(([name]) => name);
      const attrs = scalarAttributes(record, [
        "status",
        "priority",
        "score",
        "issue_type",
        "type",
        "assignee",
        "labels",
        "label",
        "parent",
        "parent_id",
        "epic",
        "epic_id",
        "track",
      ]);
      const rank = asNumber(record.pagerank) ?? metricValue(pagerank, id);
      const between = metricValue(betweenness, id);
      const influence = metricValue(eigenvector, id);
      const hubScore = metricValue(hubs, id);
      const authorityScore = metricValue(authorities, id);
      const criticalScore = metricValue(criticalPath, id);
      const coreScore = metricValue(coreNumber, id);
      const slackScore = metricValue(slack, id);
      const incoming = metricValue(inDegree, id);
      const outgoing = metricValue(outDegree, id);
      const topologicalIndex = topologicalOrder.indexOf(id);
      const totalDegree = (incoming ?? 0) + (outgoing ?? 0);
      const role = cycleMemberIds.has(id)
        ? "cycle"
        : nodeInsights.includes("bottleneck") || (between ?? 0) > 0
          ? "bridge"
          : (hubScore ?? 0) > (authorityScore ?? 0) && (hubScore ?? 0) > 0
            ? "hub"
            : (authorityScore ?? 0) > (hubScore ?? 0) && (authorityScore ?? 0) > 0
              ? "authority"
              : nodeInsights.includes("keystone") || (criticalScore ?? 0) > 1
                ? "keystone"
                : nodeInsights.includes("orphan")
                  ? "orphan"
                  : "bead";
      attrs.source = "bv -robot-graph";
      if (labels.length > 0) attrs.labels = labels.join(", ");
      setMetric(attrs, "pagerank", rank);
      setMetric(attrs, "betweenness", between);
      setMetric(attrs, "eigenvector", influence);
      setMetric(attrs, "hub_score", hubScore);
      setMetric(attrs, "authority_score", authorityScore);
      setMetric(attrs, "critical_path_score", criticalScore);
      setMetric(attrs, "core_number", coreScore, 0);
      setMetric(attrs, "slack", slackScore, 0);
      if (incoming != null) attrs.in_degree = String(incoming);
      if (outgoing != null) attrs.out_degree = String(outgoing);
      attrs.total_degree = String(totalDegree);
      if (topologicalIndex >= 0) attrs.topological_index = String(topologicalIndex + 1);
      attrs.graph_role = role;
      if (cycleMemberIds.has(id)) attrs.cycle_member = "true";
      if (nodeInsights.length > 0) attrs.insight = nodeInsights.join(", ");
      addNode(acc, id, firstString(record.title, record.summary, record.name, record.label), attrs);
    }

    for (const item of asArray(adjacency.edges)) {
      const record = asRecord(item);
      if (!record) continue;
      const from = firstString(
        record.from,
        record.source,
        record.from_id,
        record.source_id,
        record.parent,
        record.blocker,
      );
      const to = firstString(
        record.to,
        record.target,
        record.to_id,
        record.target_id,
        record.child,
        record.blocked,
      );
      const relation = firstString(
        record.relation,
        record.rel,
        record.edge_type,
        record.kind,
        record.type,
        record.label,
      );
      addEdge(
        acc,
        from,
        relation,
        to,
        scalarAttributes(record, ["status", "weight", "score", "reason"]),
      );
    }

    return {
      source: "bv-robot-graph",
      nodes: Array.from(acc.nodes.values()),
      edges: acc.edges,
      truncation: truncationOf(acc),
      density,
      topological_order: topologicalOrder,
      metric_summary: {
        density: density ?? 0,
        cycle_count: cycleCount,
        critical_path_length: maxMetricValue(criticalPath) ?? 0,
        computed_metrics: computedMetrics.filter(([, computed]) => computed).map(([name]) => name),
        missing_metrics: computedMetrics.filter(([, computed]) => !computed).map(([name]) => name),
        top_pagerank: topMetricId(pagerank) ?? "",
        top_betweenness: topMetricId(betweenness) ?? "",
        top_hub: topMetricId(hubs) ?? "",
        top_authority: topMetricId(authorities) ?? "",
        top_eigenvector: topMetricId(eigenvector) ?? "",
        top_critical_path: topMetricId(criticalPath) ?? "",
      },
    };
  }

  for (const key of ["graph", "insights", "plan", "triage", "next", "ready"]) {
    collectGraphValue(commands[key]?.data, acc);
  }
  return {
    source: "fallback",
    nodes: Array.from(acc.nodes.values()),
    edges: acc.edges,
    truncation: truncationOf(acc),
  };
}

function attrsToText(attrs: Record<string, string>): string {
  return Object.entries(attrs)
    .filter(([, value]) => value.trim())
    .map(([key, value]) => `${key}: ${value}`)
    .join(" | ");
}

function csvCell(value: string): string {
  if (!/[;"\n\r]/.test(value)) return value;
  return `"${value.replace(/"/g, '""')}"`;
}

function renderGraphCsv(projection: GraphProjection): string {
  const rows = ["graph_view;from_label;from_attributes;relation;to_label;to_attributes"];
  const csvNotice = graphTruncationNotice(projection.truncation);
  if (csvNotice) rows.push(["note", csvCell(csvNotice), "", "", "", ""].join(";"));
  const nodes = new Map(projection.nodes.map((node) => [node.id, node]));
  for (const edge of projection.edges) {
    const from = nodes.get(edge.from);
    const to = nodes.get(edge.to);
    rows.push(
      [
        "edge",
        csvCell(from?.label ?? edge.from),
        csvCell(attrsToText(from?.attributes ?? {})),
        csvCell(edge.relation),
        csvCell(to?.label ?? edge.to),
        csvCell(attrsToText(to?.attributes ?? {})),
      ].join(";"),
    );
  }
  for (const node of projection.nodes) {
    rows.push(
      ["node", csvCell(node.label), csvCell(attrsToText(node.attributes)), "", "", ""].join(";"),
    );
  }
  return `${rows.join("\n")}\n`;
}

function dotId(value: string): string {
  return `"${value.replace(/\\/g, "\\\\").replace(/"/g, '\\"')}"`;
}

function renderGraphDot(projection: GraphProjection): string {
  const lines = [
    "digraph beads_viewer {",
    "  rankdir=LR;",
    '  node [shape=box, style="rounded,filled", fillcolor="#eef2ff", color="#334155", fontname="Inter"];',
    '  edge [color="#64748b", fontname="Inter"];',
  ];
  const dotNotice = graphTruncationNotice(projection.truncation);
  if (dotNotice) lines.push(`  // ${dotNotice}`, `  label=${dotId(dotNotice)};`, "  labelloc=t;");
  for (const node of projection.nodes) {
    const label = [node.label, attrsToText(node.attributes)].filter(Boolean).join("\\n");
    lines.push(`  ${dotId(node.id)} [label=${dotId(label)}];`);
  }
  for (const edge of projection.edges) {
    lines.push(`  ${dotId(edge.from)} -> ${dotId(edge.to)} [label=${dotId(edge.relation)}];`);
  }
  lines.push("}");
  return `${lines.join("\n")}\n`;
}

function renderGraphMermaid(projection: GraphProjection): string {
  const clean = (value: string) => value.replace(/[^a-zA-Z0-9_]/g, "_");
  const lines = ["graph LR"];
  const mermaidNotice = graphTruncationNotice(projection.truncation);
  if (mermaidNotice) lines.push(`  %% ${mermaidNotice}`);
  for (const node of projection.nodes.slice(0, MAX_GRAPH_EXPORT_ITEMS)) {
    lines.push(`  ${clean(node.id)}["${node.label.replace(/"/g, "'")}"]`);
  }
  for (const edge of projection.edges.slice(0, MAX_GRAPH_EXPORT_ITEMS)) {
    lines.push(
      `  ${clean(edge.from)} -->|"${edge.relation.replace(/"/g, "'")}"| ${clean(edge.to)}`,
    );
  }
  return `${lines.join("\n")}\n`;
}

function renderNeo4jGraphJson(projection: GraphProjection) {
  return {
    truncation: projection.truncation,
    truncation_notice: graphTruncationNotice(projection.truncation),
    graph: {
      nodes: projection.nodes.slice(0, MAX_GRAPH_EXPORT_ITEMS).map((node) => ({
        id: node.id,
        labels: [
          "Bead",
          ...(node.attributes.labels
            ? String(node.attributes.labels)
                .split(/[,\s]+/)
                .filter(Boolean)
            : []),
        ],
        properties: {
          title: node.label,
          ...node.attributes,
        },
      })),
      relationships: projection.edges.slice(0, MAX_GRAPH_EXPORT_ITEMS).map((edge, index) => ({
        id: `${edge.from}:${edge.relation}:${edge.to}:${index}`,
        type: edge.relation.toUpperCase().replace(/[^A-Z0-9_]/g, "_") || "RELATED_TO",
        startNode: edge.from,
        endNode: edge.to,
        properties: edge.attributes,
      })),
    },
  };
}

function safeGraphPreset(value: string | null): string {
  return value === "roomy" ? "roomy" : "compact";
}

function escapeHtml(value: string): string {
  return value
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

function statusColor(status: string | undefined): string {
  const value = (status ?? "").toLowerCase();
  if (value.includes("blocked")) return "#f59e0b";
  if (value.includes("progress")) return "#38bdf8";
  if (value.includes("closed") || value.includes("done")) return "#94a3b8";
  return "#34d399";
}

function truncationBannerHtml(projection: GraphProjection): string {
  const notice = graphTruncationNotice(projection.truncation);
  return notice ? `<p class="notice" role="status">${escapeHtml(notice)}</p>` : "";
}

function _renderStandaloneGraphHtml(
  projection: GraphProjection,
  stats: ReturnType<typeof buildGraphStats>,
  preset: string,
): string {
  const graphWidth = preset === "roomy" ? 760 : 520;
  const graphHeight = preset === "roomy" ? 520 : 360;
  const compactGraph = projection.nodes.length <= 8;
  const nodes = projection.nodes.slice(0, MAX_GRAPH_EXPORT_ITEMS);
  const nodeIds = new Set(nodes.map((node) => node.id));
  const edges = projection.edges
    .filter((edge) => nodeIds.has(edge.from) && nodeIds.has(edge.to))
    .slice(0, MAX_GRAPH_EXPORT_ITEMS);
  const order = new Map((projection.topological_order ?? []).map((id, index) => [id, index]));
  const sortedNodes = nodes.sort((a, b) => {
    const orderA = order.get(a.id) ?? Number.MAX_SAFE_INTEGER;
    const orderB = order.get(b.id) ?? Number.MAX_SAFE_INTEGER;
    if (orderA !== orderB) return orderA - orderB;
    return Number(b.attributes?.pagerank ?? 0) - Number(a.attributes?.pagerank ?? 0);
  });
  const cols = compactGraph
    ? Math.min(3, Math.max(1, Math.ceil(Math.sqrt(sortedNodes.length || 1))))
    : Math.min(6, Math.max(1, Math.ceil(Math.sqrt(sortedNodes.length || 1))));
  const rows = Math.max(1, Math.ceil((sortedNodes.length || 1) / cols));
  const padX = compactGraph ? Math.round(graphWidth * 0.22) : Math.round(graphWidth * 0.09);
  const padY = compactGraph ? Math.round(graphHeight * 0.22) : Math.round(graphHeight * 0.12);
  const spanX = graphWidth - padX * 2;
  const spanY = graphHeight - padY * 2;
  const positions = new Map(
    sortedNodes.map((node, index) => {
      const col = index % cols;
      const row = Math.floor(index / cols);
      return [
        node.id,
        {
          x: cols === 1 ? graphWidth / 2 : padX + (col * spanX) / (cols - 1),
          y: rows === 1 ? graphHeight / 2 : padY + (row * spanY) / (rows - 1),
        },
      ];
    }),
  );

  const edgeMarkup = edges
    .map((edge) => {
      const from = positions.get(edge.from);
      const to = positions.get(edge.to);
      if (!from || !to) return "";
      return `<g>
        <line x1="${from.x.toFixed(1)}" y1="${from.y.toFixed(1)}" x2="${to.x.toFixed(1)}" y2="${to.y.toFixed(1)}" />
        <title>${escapeHtml(`${edge.from} ${edge.relation} ${edge.to}`)}</title>
      </g>`;
    })
    .join("\n");

  const nodeMarkup = sortedNodes
    .map((node) => {
      const position = positions.get(node.id);
      if (!position) return "";
      const status = isStringValue(node.attributes.status) ? node.attributes.status : "open";
      const radius = Math.max(
        compactGraph ? 28 : 16,
        Math.min(
          compactGraph ? 40 : 30,
          (compactGraph ? 30 : 18) + Number(node.attributes.pagerank ?? 0) * 90,
        ),
      );
      const color = statusColor(status);
      return `<g class="graph-node" transform="translate(${position.x.toFixed(1)} ${position.y.toFixed(1)})">
        <circle class="node-glow" r="${(radius + 7).toFixed(1)}" fill="${color}" />
        <circle class="node-ring" r="${radius.toFixed(1)}" stroke="${color}" />
        <text class="node-id" y="-3" text-anchor="middle">${escapeHtml(node.id.slice(0, 10))}</text>
        <text class="node-status" y="14" text-anchor="middle">${escapeHtml(status.slice(0, 12))}</text>
        <title>${escapeHtml(node.label || node.id)}</title>
      </g>`;
    })
    .join("\n");

  const relationSummary = Object.entries(stats.relation_counts)
    .sort((a, b) => b[1] - a[1])
    .slice(0, 4)
    .map(([name, count]) => `${name} ${count}`)
    .join(" / ");
  const sourceLabel =
    projection.source === "bv-robot-graph" ? "bv robot graph" : "fallback projection";
  const emptyEdgeCopy =
    edges.length === 0
      ? "No dependency edges returned yet. Showing ready beads as standalone graph nodes."
      : `${edges.length} dependency edges`;

  return `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>Company OS Beads Graph</title>
  <style>
    :root {
      color-scheme: dark;
      --bg: #000;
      --panel: #111;
      --border: #2a2a2a;
      --muted: #8b8b8b;
      --text: #ededed;
      --soft: #171717;
    }
    * { box-sizing: border-box; }
    body {
      margin: 0;
      min-height: 100vh;
      background: var(--bg);
      color: var(--text);
      font-family: ui-sans-serif, system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
    }
    main {
      min-height: 100vh;
      display: grid;
      grid-template-rows: auto 1fr auto;
      border: 1px solid var(--border);
      background: var(--bg);
    }
    header, footer {
      display: flex;
      align-items: center;
      gap: 12px;
      justify-content: space-between;
      padding: 14px 16px;
      border-bottom: 1px solid var(--border);
    }
    footer {
      border-top: 1px solid var(--border);
      border-bottom: 0;
      color: var(--muted);
      font-size: 12px;
    }
    h1 {
      margin: 0;
      font-size: 16px;
      font-weight: 600;
      letter-spacing: -0.01em;
    }
    p { margin: 4px 0 0; color: var(--muted); font-size: 12px; }
    .eyebrow {
      margin: 0 0 6px;
      font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
      font-size: 10px;
      letter-spacing: 0.16em;
      text-transform: uppercase;
      color: var(--muted);
    }
    .stats {
      display: flex;
      flex-wrap: wrap;
      gap: 6px;
      justify-content: flex-end;
    }
    .chip {
      border: 1px solid var(--border);
      border-radius: 6px;
      padding: 5px 8px;
      background: var(--soft);
      color: var(--text);
      font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
      font-size: 11px;
      white-space: nowrap;
    }
    .notice {
      margin: 0 0 10px;
      padding: 8px 12px;
      border: 1px solid #b45309;
      border-radius: 6px;
      background: rgba(245, 158, 11, 0.12);
      color: var(--text);
      font-size: 12px;
    }
    .stage {
      min-height: 0;
      display: grid;
      place-items: center;
      padding: 18px;
      background:
        linear-gradient(var(--border) 1px, transparent 1px),
        linear-gradient(90deg, var(--border) 1px, transparent 1px);
      background-size: 48px 48px;
      background-color: #030303;
      background-blend-mode: soft-light;
    }
    svg {
      width: 100%;
      max-width: ${preset === "roomy" ? "1040px" : "780px"};
      height: min(72vh, ${preset === "roomy" ? "620px" : "480px"});
      border: 1px solid var(--border);
      border-radius: 10px;
      background: rgba(0, 0, 0, 0.84);
    }
    line {
      stroke: #8b8b8b;
      stroke-opacity: 0.38;
      stroke-width: 1.4;
      marker-end: url(#arrow);
    }
    .node-glow { opacity: 0.1; }
    .node-ring { fill: #050505; stroke-width: 1.8; }
    .node-id {
      fill: var(--text);
      font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
      font-size: ${compactGraph ? 13 : 11}px;
      font-weight: 600;
    }
    .node-status {
      fill: var(--muted);
      font-size: ${compactGraph ? 11 : 9}px;
    }
    a { color: var(--text); text-decoration: none; }
    a:hover { text-decoration: underline; }
    @media (max-width: 720px) {
      header { align-items: flex-start; flex-direction: column; }
      .stats { justify-content: flex-start; }
      .stage { padding: 10px; }
      svg { height: 420px; }
    }
  </style>
</head>
<body>
  <main>
    <header>
      <div>
        <p class="eyebrow">Beads Viewer / graph export</p>
        <h1>Company OS Beads Graph</h1>
        <p>${escapeHtml(sourceLabel)} · ${escapeHtml(emptyEdgeCopy)}</p>
      </div>
      <div class="stats" aria-label="Graph statistics">
        <span class="chip">${stats.node_count} nodes</span>
        <span class="chip">${stats.edge_count} edges</span>
        <span class="chip">${stats.orphan_node_count} orphans</span>
        <span class="chip">${stats.unique_relation_count} relations</span>
      </div>
    </header>
    ${truncationBannerHtml(projection)}
    <section class="stage">
      <svg viewBox="0 0 ${graphWidth} ${graphHeight}" role="img" aria-label="Company OS Beads dependency graph">
        <defs>
          <marker id="arrow" markerHeight="8" markerWidth="8" orient="auto" refX="6" refY="3">
            <path d="M0,0 L0,6 L7,3 z" fill="#8b8b8b"></path>
          </marker>
        </defs>
        <rect width="${graphWidth}" height="${graphHeight}" fill="transparent"></rect>
        ${edgeMarkup}
        ${nodeMarkup}
      </svg>
    </section>
    <footer>
      <span>${escapeHtml(relationSummary || "No typed edges")}</span>
      <span><a href="/api/beads-viewer?format=mermaid">Mermaid</a> · <a href="/api/beads-viewer?format=dot">DOT</a> · <a href="/api/beads-viewer?format=csv">CSV</a></span>
    </footer>
  </main>
</body>
</html>`;
}

function renderD3StandaloneGraphHtml(
  projection: GraphProjection,
  stats: ReturnType<typeof buildGraphStats>,
): string {
  const summary = projection.metric_summary ?? {};
  const scalar = (key: string): string => {
    const value = summary[key];
    if (Array.isArray(value)) return value.join(", ");
    if (value == null || value === "") return "none";
    return String(value);
  };
  const computedMetrics = Array.isArray(summary.computed_metrics) ? summary.computed_metrics : [];
  const missingMetrics = Array.isArray(summary.missing_metrics) ? summary.missing_metrics : [];
  const metricChips = [
    ["computed", `${computedMetrics.length}/9`],
    ["density", scalar("density")],
    ["cycles", scalar("cycle_count")],
    ["critical path", scalar("critical_path_length")],
    ["top bridge", scalar("top_betweenness")],
    ["top hub", scalar("top_hub")],
    ["top authority", scalar("top_authority")],
    ["top keystone", scalar("top_critical_path")],
  ]
    .map(
      ([label, value]) =>
        `<span class="chip"><b>${escapeHtml(label)}</b>${escapeHtml(value)}</span>`,
    )
    .join("");
  const payload = JSON.stringify({
    nodes: projection.nodes.slice(0, MAX_GRAPH_EXPORT_ITEMS).map((node) => ({
      id: node.id,
      label: node.label,
      ...node.attributes,
    })),
    links: projection.edges.slice(0, MAX_GRAPH_EXPORT_ITEMS).map((edge) => ({
      source: edge.from,
      target: edge.to,
      type: edge.relation,
      ...edge.attributes,
    })),
    summary: projection.metric_summary ?? {},
  }).replace(/</g, "\\u003c");
  const staticNodes = projection.nodes.slice(0, MAX_GRAPH_EXPORT_ITEMS);
  const staticEdges = projection.edges.slice(0, MAX_GRAPH_EXPORT_ITEMS);
  const staticWidth = 980;
  const staticHeight = 620;
  const staticColumns = Math.max(1, Math.ceil(Math.sqrt(staticNodes.length || 1)));
  const staticRows = Math.max(1, Math.ceil((staticNodes.length || 1) / staticColumns));
  const staticCellX = staticWidth / Math.max(2, staticColumns + 1);
  const staticCellY = staticHeight / Math.max(2, staticRows + 1);
  const staticPositions = new Map(
    staticNodes.map((node, index) => {
      const column = index % staticColumns;
      const row = Math.floor(index / staticColumns);
      return [
        node.id,
        {
          x: Math.round(staticCellX * (column + 1)),
          y: Math.round(staticCellY * (row + 1)),
        },
      ] as const;
    }),
  );
  const roleColor = (node: GraphNode) => {
    const role = (node.attributes.graph_role ?? "").toLowerCase();
    const status = (node.attributes.status ?? "").toLowerCase();
    if (role === "cycle") return "#ef4444";
    if (role === "bridge") return "#f59e0b";
    if (role === "hub") return "#38bdf8";
    if (role === "authority") return "#a78bfa";
    if (role === "keystone") return "#10b981";
    if (status.includes("blocked")) return "#f59e0b";
    if (status.includes("progress")) return "#38bdf8";
    if (status.includes("done") || status.includes("closed")) return "#94a3b8";
    return "#10b981";
  };
  const relationColor = (relation: string) => {
    const value = relation.toLowerCase();
    if (value.includes("block")) return "#f59e0b";
    if (value.includes("depend")) return "#60a5fa";
    if (value.includes("parent") || value.includes("child")) return "#a78bfa";
    return "#64748b";
  };
  const staticSvg = `<svg id="graph" role="img" aria-label="Server-rendered Beads dependency graph" viewBox="0 0 ${staticWidth} ${staticHeight}">
    <rect width="${staticWidth}" height="${staticHeight}" rx="0" fill="#050505"></rect>
    ${staticEdges
      .map((edge) => {
        const from = staticPositions.get(edge.from);
        const to = staticPositions.get(edge.to);
        if (!from || !to) return "";
        return `<line x1="${from.x}" y1="${from.y}" x2="${to.x}" y2="${to.y}" stroke="${relationColor(edge.relation)}" stroke-opacity="0.5" stroke-width="1.5"><title>${escapeHtml(edge.from)} ${escapeHtml(edge.relation)} ${escapeHtml(edge.to)}</title></line>`;
      })
      .join("")}
    ${staticNodes
      .map((node) => {
        const pos = staticPositions.get(node.id) ?? { x: staticWidth / 2, y: staticHeight / 2 };
        const radius = Math.max(18, Math.min(32, 18 + Number(node.attributes.pagerank ?? 0) * 12));
        return `<g class="node" tabindex="0" aria-label="${escapeHtml(node.id)} ${escapeHtml(node.label)}">
          <circle cx="${pos.x}" cy="${pos.y}" r="${radius}" fill="#050505" stroke="${roleColor(node)}" stroke-width="${node.attributes.graph_role === "bridge" ? "3" : "2"}" ${node.attributes.cycle_member === "true" ? 'stroke-dasharray="3 2"' : ""}></circle>
          <text x="${pos.x}" y="${pos.y - 3}" text-anchor="middle" fill="#ededed" font-size="12" font-family="ui-monospace, SFMono-Regular, Menlo, monospace">${escapeHtml(node.id.slice(0, 10))}</text>
          <text x="${pos.x}" y="${pos.y + 14}" text-anchor="middle" fill="#8b8b8b" font-size="10">${escapeHtml((node.attributes.graph_role ?? "bead").slice(0, 12))}</text>
          <title>${escapeHtml(node.label || node.id)}\nPageRank: ${escapeHtml(node.attributes.pagerank ?? "0")}\nBetweenness: ${escapeHtml(node.attributes.betweenness ?? "0")}</title>
        </g>`;
      })
      .join("")}
  </svg>`;
  const firstNode = staticNodes[0];
  const staticDetail = firstNode
    ? `<h2>${escapeHtml(firstNode.id)}</h2><p>${escapeHtml(firstNode.label || "No label returned by BV.")}</p><dl>
      <dt>PageRank</dt><dd>${escapeHtml(firstNode.attributes.pagerank ?? "0")}</dd>
      <dt>Betweenness</dt><dd>${escapeHtml(firstNode.attributes.betweenness ?? "0")}</dd>
      <dt>HITS hub</dt><dd>${escapeHtml(firstNode.attributes.hub_score ?? "0")}</dd>
      <dt>HITS authority</dt><dd>${escapeHtml(firstNode.attributes.authority_score ?? "0")}</dd>
      <dt>Critical path</dt><dd>${escapeHtml(firstNode.attributes.critical_path_score ?? "0")}</dd>
      <dt>Role</dt><dd>${escapeHtml(firstNode.attributes.graph_role ?? "bead")}</dd>
    </dl><p class="metric-note">This standalone export is server-rendered and self-contained. Ring color marks BV role: bridge, hub, authority, keystone, cycle, or status.</p>`
    : `<h2>Bead detail</h2><p>No beads returned by BV.</p>`;

  return `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
<title>Company OS Beads Graph</title>
  <style>
    :root { color-scheme: dark; --bg: #050505; --panel: #111; --soft: #171717; --border: #2a2a2a; --text: #ededed; --muted: #8b8b8b; }
    * { box-sizing: border-box; }
    body { margin: 0; min-height: 100vh; background: var(--bg); color: var(--text); font-family: ui-sans-serif, system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; }
    header { display: flex; align-items: center; justify-content: space-between; gap: 16px; padding: 14px 16px; border-bottom: 1px solid var(--border); background: #080808; }
    h1 { margin: 0; font-size: 16px; }
    p { margin: 4px 0 0; color: var(--muted); font-size: 12px; }
    .stats, .intel, .toolbar { display: flex; flex-wrap: wrap; gap: 6px; }
    .chip, select { border: 1px solid var(--border); border-radius: 6px; padding: 5px 8px; background: var(--panel); color: var(--text); font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 11px; }
    .chip b { margin-right: 6px; color: var(--muted); font-weight: 500; }
    .notice { margin: 0 0 10px; padding: 8px 12px; border: 1px solid #b45309; border-radius: 6px; background: rgba(245, 158, 11, 0.12); color: var(--text); font-size: 12px; }
    .strip { display: flex; align-items: center; justify-content: space-between; gap: 12px; padding: 10px 16px; border-bottom: 1px solid var(--border); background: #070707; }
    .shell { display: grid; grid-template-columns: minmax(0, 1fr) 310px; min-height: calc(100vh - 139px); }
    svg { display: block; width: 100%; height: calc(100vh - 139px); min-height: 430px; background: radial-gradient(circle at 50% 45%, #111 0, #050505 58%); }
    aside { border-left: 1px solid var(--border); background: #080808; padding: 14px; overflow: auto; }
    h2 { margin: 0; font-size: 13px; }
    dl { display: grid; grid-template-columns: 104px minmax(0, 1fr); gap: 6px 10px; margin: 12px 0 0; font-size: 11px; }
    dt { color: var(--muted); }
    dd { margin: 0; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-family: ui-monospace, SFMono-Regular, Menlo, monospace; }
    .node text { pointer-events: none; }
    .metric-note { margin-top: 10px; padding-top: 10px; border-top: 1px solid var(--border); color: var(--muted); font-size: 11px; line-height: 1.45; }
    @media (max-width: 840px) {
      header, .strip { align-items: flex-start; flex-direction: column; }
      .shell { grid-template-columns: 1fr; }
      aside { border-left: 0; border-top: 1px solid var(--border); }
      svg { height: 460px; }
    }
  </style>
</head>
<body>
  <header>
    <div>
      <h1>Company OS Beads Graph</h1>
      <p>Self-contained server-rendered export from the bounded Beads Viewer projection. ${missingMetrics.length ? `Missing: ${escapeHtml(missingMetrics.join(", "))}` : "All nine BV graph metrics are represented."}</p>
    </div>
    <div class="stats">
      <span class="chip">${stats.node_count} nodes</span>
      <span class="chip">${stats.edge_count} edges</span>
      <span class="chip">${stats.unique_relation_count} relations</span>
    </div>
  </header>
  ${truncationBannerHtml(projection)}
  <section class="strip">
    <div class="intel" aria-label="BV graph intelligence">${metricChips}</div>
    <label class="toolbar">Size by
      <select id="sizeMetric">
        <option value="pagerank">PageRank</option>
        <option value="betweenness">Bottleneck</option>
        <option value="eigenvector">Influence</option>
        <option value="critical_path_score">Critical path</option>
        <option value="total_degree">Degree</option>
        <option value="hub_score">Hub</option>
        <option value="authority_score">Authority</option>
      </select>
    </label>
  </section>
<main class="shell">
  ${staticSvg}
  <aside id="detail">
    ${staticDetail}
  </aside>
</main>
<!-- Self-contained graph data for automation. No external scripts are loaded. -->
<template id="graph-data">
    const graph = ${payload};
    const svg = d3.select("#graph");
    const detail = document.getElementById("detail");
    const metricSelect = document.getElementById("sizeMetric");
    const width = Math.max(520, window.innerWidth - 320);
    const height = Math.max(430, window.innerHeight - 139);
    svg.attr("viewBox", [0, 0, width, height]);
    let sizeMetric = "pagerank";
    const num = (value) => Number.isFinite(Number(value)) ? Number(value) : 0;
    const esc = (value) => String(value ?? "").replace(/[&<>"']/g, (char) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[char]));
    const metricMax = (metric) => Math.max(1, ...nodes.map((d) => num(d[metric])));
    const radiusFor = (d) => Math.max(16, Math.min(31, 16 + (num(d[sizeMetric]) / metricMax(sizeMetric)) * 15));
    const colorStatus = (status) => {
      const value = String(status || "").toLowerCase();
      if (value.includes("blocked")) return "#f59e0b";
      if (value.includes("progress")) return "#38bdf8";
      if (value.includes("done") || value.includes("closed")) return "#94a3b8";
      return "#10b981";
    };
    const colorRole = (d) => {
      if (d.graph_role === "cycle") return "#ef4444";
      if (d.graph_role === "bridge") return "#f59e0b";
      if (d.graph_role === "hub") return "#38bdf8";
      if (d.graph_role === "authority") return "#a78bfa";
      if (d.graph_role === "keystone") return "#10b981";
      return colorStatus(d.status);
    };
    const colorRelation = (type) => {
      const value = String(type || "").toLowerCase();
      if (value.includes("block")) return "#f59e0b";
      if (value.includes("depend")) return "#60a5fa";
      if (value.includes("parent") || value.includes("child")) return "#a78bfa";
      return "#94a3b8";
    };
    const links = graph.links.map((d) => ({ ...d }));
    const hasLinks = links.length > 0;
    const columns = Math.max(1, Math.ceil(Math.sqrt(graph.nodes.length)));
    const rows = Math.max(1, Math.ceil(graph.nodes.length / columns));
    const cellX = Math.min(180, width / Math.max(2, columns + 1));
    const cellY = Math.min(125, height / Math.max(2, rows + 1));
    const originX = width / 2 - ((columns - 1) * cellX) / 2;
    const originY = height / 2 - ((rows - 1) * cellY) / 2;
    const nodes = graph.nodes.map((d, index) => {
      const column = index % columns;
      const row = Math.floor(index / columns);
      return { ...d, targetX: originX + column * cellX, targetY: originY + row * cellY };
    });
    const simulation = d3.forceSimulation(nodes)
      .force("link", d3.forceLink(links).id((d) => d.id).distance(118).strength(hasLinks ? 0.72 : 0))
      .force("charge", d3.forceManyBody().strength(hasLinks ? -280 : -70))
      .force("center", d3.forceCenter(width / 2, height / 2))
      .force("x", d3.forceX((d) => hasLinks ? width / 2 : d.targetX).strength(hasLinks ? 0.04 : 0.36))
      .force("y", d3.forceY((d) => hasLinks ? height / 2 : d.targetY).strength(hasLinks ? 0.04 : 0.36))
      .force("collide", d3.forceCollide().radius((d) => radiusFor(d) + 10));
    const link = svg.append("g").selectAll("line").data(links).join("line")
      .attr("stroke", (d) => colorRelation(d.type)).attr("stroke-opacity", 0.46).attr("stroke-width", 1.5);
    const node = svg.append("g").selectAll("g").data(nodes).join("g").attr("class", "node").call(
      d3.drag()
        .on("start", (event, d) => { if (!event.active) simulation.alphaTarget(0.25).restart(); d.fx = d.x; d.fy = d.y; })
        .on("drag", (event, d) => { d.fx = event.x; d.fy = event.y; })
        .on("end", (event, d) => { if (!event.active) simulation.alphaTarget(0); d.fx = null; d.fy = null; })
    );
    const circle = node.append("circle")
      .attr("r", (d) => radiusFor(d))
      .attr("fill", "#050505")
      .attr("stroke", (d) => colorRole(d))
      .attr("stroke-dasharray", (d) => d.cycle_member === "true" ? "3 2" : null)
      .attr("stroke-width", (d) => d.graph_role === "bridge" ? 2.8 : 2);
    node.append("text").attr("text-anchor", "middle").attr("y", -3).attr("fill", "#ededed").attr("font-size", 12).attr("font-family", "ui-monospace, SFMono-Regular, Menlo, monospace").text((d) => String(d.id).slice(0, 10));
    node.append("text").attr("text-anchor", "middle").attr("y", 14).attr("fill", "#8b8b8b").attr("font-size", 10).text((d) => String(d.graph_role || "bead").slice(0, 12));
    node.append("title").text((d) => (d.label || d.id) + "\\n" + sizeMetric + ": " + num(d[sizeMetric]));
    const showDetail = (d) => {
      const rows = [
        ["PageRank", d.pagerank],
        ["Betweenness", d.betweenness],
        ["HITS hub", d.hub_score],
        ["HITS authority", d.authority_score],
        ["Critical path", d.critical_path_score],
        ["Eigenvector", d.eigenvector],
        ["In degree", d.in_degree],
        ["Out degree", d.out_degree],
        ["Topo order", d.topological_index],
        ["Cycle", d.cycle_member === "true" ? "yes" : "no"],
      ].map(([label, value]) => "<dt>" + esc(label) + "</dt><dd>" + esc(value ?? "0") + "</dd>").join("");
      detail.innerHTML = "<h2>" + esc(d.id) + "</h2><p>" + esc(d.label || "No label returned by BV.") + "</p><dl>" + rows + "</dl><p class='metric-note'>Node size follows " + esc(sizeMetric) + ". Ring color marks BV role: bridge, hub, authority, keystone, cycle, or status.</p>";
    };
    node.on("click", (event, d) => showDetail(d)).on("mouseenter", (event, d) => showDetail(d));
    if (nodes[0]) showDetail(nodes[0]);
    metricSelect.addEventListener("change", () => {
      sizeMetric = metricSelect.value;
      circle.attr("r", (d) => radiusFor(d));
      simulation.force("collide", d3.forceCollide().radius((d) => radiusFor(d) + 10));
      simulation.alpha(0.35).restart();
      const selected = nodes.find((d) => d.id === detail.querySelector("h2")?.textContent) || nodes[0];
      if (selected) showDetail(selected);
    });
    simulation.on("tick", () => {
      link.attr("x1", (d) => d.source.x).attr("y1", (d) => d.source.y).attr("x2", (d) => d.target.x).attr("y2", (d) => d.target.y);
      node.attr("transform", (d) => \`translate(\${d.x},\${d.y})\`);
    });
</template>
</body>
</html>`;
}

function bvGraphExport(
  cwd: string,
  format: "html" | "svg",
  preset: string,
): { ok: true; body: string } | { ok: false; error: string } {
  const dir = mkdtempSync(join(tmpdir(), "company-os-bv-graph-"));
  const out = join(dir, `graph.${format}`);
  try {
    const result = spawnSync(
      "bv",
      ["-export-graph", out, "-graph-preset", preset, "-graph-title", "Company OS Beads Graph"],
      {
        cwd,
        encoding: "utf8",
        maxBuffer: MAX_OUTPUT_BYTES,
        timeout: COMMAND_TIMEOUT_MS,
      },
    );
    if (result.error) return { ok: false, error: result.error.message };
    if (result.status !== 0) {
      return {
        ok: false,
        error: truncate(
          result.stderr || result.stdout || `bv export exited with status ${result.status}`,
        ),
      };
    }
    return { ok: true, body: readFileSync(out, "utf8") };
  } catch (error) {
    return {
      ok: false,
      error: error instanceof Error ? error.message : "failed to export bv graph",
    };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

function buildGraphStats(projection: GraphProjection, commands: Record<string, JsonCommandResult>) {
  const outgoing = new Set(projection.edges.map((edge) => edge.from));
  const incoming = new Set(projection.edges.map((edge) => edge.to));
  const relation_counts: Record<string, number> = {};
  for (const edge of projection.edges)
    relation_counts[edge.relation] = (relation_counts[edge.relation] ?? 0) + 1;
  return {
    node_count: projection.nodes.length,
    edge_count: projection.edges.length,
    truncation: projection.truncation,
    truncation_notice: graphTruncationNotice(projection.truncation),
    unique_relation_count: Object.keys(relation_counts).length,
    orphan_node_count: projection.nodes.filter(
      (node) => !outgoing.has(node.id) && !incoming.has(node.id),
    ).length,
    command_count: Object.keys(commands).length,
    command_ready_count: Object.values(commands).filter((command) => command.ok).length,
    relation_counts,
    export_formats: ["json", "stats", "dot", "csv", "mermaid", "neo4j", "svg", "html", "d3-html"],
  };
}

async function queryReputation(candidate: BeadCandidate): Promise<ReputationSnapshot> {
  // Tasks are work records, not supported reputation subjects. Do not invent a score.
  return {
    ...parseSentinelReputation(null, false, `task:${candidate.id}`),
    error: "Agent identity is required for outcome reputation",
  };
}

/** POST /api/beads-viewer - allowlisted local br mutations for Workspace Beads. */
export async function POST(request: Request) {
  // Beads mutations are governed: operator gate, then principal session,
  // then a fail-closed governance receipt — only then does `br` run.
  if (!verifyOperatorToken(request)) return unauthorizedResponse("json");

  const contentLength = Number(request.headers.get("content-length") ?? 0);
  if (contentLength > MAX_ACTION_BODY_BYTES) {
    return NextResponse.json(
      { error: "request body too large" },
      { status: 413, headers: { "Cache-Control": "no-store" } },
    );
  }

  let payload: JsonObject;
  try {
    const text = await request.text();
    if (text.length > MAX_ACTION_BODY_BYTES) throw new Error("request body too large");
    const parsed = JSON.parse(text || "{}");
    if (!isRecordValue(parsed)) throw new Error("body must be a JSON object");
    payload = parsed;
  } catch (error) {
    return NextResponse.json(
      { error: error instanceof Error ? error.message : "invalid JSON body" },
      { status: 400, headers: { "Cache-Control": "no-store" } },
    );
  }

  const forgedKey = forbiddenIdentityKey(payload);
  if (forgedKey) {
    return NextResponse.json(
      {
        error: `"${forgedKey}" cannot be supplied: the acting identity is derived from the authenticated principal session`,
      },
      { status: 400, headers: { "Cache-Control": "no-store" } },
    );
  }

  const principalSession = await resolveCompanyPrincipalSession(request);
  const resolved = await resolveBeadsPrincipalSession(principalSession, validatePrincipalSession);
  if (!resolved.ok) {
    return NextResponse.json(
      { error: resolved.error },
      { status: resolved.status, headers: { "Cache-Control": "no-store" } },
    );
  }

  const spec = buildBeadsAction(payload, resolved.principal);
  if ("error" in spec) {
    return NextResponse.json(
      { error: spec.error },
      { status: 400, headers: { "Cache-Control": "no-store" } },
    );
  }

  // Evaluate close gates before execution, but defer the refusal until after
  // the outbox attempt exists so gate failures are durable and queryable.
  let closeGate: { failed: boolean; message: string; failing: string[]; digest: string } | null =
    null;
  if (spec.action === "close") {
    const beadId = actionId(payload)!;
    const gates = parseJsonCommand("br", ["gate", "list", beadId, "--robot"], repoRootFromCwd());
    const digest = evidenceDigest({
      ok: gates.ok,
      status: gates.status ?? null,
      data: gates.data ?? null,
    });
    if (!gates.ok) {
      closeGate = {
        failed: true,
        message: "close refused: gate ledger unreadable",
        failing: [],
        digest,
      };
    } else {
      const failing = failingGateNames(asRecord(gates.data)?.results);
      closeGate = {
        failed: failing.length > 0,
        message:
          failing.length > 0
            ? `close blocked by failing gates: ${failing.join(", ")}`
            : "gates passed",
        failing,
        digest,
      };
    }
  }

  const receipt = beadsMutationReceipt(
    resolved.principal,
    spec.action,
    spec.command,
    spec.args,
    actionId(payload),
  );
  const persisted = await persistMutationReceipt(resolved, receipt);
  if (!persisted.ok) {
    return NextResponse.json(
      { error: `mutation refused: governance receipt could not be written (${persisted.error})` },
      { status: 502, headers: { "Cache-Control": "no-store" } },
    );
  }

  const outboxAction = spec.action === "claim" || spec.action === "close" ? spec.action : null;
  let outboxOperationId: string | null = null;
  let outboxExecutionKey: string | null = null;
  if (outboxAction) {
    const taskId = actionTaskId(payload);
    const beadId = actionId(payload);
    const idempotencyKey = actionString(payload, "idempotency_key", 256);
    const runId = actionString(payload, "run_id", 64);
    if (
      !taskId ||
      !beadId ||
      !idempotencyKey ||
      (outboxAction === "close" && (!runId || !UUID_RE.test(runId)))
    ) {
      return NextResponse.json(
        {
          error:
            "claim/close requires valid task_id and idempotency_key; close also requires its successful correlated run_id",
        },
        { status: 400, headers: { "Cache-Control": "no-store" } },
      );
    }
    const prepared = await prepareOutbox(
      resolved,
      outboxAction,
      beadId,
      taskId,
      idempotencyKey,
      runId || undefined,
    );
    if (!prepared.ok) {
      return NextResponse.json(
        { error: `mutation refused: Beads outbox preparation failed (${prepared.error})` },
        { status: 409, headers: { "Cache-Control": "no-store" } },
      );
    }
    outboxOperationId = prepared.operationId;
    outboxExecutionKey = evidenceDigest({
      idempotency_key: idempotencyKey,
      operation_id: prepared.operationId,
    });
  }

  if (outboxOperationId && outboxExecutionKey) {
    const begun = await beginOutbox(resolved, outboxOperationId, outboxExecutionKey);
    if (!begun.ok) {
      return NextResponse.json(
        {
          error: `Beads execution could not begin (${begun.error})`,
          operation_id: outboxOperationId,
        },
        { status: 409, headers: { "Cache-Control": "no-store" } },
      );
    }
    if (!begun.created && begun.operationStatus === "applied") {
      return NextResponse.json(
        {
          schema: "company_os.beads_viewer.action.v2",
          generated_at: new Date().toISOString(),
          principal: resolved.principal,
          receipt: { recorded: true, action: receipt.action, subject_id: receipt.subject_id },
          outbox: {
            operation_id: outboxOperationId,
            attempt_id: begun.attemptId,
            idempotent_replay: true,
          },
          result: { ok: true, idempotent_replay: true },
        },
        { status: 200, headers: { "Cache-Control": "no-store" } },
      );
    }
    if (!begun.created) {
      return NextResponse.json(
        {
          error: `Beads execution is already ${begun.operationStatus || "started"}; reconcile the durable attempt before any retry`,
          operation_id: outboxOperationId,
          attempt_id: begun.attemptId,
        },
        { status: 409, headers: { "Cache-Control": "no-store" } },
      );
    }
  }

  if (outboxOperationId && closeGate?.failed) {
    const observed = await observeOutbox(resolved, outboxOperationId, {
      classification: "gate_failed",
      external_status: "unknown",
      exit_code: null,
      result_digest: evidenceDigest({ kind: "gate_failure", failing: closeGate.failing }),
      gate_evidence_digest: closeGate.digest,
    });
    return NextResponse.json(
      {
        error: observed.ok
          ? closeGate.message
          : `${closeGate.message}; outbox settlement failed (${observed.error})`,
        failing_gates: closeGate.failing,
        operation_id: outboxOperationId,
      },
      { status: observed.ok ? 409 : 502, headers: { "Cache-Control": "no-store" } },
    );
  }

  const result = runBeadsAction(repoRootFromCwd(), spec);
  // The ledger just changed: serving a cached read after this would show the
  // operator a board that does not include the write they just made.
  beadsCommandCache.invalidate();
  if (outboxOperationId) {
    const classification = result.ok
      ? "applied"
      : result.status == null
        ? "ambiguous"
        : "command_failed";
    const observation: OutboxObservation = {
      classification,
      external_status: result.ok
        ? outboxAction === "claim"
          ? "in_progress"
          : "closed"
        : "unknown",
      exit_code: result.status ?? null,
      result_digest: evidenceDigest({
        ok: result.ok,
        status: result.status ?? null,
        error_present: Boolean(result.error),
      }),
    };
    if (outboxAction === "close" && closeGate) observation.gate_evidence_digest = closeGate.digest;
    const observed = await observeOutbox(resolved, outboxOperationId, observation);
    if (!observed.ok) {
      return NextResponse.json(
        {
          error: `Beads command outcome requires reconciliation (${observed.error})`,
          operation_id: outboxOperationId,
          result,
        },
        { status: 502, headers: { "Cache-Control": "no-store" } },
      );
    }
  }
  return NextResponse.json(
    {
      schema: "company_os.beads_viewer.action.v2",
      generated_at: new Date().toISOString(),
      principal: resolved.principal,
      receipt: { recorded: true, action: receipt.action, subject_id: receipt.subject_id },
      outbox: outboxOperationId ? { operation_id: outboxOperationId } : null,
      result,
    },
    { status: result.ok ? 200 : 502, headers: { "Cache-Control": "no-store" } },
  );
}

/** GET /api/beads-viewer - bounded local Beads / beads_viewer robot snapshot. */
export async function GET(request: Request) {
  const cwd = repoRootFromCwd();
  const searchParams = new URL(request.url).searchParams;
  const format = searchParams.get("format") ?? "json";
  const mode = searchParams.get("mode") ?? "fast";
  const graphPreset = safeGraphPreset(searchParams.get("graph_preset"));

  if (format === "svg") {
    const exported = bvGraphExport(cwd, "svg", graphPreset);
    if (!exported.ok) {
      return NextResponse.json(
        { error: exported.error },
        { status: 502, headers: { "Cache-Control": "no-store" } },
      );
    }
    return new Response(exported.body, {
      headers: {
        "Cache-Control": "no-store",
        "Content-Disposition": 'inline; filename="beads-viewer-graph.svg"',
        "Content-Type": "image/svg+xml; charset=utf-8",
        "X-Frame-Options": "SAMEORIGIN",
      },
    });
  }

  const activeSpecs = commandSpecsForMode(mode, format);
  const commands = await buildCommands(cwd, activeSpecs);
  const projection = buildGraphProjection(commands);
  const stats = buildGraphStats(projection, commands);
  const runtimeCompatibility = await detectBeadsRuntime(cwd);

  if (format === "html") {
    return new Response(renderD3StandaloneGraphHtml(projection, stats), {
      headers: {
        "Cache-Control": "no-store",
        "Content-Disposition": 'inline; filename="beads-viewer-graph.html"',
        "Content-Type": "text/html; charset=utf-8",
        "X-Frame-Options": "SAMEORIGIN",
      },
    });
  }

  if (format === "d3-html") {
    return new Response(renderD3StandaloneGraphHtml(projection, stats), {
      headers: {
        "Cache-Control": "no-store",
        "Content-Disposition": 'inline; filename="beads-viewer-d3-graph.html"',
        "Content-Type": "text/html; charset=utf-8",
        "X-Frame-Options": "SAMEORIGIN",
      },
    });
  }

  if (format === "stats") {
    return NextResponse.json(
      {
        schema: "company_os.beads_viewer.graph_stats.v1",
        generated_at: new Date().toISOString(),
        cwd,
        stats,
      },
      { headers: { "Cache-Control": "no-store" } },
    );
  }

  if (format === "dot") {
    return new Response(renderGraphDot(projection), {
      headers: {
        "Cache-Control": "no-store",
        "Content-Disposition": 'attachment; filename="beads-viewer-graph.dot"',
        "Content-Type": "text/vnd.graphviz; charset=utf-8",
      },
    });
  }

  if (format === "csv") {
    return new Response(renderGraphCsv(projection), {
      headers: {
        "Cache-Control": "no-store",
        "Content-Disposition": 'attachment; filename="beads-viewer-graph.csv"',
        "Content-Type": "text/csv; charset=utf-8",
      },
    });
  }

  if (format === "mermaid") {
    return new Response(renderGraphMermaid(projection), {
      headers: {
        "Cache-Control": "no-store",
        "Content-Disposition": 'attachment; filename="beads-viewer-graph.mmd"',
        "Content-Type": "text/plain; charset=utf-8",
      },
    });
  }

  if (format === "neo4j") {
    return NextResponse.json(
      {
        schema: "company_os.beads_viewer.neo4j_graph.v1",
        generated_at: new Date().toISOString(),
        cwd,
        ...renderNeo4jGraphJson(projection),
      },
      { headers: { "Cache-Control": "no-store" } },
    );
  }

  if (format !== "json") {
    return NextResponse.json(
      { error: "format must be one of json, stats, dot, csv, mermaid, neo4j, svg, html, d3-html" },
      { status: 400 },
    );
  }

  const includeReputation = mode === "full" || mode === "reputation";
  const candidates = includeReputation
    ? Array.from(
        collectBeadCandidates(
          commands.next?.data,
          collectBeadCandidates(commands.triage?.data, collectBeadCandidates(commands.ready?.data)),
        ).values(),
      ).slice(0, MAX_REPUTATION_CANDIDATES)
    : [];
  const reputationEntries = await Promise.all(candidates.map(queryReputation));
  const reputation = Object.fromEntries(
    candidates.map((candidate, index) => [candidate.id, reputationEntries[index]]),
  );
  const reputationRouting = {
    approval: candidates
      .filter((candidate) => reputation[candidate.id]?.route === "approval")
      .map((candidate) => candidate.id),
    review: candidates
      .filter((candidate) => reputation[candidate.id]?.route === "review")
      .map((candidate) => candidate.id),
    ready: candidates
      .filter((candidate) => reputation[candidate.id]?.route === "ready")
      .map((candidate) => candidate.id),
  };

  return NextResponse.json(
    {
      schema: "company_os.beads_viewer.workspace.v2",
      generated_at: new Date().toISOString(),
      cwd,
      mode,
      runtime: runtimeCompatibility,
      loaded_command_count: activeSpecs.length,
      command_specs: COMMAND_SPECS.map(({ key, label, area, command, args, required }) => ({
        key,
        label,
        area,
        command: [command, ...args].join(" "),
        required: Boolean(required),
      })),
      commands,
      graph_export: {
        formats: stats.export_formats,
        stats,
        projection,
      },
      reputation,
      reputation_routing: reputationRouting,
    },
    {
      headers: { "Cache-Control": "no-store" },
    },
  );
}
