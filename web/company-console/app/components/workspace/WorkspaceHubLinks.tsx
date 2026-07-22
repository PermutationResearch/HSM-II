"use client";

import Link from "next/link";
import { usePathname } from "next/navigation";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { cn } from "@/app/lib/utils";

type HubLink = { href: string; label: string; hint: string };

type HubGroup = { id: string; label: string; blurb: string; links: HubLink[] };

const GROUPS: HubGroup[] = [
  {
    id: "work",
    label: "Work",
    blurb: "Triage tasks and human gates",
    links: [
      { href: "/workspace/dashboard", label: "Dashboard", hint: "Company overview, counts, and shortcuts into queues" },
      { href: "/workspace/issues", label: "All tasks", hint: "Every task — filter by state, owner, or priority" },
      { href: "/workspace/approvals", label: "Approvals", hint: "Items waiting on policy or human decision" },
      { href: "/workspace/my-work", label: "Your tasks", hint: "Tasks relevant to you" },
    ],
  },
  {
    id: "team",
    label: "Team & assets",
    blurb: "Agents, SOPs, and packs",
    links: [
      { href: "/workspace/agents", label: "Agents", hint: "Roster agents, workspace files, memory, skills" },
      { href: "/workspace/coordination", label: "Coordination", hint: "Durable agent channels, delivery, and acknowledgements" },
      { href: "/workspace/credentials", label: "Connectors", hint: "Company API keys, connectors, and MCP-ready service auth" },
      { href: "/workspace/playbooks", label: "SOPs", hint: "Author procedures and implement as tasks" },
      { href: "/workspace/marketplace", label: "Marketplace", hint: "Add or install company packs from catalog" },
    ],
  },
  {
    id: "insights",
    label: "Insights",
    blurb: "Signals, spend, and structure",
    links: [
      { href: "/workspace/intelligence", label: "Intelligence", hint: "Goals, workflow feed, and runtime summary" },
      { href: "/workspace/costs", label: "Costs", hint: "Spend rollups for the company" },
      { href: "/workspace/graph", label: "Graph", hint: "Hypergraph / trail views" },
      { href: "/workspace/architecture", label: "Architecture", hint: "HSM-II blueprint (RON); company ops live in the pack" },
    ],
  },
];

function NoWorkspaceBanner() {
  return (
    <p className="rounded border border-[#D4A843]/40 bg-[#D4A843]/10 px-3 py-2 font-mono text-[11px] normal-case tracking-normal text-[#e8e8e8]">
      No company workspaces yet —{" "}
      <Link href="/workspace/marketplace" className="font-semibold text-[#79b8ff] underline-offset-2 hover:underline">
        open Marketplace
      </Link>{" "}
      to add one from the catalog.
    </p>
  );
}

function linkActive(pathname: string, href: string): boolean {
  if (pathname === href) return true;
  if (href === "/workspace/dashboard") return false;
  if (href === "/workspace/agents" && /^\/workspace\/agents\//i.test(pathname)) return true;
  return pathname.startsWith(href + "/");
}

/**
 * Compact horizontal pill strip — quick jumps between workspace surfaces.
 * Shows on all non-dashboard pages so users can hop around without hunting the sidebar.
 */
export function WorkspaceHubLinks() {
  const pathname = usePathname() ?? "";
  const { companies, postgresOk, companiesLoading } = useWorkspace();
  const needsWorkspace = postgresOk && !companiesLoading && companies.length === 0;

  if (pathname === "/workspace/dashboard") {
    return needsWorkspace ? (
      <div className="mb-5 border-b border-[#2c2c2e] pb-4">
        <NoWorkspaceBanner />
      </div>
    ) : null;
  }

  return (
    <nav aria-label="Workspace sections" className="mb-5 border-b border-[#2c2c2e] pb-3">
      {needsWorkspace ? <div className="mb-3"><NoWorkspaceBanner /></div> : null}
      <div className="flex flex-wrap items-center gap-1">
        {GROUPS.map((g, gi) => (
          <div key={g.id} className="flex items-center gap-1">
            {gi > 0 ? (
              <span className="mx-0.5 h-4 w-px bg-[#3a3a3c]" aria-hidden />
            ) : null}
            {g.links.map((item) => {
              const active = linkActive(pathname, item.href);
              return (
                <Link
                  key={item.href}
                  href={item.href}
                  title={item.hint}
                  className={cn(
                    "whitespace-nowrap rounded-lg px-3 py-1.5 font-sans text-[13px] font-medium",
                    "transition-colors duration-[130ms]",
                    active
                      ? "bg-white/[0.12] text-white"
                      : "text-[#636366] hover:bg-white/[0.07] hover:text-[#ebebf5]",
                  )}
                >
                  {item.label}
                </Link>
              );
            })}
          </div>
        ))}
      </div>
    </nav>
  );
}
