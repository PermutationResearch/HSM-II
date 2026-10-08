// Private, bounded retry context. No credentials or context are projected to
// status/model output; only approved effect results reach the continuation.
import { GovernanceError, sha256Digest } from "./company-os.ts";

export type StoredRoute = { method: "GET" | "POST"; path: string; body?: unknown };
export type PendingCall = {
  id: string;
  run_id: string;
  approval_id: string;
  phase: string;
  context_json: string;
  result_json: string | null;
};
export type CallContext = {
  toolName: string;
  input: unknown;
  risk: number;
  request: StoredRoute | Record<string, StoredRoute>;
  resultStatuses: readonly number[];
};
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;

// JSON semantics stay unchanged for arrays, strings and omitted values. Only
// object key order is normalized, including nested request bodies and inputs.
function canonicalJson(value: unknown): string {
  return JSON.stringify(value, (_key, item: unknown) => {
    if (item === null || typeof item !== "object" || Array.isArray(item)) return item;
    return Object.fromEntries(Object.entries(item).sort(([left], [right]) => left < right ? -1 : left > right ? 1 : 0));
  });
}

export class ApprovalContinuation {
  constructor(private readonly sql: SqlStorage) {
    sql.exec(`CREATE TABLE IF NOT EXISTS pi_pending_calls (
      id TEXT PRIMARY KEY, run_id TEXT NOT NULL, approval_id TEXT NOT NULL,
      phase TEXT NOT NULL, context_json TEXT NOT NULL, result_json TEXT
    )`);
  }

  async capture(runId: string, approvalId: string, context: CallContext, rejected = false): Promise<void> {
    const serialized = JSON.stringify(context);
    if (!UUID.test(approvalId) || serialized.length > 262144 || this.rows(runId).length >= 16) {
      this.sql.exec(
        "INSERT OR REPLACE INTO pi_pending_calls(id,run_id,approval_id,phase,context_json) VALUES(?,?,'','invalid','{}')",
        `${runId}:invalid`, runId,
      );
      throw new GovernanceError("pending approval context could not be retained safely");
    }
    const id = (await this.recorded(runId, context))?.id ?? `${runId}:${await sha256Digest(canonicalJson(context))}`;
    this.sql.exec(`INSERT INTO pi_pending_calls(id,run_id,approval_id,phase,context_json) VALUES(?,?,?,?,?)
      ON CONFLICT(id) DO UPDATE SET approval_id=excluded.approval_id,
      phase=CASE WHEN pi_pending_calls.phase IN ('done','continued','executing','uncertain') THEN pi_pending_calls.phase ELSE excluded.phase END`,
      id, runId, approvalId, rejected ? "rejected" : "pending", serialized,
    );
  }

  async recorded(runId: string, context: CallContext): Promise<PendingCall | undefined> {
    const canonical = canonicalJson(context);
    const id = `${runId}:${await sha256Digest(canonical)}`;
    const exact = this.sql.exec<PendingCall>("SELECT * FROM pi_pending_calls WHERE id=?", id).toArray()[0];
    if (exact) return exact;
    // Pre-canonical versions used insertion-order JSON hashes. Preserve their
    // rows and phases; compare the stored context rather than replacing them.
    return this.rows(runId).find(row => canonicalJson(JSON.parse(row.context_json)) === canonical);
  }

  rows(runId: string): PendingCall[] {
    return this.sql.exec<PendingCall>("SELECT * FROM pi_pending_calls WHERE run_id=? ORDER BY id", runId).toArray();
  }

  ids(runId: string): string[] {
    return [...new Set(this.rows(runId)
      .filter(row => row.phase === "pending" || row.phase === "executing")
      .map(row => row.approval_id))];
  }

  refusal(runId: string): string | undefined {
    const rows = this.rows(runId);
    if (rows.some(row => row.phase === "invalid")) {
      return "The pending approval could not be retained safely, so that call was not admitted. Previously completed calls retain their Company OS receipts.";
    }
    if (rows.some(row => row.phase === "rejected")) {
      return "Human approval rejected the pending exact call, so that call was not executed. Previously completed calls retain their Company OS receipts.";
    }
    if (rows.some(row => row.phase === "uncertain" || row.phase === "executing")) {
      return "Effect outcome is unknown after an interrupted approved call. Review Company OS receipts; this call will not be repeated automatically.";
    }
    return undefined;
  }

  pendingAgain(id: string, approvalId: string): void {
    if (!UUID.test(approvalId)) {
      this.phase(id, "invalid");
      return;
    }
    this.sql.exec("UPDATE pi_pending_calls SET phase='pending',approval_id=? WHERE id=?", approvalId, id);
  }

  phase(id: string, phase: string, result?: unknown): void {
    this.sql.exec("UPDATE pi_pending_calls SET phase=?,result_json=? WHERE id=?", phase, result === undefined ? null : JSON.stringify(result), id);
  }

  hasDone(runId: string): boolean {
    return this.rows(runId).some(row => row.phase === "done");
  }

  continued(runId: string): void {
    this.sql.exec("UPDATE pi_pending_calls SET phase='continued' WHERE run_id=? AND phase='done'", runId);
  }
}
