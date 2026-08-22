"use client";

import Link from "next/link";
import { ChevronDown, Cpu, Shield, Zap } from "lucide-react";
import { Button } from "@/app/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuCheckboxItem,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/app/components/ui/dropdown-menu";
import { useExecutionProfile } from "@/app/context/ExecutionProfileContext";
import { usePowerMode } from "@/app/context/PowerModeContext";
import {
  profileAvailability,
  profileById,
  profilesForConsole,
} from "@/app/lib/execution-profiles";

/**
 * One progressive-disclosure entry point for execution policy. The header used
 * to expose execution lane and Lab Mode as two equally prominent controls even
 * though both answer the same operator question: how should this work run?
 */
export function RuntimeControl() {
  const { state: power, setPowerMode, disableDangerousFeatures } = usePowerMode();
  const { profileId, setProfileId, registry, registryLoading, autoLanePreview } =
    useExecutionProfile();
  const profile = profileById(profileId);
  const choices = profilesForConsole(
    power.powerMode,
    Boolean(power.enabledFeatures.traceRouter),
  );
  const onlineCount = registry.filter((backend) => backend.available).length;

  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button
          type="button"
          variant="outline"
          size="sm"
          className="h-8 max-w-[min(220px,38vw)] gap-1.5 rounded-lg border-[color:var(--apple-separator)] bg-[color:var(--apple-surface-3)] px-2.5 font-sans text-[12px]"
          title="Execution lane and advanced runtime options"
        >
          <span
            className={`size-1.5 shrink-0 rounded-full ${onlineCount > 0 ? "bg-emerald-500" : "bg-amber-500"}`}
            aria-hidden
          />
          <Cpu className="size-3.5 shrink-0 opacity-70" strokeWidth={1.5} aria-hidden />
          <span className="hidden text-[color:var(--apple-tertiary-label)] sm:inline">Runtime</span>
          <span className="truncate font-medium text-[color:var(--apple-label)]">
            {profile.label}
          </span>
          {power.powerMode ? (
            <span className="hidden items-center gap-0.5 text-[10px] font-medium text-amber-600 md:flex">
              <Zap className="size-3" aria-hidden /> Lab
            </span>
          ) : null}
          <ChevronDown className="size-3 shrink-0 opacity-45" aria-hidden />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="w-[min(24rem,calc(100vw-1rem))]">
        <DropdownMenuLabel className="font-sans text-xs">Execution lane</DropdownMenuLabel>
        <p className="px-2 pb-1.5 text-[11px] leading-snug text-muted-foreground">
          Auto is recommended and currently routes to {autoLanePreview}.
        </p>
        <DropdownMenuRadioGroup
          value={profileId}
          onValueChange={(value) => {
            const next = choices.find((choice) => choice.id === value);
            if (next) setProfileId(next.id);
          }}
        >
          {choices.map((choice) => {
            const availability = profileAvailability(choice, registry);
            return (
              <DropdownMenuRadioItem
                key={choice.id}
                value={choice.id}
                disabled={!availability.ok && choice.id !== "auto" && choice.id !== "standard"}
                className="items-start py-2"
              >
                <span className="flex min-w-0 flex-col">
                  <span className="font-medium">{choice.label}</span>
                  <span className="text-[10px] leading-snug text-muted-foreground">
                    {availability.ok ? choice.description : availability.reason}
                  </span>
                </span>
              </DropdownMenuRadioItem>
            );
          })}
        </DropdownMenuRadioGroup>
        <DropdownMenuSeparator />
        <DropdownMenuLabel className="flex items-center justify-between font-sans text-xs">
          <span>Advanced runtime</span>
          <span className="font-mono text-[9px] font-normal text-muted-foreground">
            {registryLoading ? "checking…" : `${onlineCount}/${registry.length} online`}
          </span>
        </DropdownMenuLabel>
        <DropdownMenuCheckboxItem
          checked={power.powerMode}
          onCheckedChange={(checked) => setPowerMode(checked === true)}
        >
          Enable Lab Mode
        </DropdownMenuCheckboxItem>
        {power.powerMode ? (
          <DropdownMenuItem onSelect={disableDangerousFeatures}>
            <Shield className="size-3.5 opacity-70" aria-hidden />
            Use safe feature subset
          </DropdownMenuItem>
        ) : null}
        <DropdownMenuSeparator />
        <DropdownMenuItem asChild>
          <Link href="/workspace/settings">Runtime settings…</Link>
        </DropdownMenuItem>
        <DropdownMenuItem asChild>
          <Link href="/workspace/trace">View routing receipts…</Link>
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
