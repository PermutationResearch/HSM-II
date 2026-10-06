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
