"use client";

import { VoiceToVerifiedTaskPanel } from "@/app/components/workspace/VoiceToVerifiedTaskPanel";
import { WorkspacePagePattern } from "@/app/components/workspace/WorkspacePagePattern";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { createWorkspaceRouteState } from "@/app/lib/workspace-page-contract";

export default function WorkspaceVoicePage() {
  const { companyId } = useWorkspace();
  const routeState = createWorkspaceRouteState({
    kind: companyId ? "ready" : "needs_input",
    label: companyId ? "Ready" : "Needs company",
    detail: companyId
      ? "Voice capture is optional. You can paste transcript text when microphone capture is unavailable."
      : "Select a company before saving reviewed voice evidence.",
    primaryAction: {
      label: "Review voice intent",
      href: "#voice-raw-transcript",
      disabledReason: companyId ? undefined : "Select a company first.",
    },
    requirements: [
      { label: "Company selected", met: !!companyId },
      { label: "Manual transcript fallback", met: true, detail: "Mic and FreeFlow are optional, not required dependencies." },
      { label: "Explicit operator submit", met: true, detail: "Voice never auto-applies changes." },
    ],
    evidence: [
      { label: "Raw transcript", available: true, detail: "Visible and editable before sending." },
      { label: "Cleaned command", available: true, detail: "The reviewed command becomes task/note evidence." },
      { label: "Mutation firewall", available: true, detail: "Approval intent can be recorded, but mutation apply still uses normal gates." },
    ],
    recovery: [
      { label: "Open verified runs", href: "/workspace/runs", detail: "Review evidence-backed run outcomes." },
      { label: "Export FreeFlow vocabulary", href: "/workspace/agents", detail: "Use the optional vocabulary path when external dictation is preferred." },
    ],
  });

  return (
    <WorkspacePagePattern
      eyebrow="Operator input"
      title="Voice"
      description="Capture spoken intent, review the cleaned command, choose an explicit action, and persist the evidence without bypassing approvals."
      routeState={routeState}
    >
      <VoiceToVerifiedTaskPanel />
    </WorkspacePagePattern>
  );
}
