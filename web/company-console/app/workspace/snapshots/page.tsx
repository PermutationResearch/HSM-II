"use client";

import { SnapshotsPanel } from "@/app/components/console/SnapshotsPanel";
import { usePowerMode } from "@/app/context/PowerModeContext";
import Link from "next/link";

export default function WorkspaceSnapshotsPage() {
  const { state } = usePowerMode();

  if (!state.powerMode || !state.enabledFeatures.snapshots) {
    return (
      <div className="space-y-3">
        <h1 className="text-[22px] font-semibold tracking-tight text-white">Snapshots</h1>
        <p className="text-[13px] text-[#636366]">
          Enable Power Mode to access snapshot CRUD and replay.{" "}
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
        <h1 className="text-[22px] font-semibold tracking-tight text-white">Snapshots</h1>
        <p className="mt-1 text-[13px] text-[#636366]">
          Frozen workflow state with deterministic hash — replay envelopes for evals, GEPA, and
          promotion gates.
        </p>
      </div>
      <SnapshotsPanel />
    </div>
  );
}
