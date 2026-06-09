"use client";

import { PowerModeBanner } from "@/app/components/console/PowerModeControl";
import { LabCapabilityStatusGrid } from "@/app/components/console/LabCapabilityStatusGrid";
import { usePowerMode } from "@/app/context/PowerModeContext";
import { POWER_FEATURE_LABELS, type PowerFeatureKey } from "@/app/lib/power-mode";
import {
  LAB_CAPABILITY_BY_FEATURE,
  LOCAL_FIRST_FALLBACK_COPY,
  MUTATION_FIREWALL_COPY,
  PROMOTION_FIREWALL_COPY,
  isLabFeatureConfigurable,
} from "@/app/lib/lab-capabilities";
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
          Lab Mode shows advanced research and runtime surfaces. Costly provider lanes stay env-gated. See{" "}
          <Link href="/workspace/architecture" className="text-indigo-400 underline-offset-2 hover:underline">
            System
          </Link>{" "}
          and <code className="font-mono text-[12px]">config/POWER_MODE_COMPANY_OS.md</code>.
        </p>
        <p className="mt-2 max-w-3xl text-[12px] text-[#8e8e93]">{LOCAL_FIRST_FALLBACK_COPY}</p>
      </div>

      <PowerModeBanner />

      <section className="rounded-xl border border-[#1e1e1e] bg-[#0e0e0e] p-4">
        <label className="flex cursor-pointer items-center justify-between gap-4">
          <div>
            <p className="text-[14px] font-medium text-gray-100">Lab Mode</p>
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
                    <span className="ml-auto rounded-md border border-[#2a2a2a] px-1.5 py-0.5 font-mono text-[9px] uppercase text-[#8e8e93]">
                      {LAB_CAPABILITY_BY_FEATURE[key].badge}
                    </span>
                    <input
                      type="checkbox"
                      checked={state.enabledFeatures[key]}
                      disabled={!isLabFeatureConfigurable(key)}
                      onChange={(e) => setFeature(key, e.target.checked)}
                      className="size-4 accent-indigo-500 disabled:cursor-not-allowed disabled:opacity-40"
                    />
                  </label>
                </li>
              ))}
            </ul>
          </section>

          {state.enabledFeatures.ralphLoop ? (
            <section className="rounded-xl border border-[#1e1e1e] bg-[#0e0e0e] p-4">
              <label className="flex flex-col gap-2 text-[12px] text-gray-300">
                Ralph iterations (0-5) applied to worker dispatch when Lab Mode is enabled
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
            <p className="mt-2 text-[#8e8e93]">{PROMOTION_FIREWALL_COPY}</p>
            <p className="mt-1 text-[#8e8e93]">{MUTATION_FIREWALL_COPY}</p>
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
                  System health and mesh
                </Link>
              </li>
            </ul>
          </section>

          <section className="rounded-xl border border-[#1e1e1e] bg-[#0e0e0e] p-4">
            <div className="mb-3">
              <p className="text-[13px] font-semibold text-gray-100">Capability badges and fallbacks</p>
              <p className="mt-1 text-[12px] text-[#636366]">
                Provider-required and manual lanes stay disabled until their explicit setup exists.
              </p>
            </div>
            <LabCapabilityStatusGrid
              enabledFeatures={state.enabledFeatures}
              onFeatureChange={setFeature}
              showToggles
            />
          </section>
        </>
      ) : null}
    </div>
  );
}
