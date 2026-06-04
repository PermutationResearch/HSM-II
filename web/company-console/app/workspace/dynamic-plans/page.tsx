"use client";

import { DynamicWorkflowPlansPanel } from "@/app/components/console/DynamicWorkflowPlansPanel";
import { usePowerMode } from "@/app/context/PowerModeContext";
import Link from "next/link";

export default function WorkspaceDynamicPlansPage() {
  const { state } = usePowerMode();

  if (!state.powerMode || !state.enabledFeatures.dynamicWorkflows) {
    return (
      <div className="space-y-3">
        <h1 className="text-[22px] font-semibold tracking-tight text-white">Dynamic workflow plans</h1>
        <p className="text-[13px] text-[#636366]">
          Enable Power Mode to build and run dynamic workflow plans.{" "}
          <Link href="/workspace/settings" className="text-indigo-400 underline-offset-2 hover:underline">
            Open settings
          </Link>
        </p>
      </div>
    );
  }

  return (
    <div className="space-y-4">
      <div>
        <h1 className="text-[22px] font-semibold tracking-tight text-white">Dynamic workflow plans</h1>
        <p className="mt-1 text-[13px] text-[#636366]">
          Goal-driven plans as artifacts — preview, save to memory, spawn as executable tasks.
        </p>
      </div>
      <DynamicWorkflowPlansPanel />
    </div>
  );
}
