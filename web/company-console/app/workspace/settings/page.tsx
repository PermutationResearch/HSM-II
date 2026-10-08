"use client";

import { PowerModeBanner } from "@/app/components/console/PowerModeControl";
import { ExecutionProfileControl } from "@/app/components/console/ExecutionProfileControl";
import { LabCapabilityStatusGrid } from "@/app/components/console/LabCapabilityStatusGrid";
import { CodeFontPreferencesPanel } from "@/app/components/workspace/CodeFontPreferencesPanel";
import { VisualHtmlPreferencePanel } from "@/app/components/workspace/VisualHtmlPreferencePanel";
import { usePowerMode } from "@/app/context/PowerModeContext";
import { EXECUTION_PROFILES } from "@/app/lib/execution-profiles";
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

const FEATURE_HELP = {
  rlmRepl: "Unlocks deeper repository work after the code runner is connected. Auto can use it when it fits.",
  traceRouter: "Shows how Company OS chooses between lightweight and deeper execution paths.",
  ralphLoop: "Adds reviewer passes after a worker run. Useful for code or policy-sensitive changes.",
  snapshots: "Captures before/after state so you can prove what changed.",
  promotionExperiments: "Lets candidate improvements be reviewed before they become official behavior.",
  gepa: "Optimizer surface for prompt/runtime experiments after an optimizer provider is connected.",
  browserSnapshots: "Captures browser proof after the browser harness is connected.",
  dynamicWorkflows: "Splits a goal into visible steps before execution.",
  colgrep: "Searches workspace context with stronger code/file matching.",
  runtimeMesh: "Shows which Company OS services and runners are online.",
} satisfies Record<PowerFeatureKey, string>;

const SURFACE_LINKS = [
  {
    href: "/workspace/snapshots",
    label: "Snapshots",
    description: "Review captured proof of what changed.",
  },
  {
    href: "/workspace/promotion",
    label: "Promotion experiments",
    description: "Approve or reject candidate improvements.",
  },
  {
    href: "/workspace/gepa",
    label: "GEPA optimizer",
    description: "Tune prompts and runtime behavior when an optimizer is configured.",
  },
  {
    href: "/workspace/dynamic-plans",
    label: "Dynamic workflow plans",
    description: "Turn large goals into smaller visible steps.",
  },
  {
    href: "/workspace/runtime",
    label: "System health and mesh",
    description: "See which services, runners, and daemons are online.",
  },
];

