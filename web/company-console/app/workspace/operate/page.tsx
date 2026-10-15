"use client";

import Link from "next/link";
import { ArrowUpRight, CheckCircle2, CircleGauge, ShieldCheck } from "lucide-react";
import { WORKSPACE_SURFACE_DIRECTORY } from "@/app/components/console/ConsoleAppShell";
import { WorkspaceControlPanel } from "@/app/components/workspace/WorkspaceControlPanel";

export default function OperatePage() {
  return (
    <div className="mx-auto w-full max-w-[1160px] pb-12" data-operate-directory="">
      <header className="border-b border-[color:var(--apple-separator)] pb-6 pt-1">
        <p className="font-sans text-[11px] font-semibold uppercase tracking-[0.12em] text-primary">
          Control plane
        </p>
        <div className="mt-2 grid gap-3 lg:grid-cols-[minmax(0,1fr)_minmax(280px,420px)] lg:items-end">
          <h1 className="font-sans text-[30px] font-semibold tracking-[-0.035em] text-[color:var(--apple-label)] sm:text-[36px]">
            Operate the company
          </h1>
          <p className="max-w-xl font-sans text-[13px] leading-relaxed text-[color:var(--apple-secondary-label)] lg:text-right">
            Govern access, connect the stack, automate repeatable work, and inspect the system from one directory.
          </p>
        </div>
      </header>

      <section
        aria-label="Operating status"
        className="grid border-b border-[color:var(--apple-separator)] sm:grid-cols-3"
      >
        <Link
          href="/workspace/governance"
          className="group flex items-center gap-3 border-b border-[color:var(--apple-separator)] py-3.5 sm:border-b-0 sm:border-r sm:pr-4"
        >
          <ShieldCheck className="size-4 text-emerald-600" strokeWidth={1.6} aria-hidden />
          <span className="min-w-0">
            <span className="block text-[11px] text-[color:var(--apple-tertiary-label)]">Authority</span>
            <span className="block truncate text-[12.5px] font-medium text-[color:var(--apple-label)] group-hover:text-primary">Governed actions</span>
          </span>
        </Link>
        <Link
          href="/workspace/quality"
          className="group flex items-center gap-3 border-b border-[color:var(--apple-separator)] py-3.5 sm:border-b-0 sm:border-r sm:px-4"
        >
          <CheckCircle2 className="size-4 text-emerald-600" strokeWidth={1.6} aria-hidden />
          <span className="min-w-0">
            <span className="block text-[11px] text-[color:var(--apple-tertiary-label)]">Proof</span>
            <span className="block truncate text-[12.5px] font-medium text-[color:var(--apple-label)] group-hover:text-primary">Receipts enabled</span>
          </span>
        </Link>
        <Link
          href="/workspace/runtime"
          className="group flex items-center gap-3 py-3.5 sm:pl-4"
        >
          <CircleGauge className="size-4 text-[color:var(--apple-secondary-label)]" strokeWidth={1.6} aria-hidden />
          <span className="min-w-0">
            <span className="block text-[11px] text-[color:var(--apple-tertiary-label)]">Runtime</span>
            <span className="block truncate text-[12.5px] font-medium text-[color:var(--apple-label)] group-hover:text-primary">Inspect system health</span>
          </span>
        </Link>
      </section>

      <WorkspaceControlPanel />
      <div className="divide-y divide-[color:var(--apple-separator)]">
        {WORKSPACE_SURFACE_DIRECTORY.map((section) => (
          <section
            key={section.heading}
            aria-labelledby={`operate-${section.heading.toLowerCase().replace(/[^a-z0-9]+/g, "-")}`}
            className="grid gap-3 py-6 md:grid-cols-[190px_minmax(0,1fr)] md:gap-8"
          >
            <div>
              <h2
                id={`operate-${section.heading.toLowerCase().replace(/[^a-z0-9]+/g, "-")}`}
                className="font-sans text-[13px] font-semibold text-[color:var(--apple-label)]"
              >
                {section.heading}
              </h2>
              <p className="mt-1 max-w-[18rem] text-[11.5px] leading-relaxed text-[color:var(--apple-tertiary-label)]">
                {section.blurb}
              </p>
            </div>
            <ul className="grid gap-x-7 sm:grid-cols-2">
              {section.entries.map((entry) => (
                <li key={entry.href} className="border-b border-[color:var(--apple-separator)] last:border-b-0 sm:[&:nth-last-child(-n+2)]:border-b-0">
                  <Link
                    href={entry.href}
                    title={entry.title}
                    className="group flex min-h-14 items-center gap-3 py-2.5"
                  >
                    <span className="min-w-0 flex-1">
                      <span className="block font-sans text-[13px] font-medium text-[color:var(--apple-label)] group-hover:text-primary">
                        {entry.label}
                      </span>
                      <span className="mt-0.5 block truncate font-sans text-[11.5px] text-[color:var(--apple-tertiary-label)]">
                        {entry.title}
                      </span>
                    </span>
                    <ArrowUpRight
                      className="size-3.5 shrink-0 text-[color:var(--apple-tertiary-label)] transition-transform duration-150 group-hover:-translate-y-0.5 group-hover:translate-x-0.5 group-hover:text-primary"
                      strokeWidth={1.5}
                      aria-hidden
                    />
                  </Link>
                </li>
              ))}
            </ul>
          </section>
        ))}
      </div>
    </div>
  );
}
