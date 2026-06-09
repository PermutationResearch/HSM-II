"use client";

import Link from "next/link";
import { ChevronDown, Cpu } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/app/components/ui/dropdown-menu";
import { useExecutionProfile } from "@/app/context/ExecutionProfileContext";
import { usePowerMode } from "@/app/context/PowerModeContext";
import {
  profileAvailability,
  profileById,
  profilesForConsole,
  previewAutoLaneLabel,
  type ExecutionProfileId,
} from "@/app/lib/execution-profiles";
import { cn } from "@/app/lib/utils";

export function ExecutionProfileControl() {
  const { state: power } = usePowerMode();
  const { profileId, setProfileId, registry, registryLoading, autoLanePreview } =
    useExecutionProfile();
  const profile = profileById(profileId);
  const choices = profilesForConsole(
    power.powerMode,
    Boolean(power.enabledFeatures.traceRouter),
  );
  const harnessUp = registry.some((b) => b.id === "claude_harness" && b.available);
  const subtitle =
    profileId === "auto" ? autoLanePreview : profile.description.slice(0, 48);

  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button
          type="button"
          variant="outline"
          size="sm"
          className="inline-flex h-8 max-w-[min(220px,42vw)] gap-1.5 rounded-lg border-[color:var(--apple-separator)] bg-[color:var(--apple-surface-3)] px-2.5 font-sans text-[12px]"
          title="Execution lane for worker dispatch (Auto uses harness when healthy)"
        >
          <span
            className={cn(
              "size-1.5 shrink-0 rounded-full",
              harnessUp ? "bg-emerald-500" : "bg-amber-500/80",
            )}
            aria-hidden
          />
          <Cpu className="size-3.5 opacity-80" strokeWidth={1.5} aria-hidden />
          <span className="truncate">
            {profile.label}
            {profileId === "auto" ? (
              <span className="text-muted-foreground"> → {subtitle}</span>
            ) : null}
          </span>
          <ChevronDown className="size-3 shrink-0 opacity-50" aria-hidden />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="w-80">
        <DropdownMenuLabel className="font-sans text-xs">Execution lane</DropdownMenuLabel>
        <p className="px-2 pb-2 text-[10px] leading-snug text-muted-foreground">
          Like dynamic workflow plans: when the company harness is healthy, substantive work uses{" "}
          <span className="font-mono">/run</span> automatically. Override only when you need a fixed
          backend.
        </p>
        <DropdownMenuSeparator />
        {choices.map((p) => {
          const avail = profileAvailability(p, registry);
          return (
            <DropdownMenuItem
              key={p.id}
              disabled={!avail.ok && p.id !== "auto" && p.id !== "standard"}
              onSelect={() => setProfileId(p.id as ExecutionProfileId)}
              className={cn(profileId === p.id && "bg-accent")}
            >
              <div className="flex flex-col gap-0.5">
                <span className="font-medium">
                  {p.label}
                  {p.isAuto ? (
                    <span className="ml-1 font-normal text-muted-foreground">
                      → {previewAutoLaneLabel(registry)}
                    </span>
                  ) : null}
                </span>
                <span className="text-[10px] text-muted-foreground">{p.description}</span>
                {!avail.ok ? (
                  <span className="text-[10px] text-amber-600">{avail.reason}</span>
                ) : null}
              </div>
            </DropdownMenuItem>
          );
        })}
        <DropdownMenuSeparator />
        <DropdownMenuLabel className="text-[10px] font-normal text-muted-foreground">
          Registry {registryLoading ? "…" : "(refreshes every 30s)"}
        </DropdownMenuLabel>
        <div className="max-h-28 overflow-y-auto px-2 pb-2">
          <ul className="space-y-0.5 font-mono text-[10px]">
            {registry.map((b) => (
              <li key={b.id} className={b.available ? "text-emerald-600" : "text-muted-foreground"}>
                {b.available ? "●" : "○"} {b.id}
              </li>
            ))}
          </ul>
        </div>
        <DropdownMenuSeparator />
        <DropdownMenuItem asChild>
          <Link href="/workspace/trace">Execution trace</Link>
        </DropdownMenuItem>
        <DropdownMenuItem asChild>
          <Link href="/workspace/dynamic-plans">Dynamic workflow plans</Link>
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/** Compact lane chip in the operator chat rail. */
export function ExecutionLaneChip(props: {
  lane?: string | null;
  profileLabel?: string | null;
  blocked?: string | null;
}) {
  if (!props.lane && !props.profileLabel) return null;
  const text = props.lane ?? props.profileLabel ?? "";
  return (
    <Badge
      variant="outline"
      className="h-6 gap-1 font-mono text-[10px] font-normal text-muted-foreground"
      title={props.blocked ?? undefined}
    >
      <Cpu className="size-3 opacity-60" aria-hidden />
      {text}
      {props.blocked ? <span className="text-amber-600"> (fallback)</span> : null}
    </Badge>
  );
}

export function ExecutionProfileReceipt(props: {
  profileId?: string | null;
  profileLabel?: string | null;
  lane?: string | null;
  tier?: string | null;
  blocked?: string | null;
}) {
  if (!props.lane && !props.profileLabel && !props.profileId) return null;
  return (
    <p className="font-mono text-[10px] text-muted-foreground">
      Lane: {props.lane ?? props.profileLabel ?? props.profileId}
      {props.tier ? ` · ${props.tier}` : ""}
      {props.blocked ? ` · ${props.blocked}` : ""}
    </p>
  );
}
