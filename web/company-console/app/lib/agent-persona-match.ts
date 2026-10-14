/**
 * Match an AgentChat persona to a company roster agent.
 *
 * `name` is the roster identity: hire-pack sets it to the pack template id,
 * onboarding sends it as the persona, and the server resolves run profiles by
 * it (case-insensitive). Titles, legacy agent refs, and agent directories stay
 * accepted for older callers, with a title substring as the last resort.
 */
export interface PersonaMatchAgent {
  name?: string;
  agent_ref?: string;
  title?: string;
  adapter_config?: { paperclip?: { agent_dir?: string } };
}

export function matchAgentForPersona<T extends PersonaMatchAgent>(agents: T[], persona: string): T | undefined {
  const wanted = persona.trim().toLowerCase();
  if (!wanted) return undefined;
  return (
    agents.find((a) => a.name?.toLowerCase() === wanted) ??
    agents.find(
      (a) =>
        a.agent_ref === persona ||
        a.title?.toLowerCase() === wanted ||
        (a.adapter_config?.paperclip?.agent_dir ?? "").includes(persona),
    ) ??
    agents.find((a) => a.title?.toLowerCase().includes(wanted))
  );
}
