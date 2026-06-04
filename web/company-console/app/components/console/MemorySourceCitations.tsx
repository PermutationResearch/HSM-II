"use client";

import { BookOpen } from "lucide-react";
import type { MemorySourceCitation } from "@/app/lib/memory-source-citations";
import { cn } from "@/app/lib/utils";

type Props = {
  citations: MemorySourceCitation[];
  className?: string;
  onOpenSource?: (citation: MemorySourceCitation) => void;
};

export function MemorySourceCitations({ citations, className, onOpenSource }: Props) {
  if (citations.length === 0) return null;
  return (
    <div
      className={cn(
        "mt-2 rounded-lg border border-admin-border/80 bg-[#0c0c0e] px-2.5 py-2",
        className,
      )}
      role="region"
      aria-label="Sources cited from company memory"
    >
      <p className="mb-1.5 flex items-center gap-1.5 font-sans text-[10px] font-medium uppercase tracking-wide text-[#888888]">
        <BookOpen className="size-3 shrink-0" aria-hidden />
        Sources ({citations.length})
      </p>
      <ul className="flex flex-col gap-1.5">
        {citations.map((c, i) => (
          <li key={`${c.id}-${i}`}>
            <button
              type="button"
              className="w-full rounded-md px-2 py-1.5 text-left transition-colors hover:bg-white/[0.04]"
              onClick={() => onOpenSource?.(c)}
              title={c.excerpt}
            >
              <span className="font-sans text-[11px] font-medium text-[#c8c8c8]">
                [{i + 1}] {c.title}
              </span>
              {c.matchedVia?.length ? (
                <span className="ml-1 font-mono text-[9px] text-[#555555]">
                  {c.matchedVia.join(" · ")}
                </span>
              ) : null}
              <p className="mt-0.5 line-clamp-2 font-sans text-[10px] leading-snug text-[#666666]">
                {c.excerpt}
              </p>
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}
