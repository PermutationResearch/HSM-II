import type { ReactNode } from "react";
import type { Pace } from "@/app/lib/agent-work";
import { cn } from "@/app/lib/utils";

export const PACE_LABEL = {
  moving: "Moving",
  quiet: "Quiet",
  stalled: "Stalled",
  unknown: "No timing",
} satisfies Record<Pace, string>;

/** Colour carries state only: one dot per task, nothing else on the page is tinted. */
export const PACE_FILL = {
  moving: "bg-emerald-500",
  quiet: "bg-amber-500",
  stalled: "bg-destructive",
  unknown: "bg-muted-foreground/40",
} satisfies Record<Pace, string>;

export function plural(count: number, one: string, many = `${one}s`) {
  return `${count} ${count === 1 ? one : many}`;
}

export function words(value?: string) {
  return value ? value.replaceAll("_", " ") : undefined;
}

export function PaceTag({ pace, className }: { pace: Pace; className?: string }) {
  return (
    <span
      className={cn(
        "inline-flex items-center gap-1.5 whitespace-nowrap text-xs text-muted-foreground",
        className,
      )}
    >
      <span aria-hidden className={cn("size-1.5 rounded-full", PACE_FILL[pace])} />
      {PACE_LABEL[pace]}
    </span>
  );
}

/** Ids can run past 50 characters; callers decide whether to truncate or let them break. */
export function TaskId({ id, className }: { id: string; className?: string }) {
  return (
    <span
      title={id}
      className={cn("font-mono text-[11px] leading-5 text-muted-foreground", className)}
    >
      {id}
    </span>
  );
}

export function HolderMark({ name }: { name: string | null }) {
  return (
    <span
      aria-hidden
      className="flex size-5 shrink-0 items-center justify-center rounded-[5px] border border-admin-border bg-background font-mono text-[10px] uppercase text-foreground"
    >
      {(name ?? "–").slice(0, 1)}
    </span>
  );
}

export function Kbd({ children }: { children: ReactNode }) {
  return (
    <kbd className="hidden h-5 min-w-5 items-center justify-center rounded border border-admin-border bg-background px-1 font-mono text-[10px] text-muted-foreground sm:inline-flex">
      {children}
    </kbd>
  );
}

export function SectionLabel({ children, className }: { children: ReactNode; className?: string }) {
  return (
    <h3
      className={cn(
        "font-mono text-[10px] uppercase tracking-[0.12em] text-muted-foreground",
        className,
      )}
    >
      {children}
    </h3>
  );
}

/** An empty list says what would put something in it, not only that it is empty. */
export function EmptyState({ title, hint }: { title: string; hint: string }) {
  return (
    <div className="rounded-lg border border-dashed border-admin-border px-5 py-10">
      <p className="text-sm font-medium text-foreground">{title}</p>
      <p className="mt-1 max-w-md text-sm text-muted-foreground">{hint}</p>
    </div>
  );
}
