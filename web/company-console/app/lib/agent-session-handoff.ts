export const AGENT_SESSION_STORAGE_KEY = "pc-ws-agent-channels-v2";
export const AGENT_SESSION_HANDOFF_EVENT = "company-os-agent-session-handoff";

export type AgentSessionHandoff = {
  companyId: string;
  persona: string;
  taskId: string;
  notes: Array<{ at: string; actor: string; text: string }>;
};

/** Make a Start-page task the active, resumable channel for its roster agent. */
export function handoffAgentSession(input: AgentSessionHandoff): void {
  const raw = window.sessionStorage.getItem(AGENT_SESSION_STORAGE_KEY);
  const parsed: unknown = raw ? JSON.parse(raw) : {};
  const all = parsed && typeof parsed === "object" && !Array.isArray(parsed)
    ? parsed as Record<string, unknown>
    : {};
  const current = all[input.companyId];
  const company = current && typeof current === "object" && !Array.isArray(current)
    ? current as Record<string, unknown>
    : {};
  all[input.companyId] = {
    ...company,
    [input.persona]: { taskId: input.taskId, notes: input.notes },
  };
  window.sessionStorage.setItem(AGENT_SESSION_STORAGE_KEY, JSON.stringify(all));
  window.dispatchEvent(new CustomEvent(AGENT_SESSION_HANDOFF_EVENT, {
    detail: { companyId: input.companyId },
  }));
}
