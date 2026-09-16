"use client";

import { ExecutionTracePanel } from "@/app/components/console/ExecutionTracePanel";

export default function WorkspaceTracePage() {
  return (
    <div className="space-y-6">
      <div>
        <p className="pc-page-eyebrow">Observability / proof</p>
        <h1 className="pc-page-title mt-1">Trace explorer</h1>
        <p className="pc-page-desc">
          Follow live agent runs as span trees, then interrogate fleet-level failure patterns from the same screen.
        </p>
      </div>
      <ExecutionTracePanel />
    </div>
  );
}
