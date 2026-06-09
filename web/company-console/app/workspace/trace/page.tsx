"use client";

import { ExecutionTracePanel } from "@/app/components/console/ExecutionTracePanel";

export default function WorkspaceTracePage() {
  return (
    <div className="space-y-4">
      <div>
        <h1 className="text-[22px] font-semibold tracking-tight text-white">Trust trail</h1>
        <p className="mt-1 text-[13px] text-[#636366]">
          See why an answer is trustworthy: evidence gathered, tools used, verification status, and durable task history.
        </p>
      </div>
      <ExecutionTracePanel />
    </div>
  );
}
