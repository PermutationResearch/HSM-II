import { ApprovalRequiredError, CompanyOsMcpApiError } from "./client.js";

/**
 * Stable failure kinds of the operator CLI. Each kind owns one exit code, so a
 * caller (a script or a coding agent) can branch on `$?` without parsing
 * stderr. The table is published by `company-os schema`; codes never change
 * meaning once shipped.
 */
export type CliErrorKind =
  | "error"
  | "usage"
  | "auth_required"
  | "confirmation_required"
  | "approval_pending"
  | "not_found"
  | "conflict"
  | "policy_denied"
  | "unavailable"
  | "check_failed";

export type ExitCodeContract = { kind: CliErrorKind; code: number; retryable: boolean; meaning: string };

export const EXIT_CODES: readonly ExitCodeContract[] = [
  { kind: "error", code: 1, retryable: false, meaning: "Unexpected failure, including a host defect (HTTP 500); read the message." },
  { kind: "usage", code: 2, retryable: false, meaning: "Bad command, flag, or argument (also HTTP 400/422 input refusals)." },
  { kind: "auth_required", code: 3, retryable: false, meaning: "Not signed in, or the session expired or was revoked (HTTP 401)." },
  { kind: "confirmation_required", code: 4, retryable: false, meaning: "A mutating command ran without --confirm in strict mode." },
  { kind: "approval_pending", code: 5, retryable: false, meaning: "The host accepted the request but parked it for a human approval." },
  { kind: "not_found", code: 6, retryable: false, meaning: "The named company, task, run, approval, or receipt does not exist (HTTP 404)." },
  { kind: "conflict", code: 7, retryable: false, meaning: "Idempotency-key reuse or stale state (HTTP 409/412)." },
  { kind: "policy_denied", code: 8, retryable: false, meaning: "Principal, Gate, spend, or policy refusal (HTTP 403)." },
  { kind: "unavailable", code: 9, retryable: true, meaning: "Host unreachable, timed out, rate limited, or 502/503/504; safe to retry." },
  { kind: "check_failed", code: 10, retryable: false, meaning: "doctor or verify ran and found a failing check or drift." },
];

const BY_KIND = new Map(EXIT_CODES.map((entry) => [entry.kind, entry]));

export function exitCodeFor(kind: CliErrorKind): number {
  return BY_KIND.get(kind)?.code ?? 1;
}

/** A local argument error. The message names the problem; `command` scopes the hint. */
export class CliUsageError extends Error {
  readonly command?: string;

  constructor(message: string, command?: string) {
    super(message);
    this.name = "CliUsageError";
    this.command = command;
  }
}

export type ClassifiedError = {
  kind: CliErrorKind;
  exitCode: number;
  retryable: boolean;
  /** The one command most likely to move the caller forward. */
  hint?: string;
  payload: Record<string, unknown>;
};

const AUTH_MESSAGE = /not logged in|session (?:for .+ )?has expired|expired or was revoked|run `compan(?:y-)?os login`/i;
const NETWORK_CODES = new Set(["ECONNREFUSED", "ECONNRESET", "ENOTFOUND", "EAI_AGAIN", "ETIMEDOUT", "EHOSTUNREACH", "ENETUNREACH", "UND_ERR_CONNECT_TIMEOUT", "UND_ERR_SOCKET"]);

function networkFailure(error: unknown): boolean {
  if (!(error instanceof Error)) return false;
  if (error.name === "TimeoutError" || error.name === "AbortError") return true;
  if (error instanceof TypeError && /fetch failed/i.test(error.message)) return true;
  const code = (error as { code?: unknown }).code ?? (error as { cause?: { code?: unknown } }).cause?.code;
  return typeof code === "string" && NETWORK_CODES.has(code);
}

function apiKind(status: number): CliErrorKind {
  if (status === 401) return "auth_required";
  if (status === 403) return "policy_denied";
  if (status === 404) return "not_found";
  if (status === 409 || status === 412) return "conflict";
  if (status === 400 || status === 422) return "usage";
  // A plain 500 is a host defect (for example a missing database grant):
  // retrying cannot fix it, so it is not "unavailable".
  if (status === 408 || status === 429 || (status >= 502 && status <= 504)) return "unavailable";
  return "error";
}

