"use client";

import { ReflexQueuePanel } from "@/app/components/workspace/ReflexQueuePanel";
import { useWorkspace } from "@/app/context/WorkspaceContext";

export default function ReflexQueuePage() {
  const { apiBase, companyId } = useWorkspace();

  if (!companyId) {
    return <div className="p-6 text-sm text-muted-foreground">Select a company workspace.</div>;
  }

  return (
    <div className="mx-auto max-w-4xl space-y-6 p-6">
      <header className="space-y-1">
        <h1 className="text-xl font-semibold">Reflex queue</h1>
        <p className="text-sm text-muted-foreground">
          Governed trace → skill patches from failed runs. Re-run the originating task before approve.
        </p>
      </header>
      <ReflexQueuePanel apiBase={apiBase} companyId={companyId} />
    </div>
  );
}
