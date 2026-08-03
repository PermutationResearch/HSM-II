import { Suspense } from "react";
import { WorkspaceDiffReviewPanel } from "@/app/components/workspace/WorkspaceDiffReviewPanel";

export default function WorkspaceReviewPage() {
  return (
    <Suspense fallback={<div className="min-h-64 border border-admin-border bg-card p-6 text-sm text-muted-foreground">Loading review scope…</div>}>
      <WorkspaceDiffReviewPanel />
    </Suspense>
  );
}
