"use client";

import { useState } from "react";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { WorkspacePagePattern } from "@/app/components/workspace/WorkspacePagePattern";
import { DialogueThreadViewer } from "@/app/components/workspace/DialogueThreadViewer";
import { createWorkspaceRouteState } from "@/app/lib/workspace-page-contract";

export default function WorkspaceDialoguePage() {
  const { companyId } = useWorkspace();
  const [sessionInput, setSessionInput] = useState("");
  const [activeSession, setActiveSession] = useState("");

  const routeState = createWorkspaceRouteState({
    kind: !companyId ? "needs_input" : activeSession ? "ready" : "needs_input",
    label: !companyId ? "Needs company" : activeSession ? "Ready" : "Needs session",
    detail: !companyId
      ? "Select a company before inspecting dialogue branches."
      : activeSession
        ? `Showing the active branch for session ${activeSession}.`
        : "Enter a coder session id to load its durable dialogue branch.",
    primaryAction: { label: "Verified runs", href: "/workspace/runs" },
    requirements: [
      { label: "Company selected", met: !!companyId },
      { label: "Session id entered", met: !!activeSession },
    ],
    evidence: [
      { label: "Branch mutations", available: true, detail: "Rewind and fork are principal-resolved and receipt-backed on Company OS." },
      { label: "Canonical ledger untouched", available: true, detail: "Branch operations never mutate the task/run ledger." },
    ],
    recovery: [
      { label: "Verified runs", href: "/workspace/runs", detail: "Find the session behind a run envelope." },
    ],
  });

  return (
    <WorkspacePagePattern
      eyebrow="Data & memory"
      title="Dialogue branches"
      description="Inspect a session's durable reasoning branch, rewind the active leaf, or fork an alternate branch — every mutation receipt-backed, the canonical ledger untouched."
      routeState={routeState}
    >
      <Card className="pc-panel border-admin-border">
        <CardHeader className="pb-3">
          <CardTitle className="text-base">Session branch</CardTitle>
          <CardDescription>Durable dialogue sidecar for a coder session, scoped to the selected company.</CardDescription>
        </CardHeader>
        <CardContent className="space-y-3">
          <form
            className="flex flex-wrap items-center gap-2"
            onSubmit={(event) => {
              event.preventDefault();
              setActiveSession(sessionInput.trim());
            }}
          >
            <input
              className="h-9 rounded-md border border-admin-border bg-card px-2 text-sm text-foreground"
              placeholder="coder session id"
              value={sessionInput}
              onChange={(event) => setSessionInput(event.target.value)}
              data-testid="dialogue-session-input"
            />
            <button
              type="submit"
              className="h-9 rounded-md border border-admin-border px-3 text-sm text-foreground hover:bg-white/5"
            >
              Load branch
            </button>
          </form>
          {activeSession ? <DialogueThreadViewer sessionId={activeSession} /> : null}
        </CardContent>
      </Card>
    </WorkspacePagePattern>
  );
}
