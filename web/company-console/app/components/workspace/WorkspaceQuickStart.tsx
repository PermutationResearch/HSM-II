"use client";

import { useCallback, useEffect, useState } from "react";
import Link from "next/link";
import { ArrowRight, LayoutList, Sparkles } from "lucide-react";
import { OPERATOR_ETHOS } from "@/app/lib/operator-ethos-copy";

const STORAGE_KEY = "hsm-ws-quickstart-collapsed";

/**
 * Short, skimmable orientation for operators — dismissible so power users reclaim vertical space.
 */
export function WorkspaceQuickStart() {
  const [open, setOpen] = useState(true);

  useEffect(() => {
    try {
      if (typeof window !== "undefined" && window.localStorage.getItem(STORAGE_KEY) === "1") {
        setOpen(false);
      }
    } catch {
      /* ignore */
    }
  }, []);

  const collapse = useCallback(() => {
    setOpen(false);
    try {
      window.localStorage.setItem(STORAGE_KEY, "1");
    } catch {
      /* ignore */
    }
  }, []);

  if (!open) {
    return (
      <button
        type="button"
        onClick={() => {
          setOpen(true);
          try {
            window.localStorage.removeItem(STORAGE_KEY);
          } catch {
            /* ignore */
          }
        }}
        className="mb-3 flex w-full items-center gap-2 rounded-lg border border-[#333333] bg-[#111111] px-3 py-2 text-left font-mono text-[11px] text-[#888888] transition-colors hover:border-[#444444] hover:text-[#cccccc]"
      >
        <Sparkles className="size-3.5 shrink-0 text-[#79b8ff]/80" aria-hidden />
        Show workspace tips
      </button>
    );
  }

  return (
    <section
      className="mb-4 rounded-xl border border-[#2c2c2e] bg-[#111111] p-4"
      aria-labelledby="ws-quickstart-title"
    >
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0">
          <div className="flex items-center gap-2">
            <Sparkles className="size-4 shrink-0 text-[#79b8ff]" aria-hidden />
            <h2 id="ws-quickstart-title" className="text-sm font-medium tracking-tight text-[#e8e8e8]">
              Start here
            </h2>
          </div>
          <p className="mt-2 max-w-3xl text-sm leading-relaxed text-[#8B949E]">
            {OPERATOR_ETHOS.quickStartLead}
          </p>
        </div>
        <button
          type="button"
          onClick={collapse}
          className="rounded px-2 py-1 font-mono text-[10px] uppercase tracking-wide text-[#666666] hover:bg-white/5 hover:text-[#aaaaaa]"
        >
          Hide
        </button>
      </div>

      <div className="mt-4 grid gap-2 md:grid-cols-3">
        <Link
          href="/workspace/dashboard"
          className="flex items-center justify-between rounded-lg border border-[#2c2c2e] bg-black/20 px-3 py-2.5 text-left transition-colors hover:bg-white/[0.04]"
        >
          <div>
            <p className="text-[12px] font-medium text-[#e8e8e8]">{OPERATOR_ETHOS.step1Title}</p>
            <p className="mt-0.5 text-xs text-[#8B949E]">Check health, spend, and agent load.</p>
          </div>
          <ArrowRight className="size-3.5 shrink-0 text-[#636366]" aria-hidden />
        </Link>
        <Link
          href="/workspace/issues"
          className="flex items-center justify-between rounded-lg border border-[#2c2c2e] bg-black/20 px-3 py-2.5 text-left transition-colors hover:bg-white/[0.04]"
        >
          <div>
            <p className="text-[12px] font-medium text-[#e8e8e8]">{OPERATOR_ETHOS.step2Title}</p>
            <p className="mt-0.5 text-xs text-[#8B949E]">Create work, filter backlog, and open stuck tasks.</p>
          </div>
          <ArrowRight className="size-3.5 shrink-0 text-[#636366]" aria-hidden />
        </Link>
        <Link
          href="/workspace/approvals"
          className="flex items-center justify-between rounded-lg border border-[#2c2c2e] bg-black/20 px-3 py-2.5 text-left transition-colors hover:bg-white/[0.04]"
        >
          <div>
            <p className="text-[12px] font-medium text-[#e8e8e8]">{OPERATOR_ETHOS.step3Title}</p>
            <p className="mt-0.5 text-xs text-[#8B949E]">Handle the decisions only humans should make.</p>
          </div>
          <ArrowRight className="size-3.5 shrink-0 text-[#636366]" aria-hidden />
        </Link>
      </div>

      <p className="mt-3 flex items-center gap-1 font-mono text-[10px] text-[#666666]">
        <LayoutList className="size-3" aria-hidden />
        Press <kbd className="rounded border border-[#444444] bg-[#1a1a1a] px-1 py-px">⌘K</kbd> to jump anywhere in the console.
      </p>
    </section>
  );
}
