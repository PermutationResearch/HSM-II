"use client";

import { GepaOptimizerPanel } from "@/app/components/console/GepaOptimizerPanel";
import { usePowerMode } from "@/app/context/PowerModeContext";
import Link from "next/link";

export default function WorkspaceGepaPage() {
  const { state } = usePowerMode();

  if (!state.powerMode || !state.enabledFeatures.gepa) {
    return (
      <div className="space-y-3">
        <h1 className="text-[22px] font-semibold tracking-tight text-white">GEPA optimizer</h1>
        <p className="text-[13px] text-[#636366]">
          Enable Power Mode to run the GEPA optimizer bridge.{" "}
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
        <h1 className="text-[22px] font-semibold tracking-tight text-white">GEPA optimizer</h1>
        <p className="mt-1 text-[13px] text-[#636366]">
          Prompt → candidate artifact. Gracefully degrades when{" "}
          <code className="font-mono text-[12px]">HSM_GEPA_SERVICE_URL</code> is unset.
        </p>
      </div>
      <GepaOptimizerPanel />
    </div>
  );
}
