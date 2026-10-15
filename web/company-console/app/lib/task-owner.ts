/**
 * `tasks.owner_persona` holds either a roster agent NAME (legacy and most
 * writers) or a roster agent ID. Zeron group turns store the ID since
 * 7e0f80e8 so a rename or a later agent reusing the name cannot take over the
 * task; the server resolves both forms (`company_agent_ref_uuid`). Readers
 * that show or filter by owner must accept both, or ID-owned tasks render as
 * a bare UUID and drop out of per-agent views.
 */
export type RosterAgentRef = { id: string; name: string };

function sameText(a: string, b: string): boolean {
  return a.trim().toLowerCase() === b.trim().toLowerCase();
}

/** The roster agent an owner reference names, by ID first, then by name. */
export function rosterAgentForOwner(
  owner: string | null | undefined,
  agents: readonly RosterAgentRef[],
): RosterAgentRef | null {
  const ref = (owner ?? "").trim();
  if (!ref) return null;
  return (
    agents.find((agent) => sameText(agent.id, ref)) ??
    agents.find((agent) => sameText(agent.name, ref)) ??
    null
  );
}

/** Display text for an owner: the roster name, else the stored text as-is. */
export function ownerDisplayName(
  owner: string | null | undefined,
  agents: readonly RosterAgentRef[],
): string | null {
  const ref = (owner ?? "").trim();
  if (!ref) return null;
  return rosterAgentForOwner(ref, agents)?.name ?? ref;
}

/**
 * Whether an owner/checkout reference denotes the agent called `persona`.
 * A legacy name matches by text even when the roster is not loaded; an ID
 * matches only through the roster.
 */
export function ownerMatchesPersona(
  owner: string | null | undefined,
  persona: string,
  agents: readonly RosterAgentRef[],
): boolean {
  const ref = (owner ?? "").trim();
  if (!ref || !persona.trim()) return false;
  if (sameText(ref, persona)) return true;
  const agent = rosterAgentForOwner(ref, agents);
  return agent !== null && sameText(agent.name, persona);
}

/** The owner/checkout fields of a task row that per-agent views read. */
export type TaskOwnerFields = {
  id: string;
  state?: string | null;
  owner_persona?: string | null;
  checked_out_by?: string | null;
  run?: { status?: string | null; updated_at?: string | null } | null;
};

function taskActivityTs(task: TaskOwnerFields): number {
  const updated = task.run?.updated_at;
  if (updated) {
    const n = Date.parse(updated);
    if (Number.isFinite(n)) return n;
  }
  return 0;
}

/** Whether the task is owned by, or checked out by, the agent called `persona`. */
export function taskIsForPersona(
  task: TaskOwnerFields,
  persona: string,
  agents: readonly RosterAgentRef[],
): boolean {
  return (
    ownerMatchesPersona(task.owner_persona, persona, agents) ||
    ownerMatchesPersona(task.checked_out_by, persona, agents)
  );
}

/** The most recently active task for `persona` (owner or checkout), by run activity then id. */
export function findBestTaskForPersona(
  tasks: readonly TaskOwnerFields[],
  persona: string,
  agents: readonly RosterAgentRef[],
): string | null {
  if (!persona.trim()) return null;
  const matches = tasks.filter((task) => taskIsForPersona(task, persona, agents));
  matches.sort((a, b) => {
    const d = taskActivityTs(b) - taskActivityTs(a);
    if (d !== 0) return d;
    return b.id.localeCompare(a.id);
  });
  return matches[0]?.id ?? null;
}

/** True when `persona` has active work: run in flight, lease, or in-progress task state. */
export function isPersonaWorking(
  tasks: readonly TaskOwnerFields[],
  persona: string,
  agents: readonly RosterAgentRef[],
): boolean {
  if (!persona.trim()) return false;
  for (const task of tasks) {
    if (!taskIsForPersona(task, persona, agents)) continue;
    if ((task.run?.status ?? "").toLowerCase() === "running") return true;
    if (ownerMatchesPersona(task.checked_out_by, persona, agents)) return true;
    if (/progress|doing|in_progress|in progress/.test((task.state ?? "").toLowerCase())) return true;
  }
  return false;
}
