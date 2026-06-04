"use client";

import { MeshPairingPanel } from "@/app/components/console/MeshPairingPanel";
import { RuntimeConsolePanel } from "@/app/components/console/RuntimeConsolePanel";
import { RuntimeDashboardPanel } from "@/app/components/console/RuntimeDashboardPanel";

export default function WorkspaceRuntimePage() {
  return (
    <div className="space-y-4">
      <div>
        <h1 className="text-[22px] font-semibold tracking-tight text-white">Runtime</h1>
        <p className="mt-1 text-[13px] text-[#636366]">
          Services, queues, and recent errors — plus daemons for mesh execution (laptop
          orchestrates, GPU box executes).
        </p>
      </div>
      <RuntimeConsolePanel />
      <MeshPairingPanel taskId={null} />
      <RuntimeDashboardPanel />
    </div>
  );
}
