"use client";

import { ExecutionTracePanel } from "@/app/components/console/ExecutionTracePanel";

export default function WorkspaceTracePage() {
  return (
    <div className="space-y-4">
      <div>
        <h1 className="text-[22px] font-semibold tracking-tight text-white">Execution trace</h1>
        <p className="mt-1 text-[13px] text-[#636366]">
          Durable per-task event log with monotonic <span className="font-mono">seq</span> (google/ax-style
          catch-up). Fork branches a task from any checkpoint.
        </p>
      </div>
      <ExecutionTracePanel />
    </div>
  );
}
