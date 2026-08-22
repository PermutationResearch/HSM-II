"use client";

import { useEffect, useMemo, useState } from "react";
import { AlertTriangle, CheckCircle2, ChevronDown, Circle, Loader2, ShieldCheck } from "lucide-react";
import type { WorkTraceItem } from "@/app/lib/live-work-trace";
import { cn } from "@/app/lib/utils";

function elapsedLabel(startedAt: number | null, now: number): string {
  if (!startedAt) return "";
  const seconds = Math.max(0, Math.floor((now - startedAt) / 1000));
  return seconds < 60 ? `${seconds}s` : `${Math.floor(seconds / 60)}m ${seconds % 60}s`;
}

export function LiveWorkTrace({
  items,
  running,
  startedAt,
}: {
  items: WorkTraceItem[];
  running: boolean;
  startedAt: number | null;
}) {
  const [open, setOpen] = useState(true);
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!running) return;
    setOpen(true);
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [running, startedAt]);

  const completed = items.filter((item) => item.state === "complete").length;
  const verified = items.some((item) => item.verified);
  const failed = items.some((item) => item.state === "failed");
  const heading = running
    ? `Company OS is working${startedAt ? ` · ${elapsedLabel(startedAt, now)}` : ""}`
    : failed
      ? "Work stopped safely"
      : `${completed || items.length} step${(completed || items.length) === 1 ? "" : "s"}${verified ? " · verified" : ""}`;
  const statusText = useMemo(() => {
    const current = [...items].reverse().find((item) => item.state === "active" || item.state === "waiting");
    return current?.label ?? "Work trace";
  }, [items]);

  if (items.length === 0) return null;
  return (
    <section
      className="overflow-hidden rounded-lg border border-[color:var(--apple-separator)] bg-[#fffefa]"
      aria-label="Company OS work trace"
      data-testid="live-work-trace"
    >
      <button
        type="button"
        className="flex w-full items-center gap-2 px-3 py-2.5 text-left transition-colors duration-150 hover:bg-[color:var(--apple-surface-2)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-primary/25"
        onClick={() => setOpen((value) => !value)}
        aria-expanded={open}
      >
        {running ? (
          <Loader2 className="size-3.5 shrink-0 animate-spin text-primary motion-reduce:animate-none" aria-hidden />
        ) : failed ? (
          <AlertTriangle className="size-3.5 shrink-0 text-red-600" aria-hidden />
        ) : (
          <ShieldCheck className="size-3.5 shrink-0 text-emerald-700" aria-hidden />
        )}
        <span className="min-w-0 flex-1 truncate text-[11.5px] font-semibold text-[color:var(--apple-label)]">{heading}</span>
        {!open && running ? <span className="max-w-36 truncate text-[10px] text-[color:var(--apple-tertiary-label)]">{statusText}</span> : null}
        <ChevronDown className={cn("size-3.5 shrink-0 text-[color:var(--apple-tertiary-label)] transition-transform duration-200 motion-reduce:transition-none", open && "rotate-180")} aria-hidden />
      </button>
      {open ? (
        <div className="border-t border-[color:var(--apple-separator)] px-3 py-2" aria-live="polite" aria-atomic="false">
          <ol className="relative ml-1 space-y-0.5 before:absolute before:bottom-2 before:left-[6px] before:top-2 before:w-px before:bg-[color:var(--apple-separator)]">
            {items.map((item) => (
              <li key={item.id} className="relative flex min-h-7 items-start gap-2.5 py-1 text-[11px] leading-4">
                <span className="relative z-10 flex size-3.5 shrink-0 items-center justify-center bg-[#fffefa]">
                  {item.state === "active" ? (
                    <Loader2 className="size-3 animate-spin text-primary motion-reduce:animate-none" aria-hidden />
                  ) : item.state === "waiting" ? (
                    <Circle className="size-2.5 fill-amber-400 text-amber-500" aria-hidden />
                  ) : item.state === "failed" ? (
                    <AlertTriangle className="size-3 text-red-600" aria-hidden />
                  ) : (
                    <CheckCircle2 className="size-3 text-emerald-700" aria-hidden />
                  )}
                </span>
                <span className={cn("min-w-0 flex-1", item.state === "active" ? "font-medium text-[color:var(--apple-label)]" : item.state === "waiting" ? "text-amber-800" : item.state === "failed" ? "text-red-700" : "text-[color:var(--apple-secondary-label)]")}>
                  {item.label}
                  {item.detail ? <span className="ml-1 text-[10px] text-[color:var(--apple-tertiary-label)]">· {item.detail}</span> : null}
                </span>
              </li>
            ))}
          </ol>
          <p className="sr-only">This trace reports actions and receipts. It does not expose private model reasoning.</p>
        </div>
      ) : null}
    </section>
  );
}

