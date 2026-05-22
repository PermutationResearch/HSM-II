"use client";

import { Zap } from "lucide-react";
import { AutomationSuggestionsPanel } from "@/app/components/AutomationSuggestionsPanel";

export default function WorkspaceAutomationsPage() {
  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-start gap-3">
        <div className="flex size-10 shrink-0 items-center justify-center rounded-xl border border-admin-border bg-muted/40">
          <Zap className="size-5 text-amber-500" strokeWidth={1.7} />
        </div>
        <div className="max-w-2xl">
          <p className="pc-page-eyebrow">Suggested automations</p>
          <h1 className="pc-page-title">Automations</h1>
          <p className="pc-page-desc">
            One-click tasks your agents can run right now — status reports, release prep, CI triage,
            code quality scans, and more. Each creates a task assigned to the right persona and opens
            it immediately. Build your own recurring flows in the{" "}
            <a href="/workspace/workflows" className="underline underline-offset-2 hover:text-foreground">
              Flows
            </a>{" "}
            section.
          </p>
        </div>
      </div>

      <AutomationSuggestionsPanel />
    </div>
  );
}
