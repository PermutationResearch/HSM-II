"use client";

import { MeshPairingPanel } from "@/app/components/console/MeshPairingPanel";
import { AppleContainerSandboxPanel } from "@/app/components/console/AppleContainerSandboxPanel";
import { RuntimeConsolePanel } from "@/app/components/console/RuntimeConsolePanel";
import { RuntimeDashboardPanel } from "@/app/components/console/RuntimeDashboardPanel";

export default function WorkspaceRuntimePage() {
  return (
    <div className="space-y-4">
      <div>
        <h1 className="text-[22px] font-semibold tracking-tight text-white">System health</h1>
        <p className="mt-1 text-[13px] text-[#636366]">
          Local services, queues, and recent errors for operators who need to diagnose the stack.
        </p>
      </div>
      <RuntimeConsolePanel />
      <AppleContainerSandboxPanel />
      <MeshPairingPanel taskId={null} />
      <RuntimeDashboardPanel />
    </div>
  );
}
