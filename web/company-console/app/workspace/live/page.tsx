"use client";

import { Suspense, useMemo } from "react";
import { Skeleton } from "@/app/components/ui/skeleton";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { useCompanyAgents, useCompanyTasks } from "@/app/lib/hsm-queries";
import { ActiveAgentsPanel } from "@/ui/src/components/ActiveAgentsPanel";
import type { HsmTask } from "@/ui/src/hooks/useHsmCompanyDashboard";

function LiveContent() {
  const { apiBase, companyId, companies } = useWorkspace();
  const company = companies.find((c) => c.id === companyId);
  const prefix = (company?.issue_key_prefix ?? "HSM").toUpperCase();

  const { data: tasks = [], isLoading: tasksLoading } = useCompanyTasks(apiBase, companyId);
  const { data: agents = [] } = useCompanyAgents(apiBase, companyId);

  const agentRegistry = useMemo(() => {
    const reg: Record<string, { title?: string; role?: string }> = {};
    for (const a of agents) {
      reg[a.name] = { title: a.title ?? undefined, role: a.role };
    }
    return reg;
  }, [agents]);

  if (!companyId) {
    return <p className="pc-page-desc">Select a company in the header.</p>;
  }

  if (tasksLoading) {
    return (
      <div className="space-y-3">
        {Array.from({ length: 4 }).map((_, i) => (
          <Skeleton key={i} className="h-36 w-full rounded-2xl" />
        ))}
      </div>
    );
  }

  return (
    <div className="space-y-4">
      <div>
        <p className="pc-page-eyebrow">Company OS</p>
        <h1 className="pc-page-title">Live agents</h1>
        <p className="pc-page-desc">
          Active checkouts, in-flight runs, and recent terminal logs from the last 72 h.
        </p>
      </div>
      <ActiveAgentsPanel
        tasks={tasks as HsmTask[]}
        layout="admin"
        agentRegistry={agentRegistry}
        issueKeyPrefix={prefix}
        maxFeedItems={16}
      />
    </div>
  );
}

function LiveFallback() {
  return (
    <div className="space-y-4">
      <Skeleton className="h-8 w-40" />
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4">
        {Array.from({ length: 4 }).map((_, i) => (
          <Skeleton key={i} className="h-36 rounded-2xl" />
        ))}
      </div>
    </div>
  );
}

export default function WorkspaceLivePage() {
  return (
    <Suspense fallback={<LiveFallback />}>
      <LiveContent />
    </Suspense>
  );
}
