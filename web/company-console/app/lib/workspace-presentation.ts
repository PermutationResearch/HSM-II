import { companyOsUrl } from "./company-api-url";
import { isRecordValue, isStringValue, isBooleanValue, type JsonValue } from "./json-value";
import { readJsonObject } from "./hsm-query-utils";
import type { HsmTaskRow } from "./hsm-api-types";

export const WORKSPACE_REFERENCE_KINDS = ["task", "chat", "artifact", "approval", "trace", "run"] as const;
export type WorkspaceReferenceKind = (typeof WORKSPACE_REFERENCE_KINDS)[number];
export type WorkspaceReference = { kind: WorkspaceReferenceKind; ref: string };
export type WorkspacePresentation = {
  schema: "hsm.workspace.presentation.v1";
  companyId: string;
  revision: number;
  title: string;
  parked: boolean;
  selectedView: "board" | "chart" | "notebook" | "compare";
  refs: WorkspaceReference[];
};
export type SavedWorkspace = { sessionKey: string; presentation: WorkspacePresentation };

export function parseWorkspacePresentation(value: JsonValue | undefined, companyId: string): WorkspacePresentation | null {
  if (!isRecordValue(value) || value.schema !== "hsm.workspace.presentation.v1" || value.companyId !== companyId
    || !Number.isSafeInteger(value.revision) || Number(value.revision) < 1
    || !isStringValue(value.title) || !isBooleanValue(value.parked)
    || !["board", "chart", "notebook", "compare"].includes(String(value.selectedView))
    || !Array.isArray(value.refs)) return null;
  const refs: WorkspaceReference[] = [];
  for (const ref of value.refs) {
    if (!isRecordValue(ref) || !isStringValue(ref.kind)
      || !isStringValue(ref.ref) || !ref.ref.trim()) return null;
    const kind = WORKSPACE_REFERENCE_KINDS.find(kind => kind === ref.kind);
    if (!kind) return null;
    refs.push({ kind, ref: ref.ref });
  }
  // SAFETY: selectedView was checked against the four supported view names above.
  return {
    schema: "hsm.workspace.presentation.v1", companyId, revision: Number(value.revision),
    title: value.title, parked: value.parked, selectedView: value.selectedView as WorkspacePresentation["selectedView"], refs,
  };
}

/** Parking is a view-state change only. There is deliberately no execution state here. */
export function changeWorkspacePresentation(
  current: WorkspacePresentation,
  patch: Partial<Pick<WorkspacePresentation, "parked" | "selectedView" | "refs" | "title">>,
): WorkspacePresentation {
  if (!Number.isSafeInteger(current.revision + 1)) throw new Error("Workspace revision exhausted");
  return { ...current, ...patch, revision: current.revision + 1 };
}

function root(apiBase: string, companyId: string): string {
  return companyOsUrl(apiBase, `/api/company/companies/${encodeURIComponent(companyId)}/thread-sessions`);
}

export async function loadSavedWorkspaces(apiBase: string, companyId: string, fetchImpl: typeof fetch = fetch): Promise<SavedWorkspace[]> {
  const response = await fetchImpl(root(apiBase, companyId));
  const body = await readJsonObject(response);
  if (!response.ok) throw new Error(`Workspace views could not load (${response.status})`);
  if (!isRecordValue(body) || !Array.isArray(body.sessions)) throw new Error("Workspace API returned an invalid session list");
  return body.sessions.flatMap((session: JsonValue) => {
    if (!isRecordValue(session) || session.company_id !== companyId || !isStringValue(session.session_key)
      || !session.session_key.startsWith("workspace-view:")) return [];
    const presentation = parseWorkspacePresentation(session.state, companyId);
    return presentation ? [{ sessionKey: session.session_key, presentation }] : [];
  });
}

export async function saveWorkspacePresentation(
  apiBase: string, companyId: string, sessionKey: string, next: WorkspacePresentation, fetchImpl: typeof fetch = fetch,
): Promise<SavedWorkspace> {
  if (!sessionKey.startsWith("workspace-view:") || !parseWorkspacePresentation(next, companyId)) {
    throw new Error("Invalid workspace presentation");
  }
  const response = await fetchImpl(root(apiBase, companyId), {
    method: "PUT", headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ session_key: sessionKey, title: next.title, expected_state_revision: next.revision - 1,
      state: next, is_active: true }),
  });
  const body = await readJsonObject(response);
  if (response.status === 409) throw new Error("This workspace changed in another window. Reload before saving.");
  if (!response.ok) throw new Error(isRecordValue(body) && isStringValue(body.error) ? body.error : `Workspace save failed (${response.status})`);
  if (!isRecordValue(body) || !isRecordValue(body.session) || body.session.company_id !== companyId
    || body.session.session_key !== sessionKey) throw new Error("Workspace save returned an invalid receipt");
  const presentation = parseWorkspacePresentation(body.session.state, companyId);
  if (!presentation || presentation.revision !== next.revision) throw new Error("Workspace revision was not confirmed");
  return { sessionKey, presentation };
}

export function taskWorkspaceReferences(task: HsmTaskRow): WorkspaceReference[] {
  const refs: WorkspaceReference[] = [{ kind: "task", ref: task.id }];
  if (task.run?.run_id) refs.push({ kind: "run", ref: task.run.run_id });
  if (Array.isArray(task.workspace_attachment_paths)) {
    for (const path of task.workspace_attachment_paths) if (isStringValue(path) && path.trim()) refs.push({ kind: "artifact", ref: path });
  }
  return refs;
}

export function projectTaskLedger(tasks: readonly HsmTaskRow[]) {
  const states = new Map<string, HsmTaskRow[]>();
  for (const task of tasks) states.set(task.state, [...(states.get(task.state) ?? []), task]);
  return [...states.entries()].sort(([a], [b]) => a.localeCompare(b)).map(([state, entries]) => ({ state, count: entries.length, tasks: entries }));
}

/** Compare recorded attachment references; matching paths do not prove equal contents. */
export function compareTaskArtifacts(left: HsmTaskRow, right: HsmTaskRow) {
  const paths = (task: HsmTaskRow) => new Set(taskWorkspaceReferences(task).filter(ref => ref.kind === "artifact").map(ref => ref.ref));
  const a = paths(left), b = paths(right);
  return { shared: [...a].filter(ref => b.has(ref)), leftOnly: [...a].filter(ref => !b.has(ref)), rightOnly: [...b].filter(ref => !a.has(ref)) };
}