function withConfirm(argv: readonly string[]): string {
  const boundary = argv.indexOf("--");
  const head = boundary < 0 ? [...argv] : argv.slice(0, boundary);
  const tail = boundary < 0 ? [] : argv.slice(boundary);
  return ["company-os", ...head.filter((token) => token !== "--dry-run"), "--confirm", ...tail].map(shellWord).join(" ");
}

function shellWord(word: string): string {
  return /^[A-Za-z0-9_./:=@,+-]+$/.test(word) ? word : `'${word.replaceAll("'", "'\\''")}'`;
}

/** What the CLI knows about the command that failed, for its hint. */
export type ErrorContext = {
  /** Canonical command path, e.g. `task show`. */
  command?: string;
  /** The list command for the same resource, e.g. `task list`, when one exists. */
  listCommand?: string;
};

function hintFor(kind: CliErrorKind, argv: readonly string[], context: ErrorContext): string | undefined {
  switch (kind) {
    case "usage":
      return context.command ? `company-os ${context.command} --help` : "company-os --help";
    case "auth_required":
      return "company-os login";
    case "confirmation_required":
      return withConfirm(argv);
    case "not_found":
      return context.listCommand ? `company-os ${context.listCommand}` : undefined;
    case "conflict":
      return "Retry the exact original request, or choose a new --idempotency-key for a different intent.";
    case "unavailable":
      return "company-os doctor";
    default:
      return undefined;
  }
}

function hostDetail(error: unknown): string | undefined {
  if (!(error instanceof CompanyOsMcpApiError) || error.body === null || typeof error.body !== "object") return undefined;
  const detail = (error.body as { detail?: unknown }).detail;
  if (typeof detail !== "string") return undefined;
  const text = detail.replace(/\s+/g, " ").trim();
  return text && text.length <= 600 ? text : undefined;
}

/**
 * Map any thrown value to its stable kind, exit code, hint, and the stderr
 * payload. The payload keeps the historical `error` values
 * (`approval_required`, `company_os_api_error`, `company_os_cli_error`) so
 * existing parsers keep working; `kind`, `exit_code`, `retryable`, and `hint`
 * are additive.
 */
export function classifyError(error: unknown, argv: readonly string[] = [], context: ErrorContext = {}): ClassifiedError {
  let kind: CliErrorKind;
  let payload: Record<string, unknown>;
  if (error instanceof ApprovalRequiredError) {
    kind = "confirmation_required";
    payload = { error: "approval_required", message: error.message };
  } else if (error instanceof CompanyOsMcpApiError) {
    kind = apiKind(error.status);
    payload = { error: "company_os_api_error", status: error.status, message: error.message, body: error.body };
  } else {
    const message = error instanceof Error ? error.message : String(error);
    kind = error instanceof CliUsageError
      ? "usage"
      : networkFailure(error)
        ? "unavailable"
        : AUTH_MESSAGE.test(message)
          ? "auth_required"
          : "error";
    payload = { error: "company_os_cli_error", message };
  }
  const contract = BY_KIND.get(kind) ?? BY_KIND.get("error")!;
  // The host's own remediation (`detail` on a refusal) beats a canned hint.
  // A usage error names its own command (or none, for an unknown command).
  const hint = hostDetail(error) ?? hintFor(kind, argv, error instanceof CliUsageError ? { command: error.command } : context);
  return {
    kind,
    exitCode: contract.code,
    retryable: contract.retryable,
    hint,
    payload: { ...payload, kind, exit_code: contract.code, retryable: contract.retryable, ...(hint ? { hint } : {}) },
  };
}

const PENDING_VALUES = new Set(["awaiting_approval", "pending_approval", "approval_pending"]);

/**
 * A successful response that parked the action for a human. The payload is
 * still printed; the exit code says "not done yet" without calling it a failure.
 */
export function approvalPendingOutcome(value: unknown): boolean {
  if (value === null || typeof value !== "object" || Array.isArray(value)) return false;
  const record = value as Record<string, unknown>;
  return [record.decision, record.status, record.outcome].some(
    (field) => typeof field === "string" && PENDING_VALUES.has(field.trim().toLowerCase()),
  );
}
