import type { createCompanyOsToolHandlers } from "./client.js";

type Tools = ReturnType<typeof createCompanyOsToolHandlers>;

export type TodayRow = {
  rank: number;
  kind: string;
  text: string;
  next: string;
  id?: string;
  age: string;
};
export type TodayReport = {
  schema: "company_os.today.v1";
  company_id?: string;
  needs: TodayRow[];
  running: TodayRow[];
};

export type TodayInput = {
  approvals: Array<Record<string, unknown>>;
  failedRuns: Array<Record<string, unknown>>;
  waitingTasks: Array<Record<string, unknown>>;
  runningRuns: Array<Record<string, unknown>>;
};

/** Enough runs to see past one failure that repeats. */
const FAILURES_READ = 200;

const epoch = (value: unknown): number | undefined => {
  const ms = typeof value === "string" ? Date.parse(value) : Number.NaN;
  return Number.isFinite(ms) ? Math.floor(ms / 1000) : undefined;
};

function age(seconds: number | undefined): string {
  if (seconds === undefined) return "";
  if (seconds < 3600) return `${Math.max(1, Math.round(seconds / 60))}m`;
  if (seconds < 86400) return `${Math.round(seconds / 3600)}h`;
  return `${Math.round(seconds / 86400)}d`;
}

const words = (value: unknown) => String(value ?? "").replaceAll("_", " ");
const text = (value: unknown) =>
  typeof value === "string" && value.trim() ? value.trim() : undefined;

/**
 * Pure ranking of what needs a human, most urgent first. The order is the
 * product decision: decide approvals, then look at failures, then pick up
 * tasks waiting on an admin. Each row carries the one command that acts on it.
 */
export function buildToday(
  input: TodayInput,
  now: number,
  companyId?: string,
  limit = 5,
): TodayReport {
  const needs: TodayRow[] = [];
  const at = (value: unknown) => {
    const seconds = epoch(value);
    return age(seconds === undefined ? undefined : now - seconds);
  };
  for (const approval of input.approvals) {
    const expires = epoch(approval.expires_at);
    if (expires !== undefined && expires <= now) continue;
    const id = String(approval.id ?? "");
    const reason =
      text(approval.policy_reason) ??
      (text(approval.action_type) ? words(approval.action_type) : "Approval request");
    needs.push({
      rank: 1,
      kind: "approve",
      id,
      text: `${reason} (${text(approval.risk_level) ?? "unknown"} risk)`,
      next: `company-os approval show ${id}`,
      age: at(approval.created_at),
    });
  }
  // Runs come newest first. Those that failed for the same reason share one
  // row, which opens the newest, so that a repeat does not hide other failures.
  const failures = new Map<string, Array<Record<string, unknown>>>();
  for (const run of input.failedRuns) {
    const reason = text(run.summary) ?? "Agent run failed, no reason recorded";
    failures.set(reason, [...(failures.get(reason) ?? []), run]);
  }
  for (const [reason, runs] of [...failures].slice(0, limit)) {
    const id = String(runs[0].id ?? runs[0].run_id ?? "");
    needs.push({
      rank: 2,
      kind: "failed",
      id,
      text: runs.length > 1 ? `(${runs.length}x) ${reason}` : reason,
      next: `company-os why ${id}`,
      age: at(runs[0].finished_at),
    });
  }
  for (const task of input.waitingTasks) {
    const id = String(task.id ?? "");
    const number =
      task.display_number !== undefined && task.display_number !== null
        ? `#${String(task.display_number)} `
        : "";
    needs.push({
      rank: 3,
      kind: "task",
      id,
      text: `${number}${text(task.title) ?? id}`,
      next: `company-os task show ${id}`,
      age: at(task.created_at),
    });
  }
  needs.sort((left, right) => left.rank - right.rank);
  const running = input.runningRuns.map((run) => {
    const id = String(run.id ?? run.run_id ?? "");
    return {
      rank: 4,
      kind: "running",
      id,
      text: text(run.summary) ?? `Agent run ${id.slice(0, 8)}`,
      next: `company-os run events ${id} --follow`,
      age: at(run.started_at),
    };
  });
  return {
    schema: "company_os.today.v1",
    ...(companyId ? { company_id: companyId } : {}),
    needs,
    running,
  };
}

function rows(value: unknown, key: string): Array<Record<string, unknown>> {
  const list =
    value !== null && typeof value === "object"
      ? (value as Record<string, unknown>)[key]
      : undefined;
  return Array.isArray(list)
    ? list.filter((row): row is Record<string, unknown> => row !== null && typeof row === "object")
    : [];
}

/**
 * Gather the four reads from one client. They run one after another: one
 * signed-in client, one access token, no parallel refresh.
 */
export async function gatherToday(
  tools: Tools,
  companyId: string | undefined,
  limit = 5,
): Promise<TodayInput> {
  const approvals = await tools.company_os_list_approvals({
    company_id: companyId,
    status: "pending",
    limit: 50,
  });
  const failedRuns = await tools.company_os_list_agent_runs({
    company_id: companyId,
    status: "error",
    limit: FAILURES_READ,
  });
  const waitingTasks = await tools.company_os_list_tasks({
    company_id: companyId,
    state: "waiting_admin",
    limit,
  });
  const runningRuns = await tools.company_os_list_agent_runs({
    company_id: companyId,
    status: "running",
    limit,
  });
  return {
    approvals: rows(approvals, "approvals"),
    failedRuns: rows(failedRuns, "runs"),
    waitingTasks: rows(waitingTasks, "tasks"),
    runningRuns: rows(runningRuns, "runs"),
  };
}

const clip = (value: string, width: number) =>
  value.length > width ? `${value.slice(0, width - 1)}…` : value;

export function renderToday(report: TodayReport, width = 120): string {
  const textWidth = Math.max(30, width - 52);
  const line = (row: TodayRow) =>
    `  ${row.kind.padEnd(8)} ${clip(row.text, textWidth).padEnd(textWidth)} ${row.age.padStart(4)}  → ${row.next}`;
  const lines = [
    report.needs.length === 0 ? "Needs you: nothing." : `Needs you (${report.needs.length})`,
  ];
  lines.push(...report.needs.map(line));
  lines.push(
    "",
    report.running.length === 0
      ? "Agents running: none."
      : `Agents running (${report.running.length})`,
  );
  lines.push(...report.running.map(line));
  return lines.join("\n");
}