export default function WorkspaceSettingsPage() {
  const { state, setPowerMode, setFeature, setRalphIterations } = usePowerMode();

  return (
    <div className="space-y-6">
      <div>
        <p className="pc-page-eyebrow">Spend &amp; system</p>
        <h1 className="pc-page-title">Settings</h1>
        <p className="pc-page-desc">
          Choose how Company OS runs agent work and which advanced surfaces are visible. For daily
          use, keep the execution lane on Auto. Advanced features should feel like connected
          capabilities, not a backend you have to operate by hand.
        </p>
        <p className="mt-2 text-[12px] text-[#8e8e93]">
          See{" "}
          <Link href="/workspace/architecture" className="text-primary underline-offset-2 hover:underline">
            System
          </Link>{" "}
          and <code className="font-mono text-[12px]">config/POWER_MODE_COMPANY_OS.md</code>.
        </p>
        <p className="mt-2 max-w-3xl text-[12px] text-[#8e8e93]">{LOCAL_FIRST_FALLBACK_COPY}</p>
      </div>

      <PowerModeBanner />

      <CodeFontPreferencesPanel />

      <VisualHtmlPreferencePanel />

      <section className="rounded-xl border border-[#1e1e1e] bg-[#0e0e0e] p-4">
        <div className="flex flex-col gap-3 sm:flex-row sm:items-start sm:justify-between">
          <div>
            <p className="text-[14px] font-medium text-gray-100">Execution lane</p>
            <p className="mt-0.5 max-w-2xl text-[12px] leading-relaxed text-[#8e8e93]">
              This controls which runner handles agent tasks. Auto is the normal choice: it uses the
              best connected lane and skips anything offline. Specific lanes are advanced overrides
              for debugging or proof runs, not something normal users need to manage.
            </p>
          </div>
          <ExecutionProfileControl />
        </div>

        <div className="mt-4 rounded-lg border border-emerald-500/20 bg-emerald-500/5 px-3 py-2 text-[12px] leading-relaxed text-emerald-100">
          Choose <span className="font-semibold text-emerald-50">Auto</span> unless you know exactly
          why you want a specific lane. Offline options are shown as unlockable capabilities: connect
          the runner once, then Company OS can use it automatically when it is the best fit.
        </div>

        <ul className="mt-3 divide-y divide-[#1e1e1e]">
          {EXECUTION_PROFILES.map((profile) => (
            <li key={profile.id} className="grid gap-2 py-3 md:grid-cols-[minmax(180px,0.7fr)_1fr]">
              <div>
                <div className="flex flex-wrap items-center gap-2">
                  <p className="text-[13px] font-medium text-gray-100">{profile.label}</p>
                  {profile.isAuto ? (
                    <span className="rounded-full border border-emerald-500/30 bg-emerald-500/10 px-1.5 py-0.5 text-[9px] font-medium uppercase tracking-[0.08em] text-emerald-300">
                      Recommended
                    </span>
                  ) : null}
                  {profile.requiresBackend ? (
                    <span className="rounded-full border border-amber-500/30 bg-amber-500/10 px-1.5 py-0.5 text-[9px] font-medium uppercase tracking-[0.08em] text-amber-300">
                      Connect first
                    </span>
                  ) : null}
                </div>
                <p className="mt-1 font-mono text-[10px] text-[#636366]">{profile.backendName}</p>
              </div>
              <div className="space-y-1 text-[12px] leading-relaxed">
                <p className="text-[#c7c7cc]">{profile.description}</p>
                <p className="text-[#8e8e93]">Use this when: {profile.useWhen}</p>
                <p className="text-[#636366]">
                  Why it is an option:{" "}
                  {profile.isAuto
                    ? "it lets normal operators use advanced capabilities without choosing backends."
                    : profile.requiresBackend
                      ? "it appears here so teams can see what becomes available after that runner is connected."
                      : "it gives Company OS a reliable built-in path."}
                </p>
              </div>
            </li>
          ))}
        </ul>
      </section>

      <section className="rounded-xl border border-[#1e1e1e] bg-[#0e0e0e] p-4">
        <label className="flex cursor-pointer items-center justify-between gap-4">
          <div>
            <p className="text-[14px] font-medium text-gray-100">Lab Mode</p>
            <p className="mt-0.5 text-[12px] text-[#636366]">
              Shows advanced proof, routing, optimizer, and runtime panels. Turn it on when you want
              to see and configure more of Company OS.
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
            <div className="mb-3">
              <p className="text-[13px] font-semibold text-gray-100">Lab features</p>
              <p className="mt-1 text-[12px] text-[#636366]">
                These are advanced Company OS capabilities. Some are ready locally; others become
                available after you connect the matching runner, harness, or provider.
              </p>
            </div>
            <ul className="space-y-2">
              {FEATURE_ORDER.map((key) => (
                <li key={key}>
                  <label className="flex cursor-pointer items-start justify-between gap-4 rounded-lg px-2 py-1.5 text-[12px] hover:bg-white/[0.03]">
                    <span>
                      <span className="block text-gray-300">{POWER_FEATURE_LABELS[key]}</span>
                      <span className="mt-0.5 block max-w-2xl text-[#636366]">{FEATURE_HELP[key]}</span>
                    </span>
                    <span className="ml-auto mt-0.5 shrink-0 rounded-md border border-[#2a2a2a] px-1.5 py-0.5 font-mono text-[9px] uppercase text-[#8e8e93]">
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
                Reviewer passes (0-5) added to worker dispatch when the review loop is enabled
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
              {SURFACE_LINKS.map((surface) => (
                <li key={surface.href}>
                  <Link href={surface.href} className="text-indigo-400 hover:underline">
                    {surface.label}
                  </Link>
                  <span className="text-[#8e8e93]"> - {surface.description}</span>
                </li>
              ))}
            </ul>
          </section>

          <section className="rounded-xl border border-[#1e1e1e] bg-[#0e0e0e] p-4">
            <div className="mb-3">
              <p className="text-[13px] font-semibold text-gray-100">Capability badges and fallbacks</p>
              <p className="mt-1 text-[12px] text-[#636366]">
                Features that need another runner stay locked until that connection exists.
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
