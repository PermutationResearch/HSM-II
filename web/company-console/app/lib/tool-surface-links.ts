/**
 * The agent is the navigation: when a chat reply shows a tool receipt, the
 * reply deep-links straight into the workspace surface that owns that tool's
 * results, instead of asking the operator to hunt through nav.
 *
 * Vocabulary contract applies to labels here: work = task, evidence = receipt,
 * automation = daemon.
 */

export type ToolSurfaceLink = { href: string; label: string };

/** Longest-prefix-first rules mapping tool names to their home surface. */
const TOOL_SURFACE_RULES: Array<[prefix: string, link: ToolSurfaceLink]> = [
  ["company_task_requires_human", { href: "/workspace/approvals", label: "Open approvals" }],
  ["company_daemon", { href: "/workspace/daemons", label: "Open daemons" }],
  ["company_workflow", { href: "/workspace/daemons", label: "Open daemons" }],
  ["company_halo_trace_report", { href: "/workspace/daemons", label: "Open daemons" }],
  ["company_context_canvas", { href: "/workspace/context-canvas", label: "Open context canvas" }],
  ["company_scenario", { href: "/workspace/scenarios", label: "Open scenario rehearsal" }],
  ["company_beads", { href: "/workspace/beads", label: "Open ledger" }],
  ["company_integration", { href: "/workspace/credentials", label: "Open connectors" }],
  ["company_tool_", { href: "/workspace/credentials", label: "Open connectors" }],
  ["company_memory", { href: "/workspace/files", label: "Open files & evidence" }],
  ["company_papercut", { href: "/workspace/papercuts", label: "Open papercuts" }],
  ["company_task", { href: "/workspace/issues", label: "Open tasks" }],
  ["company_create_task", { href: "/workspace/issues", label: "Open tasks" }],
  ["company_run_feedback", { href: "/workspace/quality", label: "Open proof" }],
  ["company_promote_feedback", { href: "/workspace/quality", label: "Open proof" }],
];

export function surfaceForTool(toolName: string | null | undefined): ToolSurfaceLink | null {
  const t = (toolName ?? "").trim().toLowerCase();
  if (!t) return null;
  for (const [prefix, link] of TOOL_SURFACE_RULES) {
    if (t.startsWith(prefix)) return link;
  }
  return null;
}

/**
 * Governance denials outrank the per-tool mapping: when a tool call was
 * rejected by policy (missing delegation, principal required, scope denied),
 * the useful next hop is the Governance panel where the operator can grant it.
 */
export function surfaceForToolEvent(
  toolName: string | null | undefined,
  message: string | null | undefined,
): ToolSurfaceLink | null {
  const m = (message ?? "").toLowerCase();
  if (
    /denied|forbidden|401|403/.test(m) &&
    /delegation|principal|governance|token required|scope/.test(m)
  ) {
    return { href: "/workspace/governance", label: "Review governance" };
  }
  return surfaceForTool(toolName);
}
