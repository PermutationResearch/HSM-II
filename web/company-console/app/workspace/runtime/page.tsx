"use client";

import { RuntimeDashboardPanel } from "@/app/components/console/RuntimeDashboardPanel";

export default function WorkspaceRuntimePage() {
  return (
    <div className="space-y-4">
      <div>
        <h1 className="text-[22px] font-semibold tracking-tight text-white">Runtime</h1>
        <p className="mt-1 text-[13px] text-[#636366]">
          Local agent daemons registered with this workspace. Daemons pick up tasks assigned to
          their <span className="font-mono text-[12px]">agent_ref</span> and dispatch to the
          configured CLI.
        </p>
      </div>
      <RuntimeDashboardPanel />
    </div>
  );
}
