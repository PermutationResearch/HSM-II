"use client";

import { MeshPairingPanel } from "@/app/components/console/MeshPairingPanel";
import { AppleContainerSandboxPanel } from "@/app/components/console/AppleContainerSandboxPanel";
import { RuntimeConsolePanel } from "@/app/components/console/RuntimeConsolePanel";
import { RuntimeDashboardPanel } from "@/app/components/console/RuntimeDashboardPanel";
import { MacWorkspaceSecurityPanel } from "@/app/components/console/MacWorkspaceSecurityPanel";

export default function WorkspaceRuntimePage() {
  return (
    <div className="space-y-4">
      <div className="border-b border-border pb-4">
        <p className="pc-page-eyebrow">Spend &amp; system</p>
        <h1 className="pc-page-title">System health</h1>
        <p className="pc-page-desc">
          Local services, queues, and recent errors for operators who need to diagnose the stack.
        </p>
      </div>
      <RuntimeConsolePanel />
      <MacWorkspaceSecurityPanel />
      <AppleContainerSandboxPanel />
      <MeshPairingPanel />
      <RuntimeDashboardPanel />
    </div>
  );
}
