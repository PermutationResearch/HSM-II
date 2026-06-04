"use client";

import { PromotionExperimentsPanel } from "@/app/components/console/PromotionExperimentsPanel";
import { usePowerMode } from "@/app/context/PowerModeContext";
import Link from "next/link";

export default function WorkspacePromotionPage() {
  const { state } = usePowerMode();

  if (!state.powerMode || !state.enabledFeatures.promotionExperiments) {
    return (
      <div className="space-y-3">
        <h1 className="text-[22px] font-semibold tracking-tight text-white">Promotion experiments</h1>
        <p className="text-[13px] text-[#636366]">
          Enable Power Mode to manage A/B promotion experiments.{" "}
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
        <h1 className="text-[22px] font-semibold tracking-tight text-white">Promotion experiments</h1>
        <p className="mt-1 text-[13px] text-[#636366]">
          Candidate vs baseline over held-out snapshots — promote or rollback with operator reason.
        </p>
      </div>
      <PromotionExperimentsPanel />
    </div>
  );
}
