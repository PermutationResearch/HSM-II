import { isStringValue } from "./json-value";

/** Read-only projection. A suggested review link never supplies mutation authority. */
export type AttentionRecord = {
  kind: string; id: string; title: string; state: string; priority?: number;
  owner?: string | null; evidence?: string[]; taskId?: string; reviewVersion?: string;
};
export type AttentionEntry = AttentionRecord & {
  key: string; category: "approval" | "blocked" | "failure" | "review";
  owner: string; evidence: string[];
  permittedAction: { id: "inspect"; label: string; href: string };
};
export function projectAttentionInbox(records: AttentionRecord[]): AttentionEntry[] {
  const entries = new Map<string, AttentionEntry>();
  for (const record of records) {
    const category = record.kind === "failure" || record.kind === "resilience_alert" ? "failure"
      : record.state === "blocked" ? "blocked"
      : ["done", "closed", "completed", "succeeded"].includes(record.state) ? "review" : "approval";
    const key = `${record.kind}:${record.id}${category === "review" && record.reviewVersion ? `:${record.reviewVersion}` : ""}`;
    const taskId = record.taskId ?? (record.kind === "task" ? record.id : undefined);
    entries.set(key, { ...record, key, category, owner: record.owner || "Owner not recorded",
      evidence: record.evidence?.length ? record.evidence : [`${record.kind}:${record.id}`, `Recorded state: ${record.state}`],
      permittedAction: { id: "inspect", label: category === "review" ? "Review outcome" : "Inspect evidence",
        href: taskId ? `/workspace/task-workspaces?task=${encodeURIComponent(taskId)}` : "/workspace/governance" },
    });
  }
  return [...entries.values()].sort((a,b) => (b.priority ?? 0) - (a.priority ?? 0) || a.key.localeCompare(b.key));
}

export type AttentionReviewState = { revision: number; reviewed: string[] };
/** A review acknowledgement is personal presentation state, not task completion. */
export async function loadAttentionReviews(api: string, companyId: string, sessionKey: string, fetchImpl = fetch): Promise<AttentionReviewState> {
  const response = await fetchImpl(`${api}/api/company/companies/${encodeURIComponent(companyId)}/thread-sessions`);
  if (!response.ok) throw new Error(`Review state unavailable (${response.status})`);
  const body = await response.json();
  const row = body.sessions?.find((value: { session_key?: string; company_id?: string }) => value.session_key === sessionKey && value.company_id === companyId);
  if (!row) return { revision: 0, reviewed: [] };
  const state = row.state;
  if (state?.schema !== "hsm.attention.review.v1" || !Number.isSafeInteger(state.revision) || !Array.isArray(state.reviewed) || !state.reviewed.every(isStringValue)) throw new Error("Invalid saved review state");
  return { revision: state.revision, reviewed: state.reviewed };
}
export async function acknowledgeAttentionReview(api: string, companyId: string, sessionKey: string, current: AttentionReviewState, key: string, fetchImpl = fetch): Promise<AttentionReviewState> {
  const next = { revision: current.revision + 1, reviewed: [...new Set([...current.reviewed, key])] };
  const response = await fetchImpl(`${api}/api/company/companies/${encodeURIComponent(companyId)}/thread-sessions`, {
    method: "PUT", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ session_key: sessionKey,
      title: "Attention review acknowledgements", expected_state_revision: current.revision, is_active: true,
      state: { schema: "hsm.attention.review.v1", ...next } }),
  });
  if (response.status === 409) throw new Error("Review state changed in another window. Refresh before reviewing.");
  if (!response.ok) throw new Error(`Review acknowledgement failed (${response.status})`);
  const body = await response.json();
  if (body.session?.company_id !== companyId || body.session?.session_key !== sessionKey || body.session?.state?.revision !== next.revision) throw new Error("Review acknowledgement was not confirmed");
  return next;
}
