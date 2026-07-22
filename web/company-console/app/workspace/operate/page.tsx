"use client";

import Link from "next/link";
import { WorkspacePagePattern } from "@/app/components/workspace/WorkspacePagePattern";
import { createWorkspaceRouteState } from "@/app/lib/workspace-page-contract";
import { WORKSPACE_SURFACE_DIRECTORY } from "@/app/components/console/ConsoleAppShell";

const routeState = createWorkspaceRouteState({
  kind: "ready",
  label: "Ready",
  detail: "Every operating surface is grouped here by job. Nothing was removed — only regrouped.",
  primaryAction: {
    label: "Review governance",
    href: "/workspace/governance",
  },
  requirements: [
    { label: "Company selected in the header", met: true },
    { label: "Company OS API reachable", met: true, detail: "Health shows in the sidebar footer" },
  ],
  evidence: [
    { label: "Governed actions leave receipts", available: true, detail: "See Proof for run receipts and the trust trail" },
    { label: "Daemon fires create tasks and receipts", available: true, detail: "Automation section below" },
  ],
  recovery: [
    { label: "Search everything", href: "/workspace/search", detail: "If a surface is not listed where you expect it" },
    { label: "System health", href: "/workspace/runtime" },
  ],
});

export default function OperatePage() {
  return (
    <WorkspacePagePattern
      eyebrow="Operate"
      title="Operate the company"
      description="Govern who may act, connect data and models, automate repeatable work with daemons, and watch spend and system health."
      routeState={routeState}
    >
      <div className="grid gap-4 md:grid-cols-2">
        {WORKSPACE_SURFACE_DIRECTORY.map((section) => (
          <section
            key={section.heading}
            aria-label={section.heading}
            className="rounded-2xl border border-[color:var(--apple-separator)] bg-[color:var(--apple-surface-2)] p-4"
          >
            <h2 className="font-sans text-[15px] font-semibold text-[color:var(--apple-label)]">{section.heading}</h2>
            <p className="mt-0.5 text-[12.5px] text-[color:var(--apple-secondary-label)]">{section.blurb}</p>
            <ul className="mt-3 space-y-0.5">
              {section.entries.map((entry) => (
                <li key={entry.href}>
                  <Link
                    href={entry.href}
                    title={entry.title}
                    className="flex items-baseline justify-between gap-3 rounded-lg px-2.5 py-1.5 transition-colors duration-[130ms] hover:bg-[color:var(--apple-fill-secondary)]"
                  >
                    <span className="font-sans text-[13.5px] font-medium text-[color:var(--apple-label)]">{entry.label}</span>
                    <span className="min-w-0 truncate text-right font-sans text-[11.5px] text-[color:var(--apple-tertiary-label)]">
                      {entry.title}
                    </span>
                  </Link>
                </li>
              ))}
            </ul>
          </section>
        ))}
      </div>
    </WorkspacePagePattern>
  );
}
