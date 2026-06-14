"use client";

import { useEffect, useState } from "react";

import { getCompanyConsoleAppUrl } from "@/app/lib/console-api-base";
import { cn } from "@/app/lib/utils";

type RuntimeSnapshot = {
  label: string;
  demoLine: string;
  smallModelDemo: boolean;
  worker?: { ollama_model: string; smallModel: boolean } | null;
  sidecars?: {
    dependencies?: Array<{
      source?: string;
      installed?: boolean;
      linked?: boolean;
      unavailable_reason?: string | null;
      compatibility_warning?: string | null;
      legacy_bd_alias?: { installed?: boolean; unavailable_reason?: string | null };
      [key: string]: unknown;
    }>;
  } | null;
};

type LiveRuntime = {
  label: string;
  demoLine?: string;
  smallModelDemo?: boolean;
};

type Props = {
  live?: LiveRuntime | null;
  className?: string;
};

export function AgentChatRuntimeBadge({ live, className }: Props) {
  const [snapshot, setSnapshot] = useState<RuntimeSnapshot | null>(null);
  const [err, setErr] = useState(false);

  useEffect(() => {
    let cancelled = false;
    (async () => {
      try {
        const res = await fetch(getCompanyConsoleAppUrl("/api/agent-chat-runtime"), { cache: "no-store" });
        if (!res.ok) throw new Error(String(res.status));
        const j = (await res.json()) as RuntimeSnapshot;
        if (!cancelled) {
          setSnapshot(j);
          setErr(false);
        }
      } catch {
        if (!cancelled) setErr(true);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, []);

  const label = live?.label ?? snapshot?.label;
  const demoLine = live?.demoLine ?? snapshot?.demoLine;
  const small = live?.smallModelDemo ?? snapshot?.smallModelDemo ?? snapshot?.worker?.smallModel ?? false;
  const sidecarSummary = snapshot?.sidecars?.dependencies
    ?.map((dependency) => {
      const source = dependency.source ?? "sidecar";
      if (source === "beads_rust") {
        const brReady = dependency.installed && !dependency.unavailable_reason;
        const bdReady = dependency.legacy_bd_alias?.installed === true;
        return `br:${brReady ? "ready" : "blocked"} bd:${bdReady ? "ready" : "missing"}`;
      }
      if (source === "beads_viewer") {
        return `bv:${dependency.installed && !dependency.unavailable_reason ? "ready" : "blocked"}`;
      }
      if (source === "cass_memory_system") {
        const status = dependency.installed && !dependency.unavailable_reason ? "ready" : "blocked";
        return `cm:${status}`;
      }
      if (source === "cass") {
        const status = dependency.installed && !dependency.unavailable_reason ? "ready" : "blocked";
        return `cass:${status}`;
      }
      if (source === "asupersync") {
        return `asupersync:${dependency.linked ? "linked" : "blocked"}`;
      }
      return `${source}:${dependency.installed ? "ready" : "blocked"}`;
    })
    .filter(Boolean)
    .join(" · ");

  if (err && !label) return null;
  if (!label) {
    return (
      <div className={cn("px-4 py-1.5 font-sans text-[11px] text-[#555555]", className)}>
        Loading runtime…
      </div>
    );
  }

  return (
    <div
      className={cn(
        "border-b px-4 py-2",
        small ? "border-[#2a4a2a] bg-[#0a140a]/80" : "border-[#1a1a1a] bg-[#0a0a0a]",
        className,
      )}
    >
      <div className="flex flex-wrap items-center gap-2">
        <span
          className={cn(
            "rounded-full px-2.5 py-0.5 font-mono text-[10px] uppercase tracking-[0.08em]",
            small ? "bg-[#1a3a1a] text-[#7dd87d]" : "bg-[#1a1a1e] text-[#aaaaaa]",
          )}
          title="Model executing worker tools (execute-worker path)"
        >
          {small ? "Small-model mode" : "Agent runtime"}
        </span>
        <span className="font-mono text-[11px] text-[#c8c8c8]">{label}</span>
      </div>
      {demoLine ? (
        <p className={cn("mt-1 font-sans text-[11px] leading-snug", small ? "text-[#6a9a6a]" : "text-[#666666]")}>
          {demoLine}
        </p>
      ) : null}
      {sidecarSummary ? (
        <p className="mt-1 font-mono text-[10px] leading-snug text-[#7c8590]">{sidecarSummary}</p>
      ) : null}
    </div>
  );
}
