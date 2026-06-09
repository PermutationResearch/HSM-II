"use client";

import Link from "next/link";
import { ChevronDown, Shield, Zap } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuCheckboxItem,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/app/components/ui/dropdown-menu";
import { usePowerMode } from "@/app/context/PowerModeContext";
import { POWER_FEATURE_LABELS, type PowerFeatureKey } from "@/app/lib/power-mode";
import { LAB_CAPABILITY_BY_FEATURE, isLabFeatureConfigurable } from "@/app/lib/lab-capabilities";
import { LabCapabilitySummary } from "@/app/components/console/LabCapabilityStatusGrid";
import { cn } from "@/app/lib/utils";

const TOGGLE_FEATURES: PowerFeatureKey[] = [
  "rlmRepl",
  "traceRouter",
  "ralphLoop",
  "snapshots",
  "promotionExperiments",
  "gepa",
  "dynamicWorkflows",
  "colgrep",
  "runtimeMesh",
  "browserSnapshots",
];

export function PowerModeControl() {
  const { state, setPowerMode, setFeature, disableDangerousFeatures } = usePowerMode();

  return (
    <div className="flex shrink-0 items-center gap-2">
      {state.powerMode ? (
        <Badge
          variant="secondary"
          className="hidden h-6 gap-1 rounded-md border border-amber-500/30 bg-amber-500/10 px-2 font-mono text-[10px] font-semibold uppercase tracking-wide text-amber-200 sm:inline-flex"
        >
          <Zap className="size-3" aria-hidden />
          Lab
        </Badge>
      ) : null}

      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <Button
            type="button"
            variant="outline"
            size="sm"
            className={cn(
              "h-8 gap-1 rounded-lg border-[color:var(--apple-separator)] bg-[color:var(--apple-surface-3)] px-2.5 font-sans text-[12px]",
              state.powerMode && "border-amber-500/40 text-amber-100",
            )}
          >
            <Zap className="size-3.5 opacity-80" strokeWidth={1.5} aria-hidden />
            <span className="hidden sm:inline">{state.powerMode ? "Lab on" : "Lab off"}</span>
            <ChevronDown className="size-3 opacity-50" aria-hidden />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="end" className="w-64">
          <DropdownMenuLabel className="font-sans text-xs">Lab Mode</DropdownMenuLabel>
          <DropdownMenuCheckboxItem
            checked={state.powerMode}
            onCheckedChange={(v) => setPowerMode(v === true)}
          >
            Enable Lab Mode
          </DropdownMenuCheckboxItem>
          <DropdownMenuSeparator />
          {state.powerMode ? (
            <>
              {TOGGLE_FEATURES.map((key) => (
                <DropdownMenuCheckboxItem
                  key={key}
                  checked={state.enabledFeatures[key]}
                  disabled={!isLabFeatureConfigurable(key)}
                  onCheckedChange={(v) => setFeature(key, v === true)}
                >
                  <span className="flex min-w-0 flex-1 items-center justify-between gap-2">
                    <span className="truncate">{POWER_FEATURE_LABELS[key]}</span>
                    <span className="shrink-0 font-mono text-[9px] uppercase text-muted-foreground">
                      {LAB_CAPABILITY_BY_FEATURE[key].badge}
                    </span>
                  </span>
                </DropdownMenuCheckboxItem>
              ))}
              <DropdownMenuSeparator />
              <div className="px-2 py-1">
                <LabCapabilitySummary enabledFeatures={state.enabledFeatures} />
              </div>
              <DropdownMenuSeparator />
              <DropdownMenuItem onSelect={disableDangerousFeatures}>
                <Shield className="size-3.5 opacity-70" aria-hidden />
                Disable dangerous features
              </DropdownMenuItem>
              <DropdownMenuItem asChild>
                <Link href="/workspace/settings">Open settings…</Link>
              </DropdownMenuItem>
            </>
          ) : (
            <p className="px-2 py-1.5 text-[11px] text-muted-foreground">
              Shows advanced research and runtime surfaces. Provider lanes stay explicit.
            </p>
          )}
          <DropdownMenuSeparator />
          <DropdownMenuItem asChild>
            <Link href="/workspace/settings">Console settings…</Link>
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
    </div>
  );
}

export function PowerModeBanner() {
  const { state, disableDangerousFeatures } = usePowerMode();
  if (!state.powerMode) return null;
  return (
    <div className="border-b border-amber-500/20 bg-amber-500/5 px-4 py-1.5">
      <div className="flex flex-wrap items-center justify-between gap-2 text-[11px] text-amber-100/90">
        <span>
          Lab Mode active: advanced surfaces are visible. Costly provider lanes still require explicit
          configuration.
        </span>
        <Button
          type="button"
          variant="ghost"
          size="sm"
          className="h-7 px-2 text-[11px] text-amber-100 hover:bg-amber-500/10"
          onClick={disableDangerousFeatures}
        >
          Safe subset only
        </Button>
      </div>
    </div>
  );
}
