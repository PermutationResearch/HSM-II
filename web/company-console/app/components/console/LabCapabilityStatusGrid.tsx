"use client";

import Link from "next/link";
import { AlertTriangle, CheckCircle2, Lock, ServerCog } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import {
  LAB_CAPABILITY_LANES,
  LOCAL_FIRST_FALLBACK_COPY,
  MUTATION_FIREWALL_COPY,
  PROMOTION_FIREWALL_COPY,
  type LabCapabilityLane,
  type LabCapabilityStatus,
} from "@/app/lib/lab-capabilities";
import type { PowerFeatureKey } from "@/app/lib/power-mode";
import { cn } from "@/app/lib/utils";

type LabCapabilityStatusGridProps = {
  enabledFeatures?: Partial<Record<PowerFeatureKey, boolean>>;
  onFeatureChange?: (feature: PowerFeatureKey, enabled: boolean) => void;
  showToggles?: boolean;
  className?: string;
};

const STATUS_STYLE = {
  local: "border-emerald-500/35 bg-emerald-500/10 text-emerald-200",
  "env-gated": "border-sky-500/35 bg-sky-500/10 text-sky-200",
  "provider-required": "border-amber-500/40 bg-amber-500/10 text-amber-100",
  disabled: "border-zinc-500/35 bg-zinc-500/10 text-zinc-300",
} satisfies Record<LabCapabilityStatus, string>;

const STATUS_ICON = {
  local: CheckCircle2,
  "env-gated": ServerCog,
  "provider-required": AlertTriangle,
  disabled: Lock,
} satisfies Record<LabCapabilityStatus, typeof CheckCircle2>;

function canToggleLane(lane: LabCapabilityLane): boolean {
  return lane.status === "local" || lane.status === "env-gated";
}

function CapabilityBadge({ lane }: { lane: LabCapabilityLane }) {
  const Icon = STATUS_ICON[lane.status];
  return (
    <Badge variant="outline" className={cn("h-6 rounded-md px-2 font-mono text-[10px] uppercase", STATUS_STYLE[lane.status])}>
      <Icon className="size-3" strokeWidth={1.6} aria-hidden />
      {lane.badge}
    </Badge>
  );
}

export function LabCapabilitySummary({
  enabledFeatures = {},
}: {
  enabledFeatures?: Partial<Record<PowerFeatureKey, boolean>>;
}) {
  const localCount = LAB_CAPABILITY_LANES.filter((lane) => lane.status === "local").length;
  const gatedCount = LAB_CAPABILITY_LANES.filter((lane) => lane.status === "env-gated").length;
  const providerCount = LAB_CAPABILITY_LANES.filter((lane) => lane.status === "provider-required").length;
  const enabledCount = LAB_CAPABILITY_LANES.filter((lane) => enabledFeatures[lane.feature] === true).length;

  return (
    <div className="space-y-2 rounded-lg border border-amber-500/20 bg-amber-500/5 p-2 text-[11px] text-muted-foreground">
      <p className="font-medium text-amber-100">Capability contract</p>
      <div className="flex flex-wrap gap-1.5">
        <Badge variant="outline" className="rounded-md border-emerald-500/30 text-emerald-200">
          {localCount} local
        </Badge>
        <Badge variant="outline" className="rounded-md border-sky-500/30 text-sky-200">
          {gatedCount} gated
        </Badge>
        <Badge variant="outline" className="rounded-md border-amber-500/30 text-amber-100">
          {providerCount} provider
        </Badge>
        <Badge variant="outline" className="rounded-md border-zinc-500/30 text-zinc-300">
          {enabledCount} visible
        </Badge>
      </div>
      <p>{LOCAL_FIRST_FALLBACK_COPY}</p>
    </div>
  );
}

export function LabCapabilityStatusGrid({
  enabledFeatures = {},
  onFeatureChange,
  showToggles = false,
  className,
}: LabCapabilityStatusGridProps) {
  return (
    <div className={cn("space-y-3", className)}>
      <div className="grid gap-2 text-[12px] text-[#8e8e93] md:grid-cols-3">
        <p className="rounded-lg border border-[#1e1e1e] bg-[#111] p-3">{LOCAL_FIRST_FALLBACK_COPY}</p>
        <p className="rounded-lg border border-[#1e1e1e] bg-[#111] p-3">{PROMOTION_FIREWALL_COPY}</p>
        <p className="rounded-lg border border-[#1e1e1e] bg-[#111] p-3">{MUTATION_FIREWALL_COPY}</p>
      </div>

      <ul className="grid gap-3 md:grid-cols-2">
        {LAB_CAPABILITY_LANES.map((lane) => {
          const configurable = canToggleLane(lane);
          const enabled = enabledFeatures[lane.feature] === true;
          return (
            <li key={lane.feature} className="rounded-lg border border-[#1e1e1e] bg-[#0e0e0e] p-3">
              <div className="flex items-start justify-between gap-3">
                <div className="min-w-0">
                  <div className="flex flex-wrap items-center gap-2">
                    {lane.route ? (
                      <Link href={lane.route} className="text-[13px] font-medium text-gray-100 hover:underline">
                        {lane.label}
                      </Link>
                    ) : (
                      <p className="text-[13px] font-medium text-gray-100">{lane.label}</p>
                    )}
                    <CapabilityBadge lane={lane} />
                  </div>
                  <p className="mt-2 text-[12px] leading-relaxed text-[#8e8e93]">{lane.fallback}</p>
                  <p className="mt-1 text-[11px] leading-relaxed text-[#636366]">{lane.providerRequirement}</p>
                </div>
                {showToggles ? (
                  <input
                    type="checkbox"
                    checked={enabled}
                    disabled={!configurable}
                    title={configurable ? `Toggle ${lane.label}` : `${lane.label} requires explicit setup`}
                    onChange={(e) => onFeatureChange?.(lane.feature, e.target.checked)}
                    className="mt-1 size-4 shrink-0 accent-indigo-500 disabled:cursor-not-allowed disabled:opacity-40"
                  />
                ) : null}
              </div>
            </li>
          );
        })}
      </ul>
    </div>
  );
}
