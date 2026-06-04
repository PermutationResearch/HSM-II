"use client";

import { PowerModeBanner } from "@/app/components/console/PowerModeControl";
import { usePowerMode } from "@/app/context/PowerModeContext";
import { POWER_FEATURE_LABELS, type PowerFeatureKey } from "@/app/lib/power-mode";
import Link from "next/link";

const FEATURE_ORDER: PowerFeatureKey[] = [
  "rlmRepl",
  "traceRouter",
  "ralphLoop",
  "snapshots",
  "promotionExperiments",
  "gepa",
  "browserSnapshots",
  "dynamicWorkflows",
  "colgrep",
  "runtimeMesh",
];

export default function WorkspaceSettingsPage() {
  const { state, setPowerMode, setFeature, setRalphIterations } = usePowerMode();

  return (
    <div className="space-y-6">
      <div>
        <h1 className="text-[22px] font-semibold tracking-tight text-white">Settings</h1>
        <p className="mt-1 text-[13px] text-[#636366]">
          Power Mode unlocks safe advanced surfaces. Costly provider lanes stay env-gated — see{" "}
          <Link href="/workspace/architecture" className="text-indigo-400 underline-offset-2 hover:underline">
            System
          </Link>{" "}
          and <code className="font-mono text-[12px]">config/POWER_MODE_COMPANY_OS.md</code>.
        </p>
      </div>

      <PowerModeBanner />

      <section className="rounded-xl border border-[#1e1e1e] bg-[#0e0e0e] p-4">
        <label className="flex cursor-pointer items-center justify-between gap-4">
          <div>
            <p className="text-[14px] font-medium text-gray-100">Power Mode</p>
            <p className="mt-0.5 text-[12px] text-[#636366]">
              One-click enable for snapshots, promotions, GEPA UI, dynamic plans, and runtime mesh.
            </p>
          </div>
          <input
            type="checkbox"
            checked={state.powerMode}
            onChange={(e) => setPowerMode(e.target.checked)}
            className="size-4 accent-indigo-500"
          />
        </label>
      </section>

      {state.powerMode ? (
        <>
          <section className="rounded-xl border border-[#1e1e1e] bg-[#0e0e0e] p-4">
            <p className="mb-3 text-[13px] font-semibold text-gray-100">Features</p>
            <ul className="space-y-2">
              {FEATURE_ORDER.map((key) => (
                <li key={key}>
                  <label className="flex cursor-pointer items-center justify-between gap-4 text-[12px]">
                    <span className="text-gray-300">{POWER_FEATURE_LABELS[key]}</span>
                    <input
                      type="checkbox"
                      checked={state.enabledFeatures[key]}
                      onChange={(e) => setFeature(key, e.target.checked)}
                      className="size-4 accent-indigo-500"
                    />
                  </label>
                </li>
              ))}
            </ul>
          </section>

          {state.enabledFeatures.ralphLoop ? (
            <section className="rounded-xl border border-[#1e1e1e] bg-[#0e0e0e] p-4">
              <label className="flex flex-col gap-2 text-[12px] text-gray-300">
                Ralph iterations (0–5) — applied to worker dispatch when Power Mode cookie is set
                <input
                  type="range"
                  min={0}
                  max={5}
                  value={state.ralphIterations}
                  onChange={(e) => setRalphIterations(Number(e.target.value))}
                  className="w-full max-w-xs"
                />
                <span className="font-mono text-[11px] text-[#636366]">{state.ralphIterations}</span>
              </label>
            </section>
          ) : null}

          <section className="rounded-xl border border-[#1e1e1e] bg-[#0e0e0e] p-4 text-[12px] text-[#636366]">
            <p className="font-medium text-gray-200">Console surfaces</p>
            <ul className="mt-2 list-inside list-disc space-y-1">
              <li>
                <Link href="/workspace/snapshots" className="text-indigo-400 hover:underline">
                  Snapshots
                </Link>
              </li>
              <li>
                <Link href="/workspace/promotion" className="text-indigo-400 hover:underline">
                  Promotion experiments
                </Link>
              </li>
              <li>
                <Link href="/workspace/gepa" className="text-indigo-400 hover:underline">
                  GEPA optimizer
                </Link>
              </li>
              <li>
                <Link href="/workspace/dynamic-plans" className="text-indigo-400 hover:underline">
                  Dynamic workflow plans
                </Link>
              </li>
              <li>
                <Link href="/workspace/runtime" className="text-indigo-400 hover:underline">
                  Runtime + mesh
                </Link>
              </li>
            </ul>
          </section>
        </>
      ) : null}
    </div>
  );
}
