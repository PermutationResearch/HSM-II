"use client";

import Link from "next/link";
import { usePathname, useSearchParams } from "next/navigation";
import {
  Suspense,
  useEffect,
  useMemo,
  useRef,
  useState,
  type Dispatch,
  type SetStateAction,
} from "react";
import {
  ClipboardCheck,
  ChevronDown,
  FolderKanban,
  GitBranch,
  Hexagon,
  MessagesSquare,
  Settings,
  Sparkles,
  TrendingUp,
  Camera,
  HardDrive,
  PanelLeftClose,
  PanelLeftOpen,
  PanelRight,
  PanelRightClose,
  Search,
  Zap,
  type LucideIcon,
} from "lucide-react";
import { readKnownValue } from "@/app/lib/known-value";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";
import {
  Breadcrumb,
  BreadcrumbItem,
  BreadcrumbLink,
  BreadcrumbList,
  BreadcrumbPage,
  BreadcrumbSeparator,
} from "@/app/components/ui/breadcrumb";
import { Button } from "@/app/components/ui/button";
import { OPERATOR_ETHOS } from "@/app/lib/operator-ethos-copy";
import { cn } from "@/app/lib/utils";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { CompanySearchCommand } from "@/app/components/console/CompanySearchCommand";
import { WorkspaceRightRail } from "@/app/components/console/WorkspaceRightRail";
import { AGENT_SESSION_HANDOFF_EVENT } from "@/app/lib/agent-session-handoff";
import { WorkspaceProjectsNav } from "@/app/components/console/WorkspaceProjectsNav";
import { RuntimeControl } from "@/app/components/console/RuntimeControl";
import { usePowerMode } from "@/app/context/PowerModeContext";
import { POWER_MODE_NAV } from "@/app/lib/power-mode";
import { workspaceNavActive } from "@/app/lib/workspace-nav";

type NavItem = { href: string; label: string; icon: LucideIcon; title: string };

type PendingCompanyAccessRequest = {
  id: string;
  displayName: string;
  deviceName: string;
  requestedRole: string;
  note: string | null;
};

/** Short primary list — everyday surfaces only (Apple-style shallow nav). */
const WORKSPACE_NAV_PRIMARY: NavItem[] = [
  {
    href: "/workspace/start",
    label: "Chat",
    icon: MessagesSquare,
    title: "The front door — tell the company what needs to happen",
  },
  {
    href: "/workspace/issues",
    label: "Work",
    icon: FolderKanban,
    title: "One task ledger — every task, ready work, and approvals",
  },
  {
    href: "/workspace/quality",
    label: "Proof",
    icon: ClipboardCheck,
    title: "Receipts, quality, and run history for every task",
  },
  {
    href: "/workspace/operate",
    label: "Operate",
    icon: Settings,
    title: "Govern, connect, automate, and observe the company",
  },
];

/**
 * Every workspace surface, grouped by job. This is the single source of truth
 * for the full sidebar directory and the Operate hub; common routes may also
 * appear in the primary sidebar for one-click access.
 * Vocabulary contract: work = "task", evidence = "receipt", automation = "daemon".
 */
export type SurfaceDirectoryEntry = { href: string; label: string; title: string };
export type SurfaceDirectorySection = {
  heading: string;
  blurb: string;
  entries: SurfaceDirectoryEntry[];
};

export const WORKSPACE_SURFACE_DIRECTORY: SurfaceDirectorySection[] = [
  {
    heading: "Work views",
    blurb: "Lenses over the same task ledger.",
    entries: [
      {
        href: "/workspace/dashboard",
        label: "Overview",
        title: "Agents, tasks, and spend at a glance",
      },
      {
        href: "/workspace/world",
        label: "World",
        title: "Capabilities your company added by asking: propose, decide, run",
      },
      {
        href: "/workspace/recovery",
        label: "Recovery",
        title: "Review recovery proposals and monitor approved recovery actions",
      },
      {
        href: "/workspace/radar",
        label: "Outcome Radar",
        title: "Ranked, evidence-backed next moves",
      },
      {
        href: "/workspace/scenarios",
        label: "Scenario rehearsal",
        title: "Forecasts and decision rehearsal",
      },
      {
        href: "/workspace/voice",
        label: "Voice intake",
        title: "Reviewed dictation to verified task evidence",
      },
      {
        href: "/workspace/review",
        label: "Diff review",
        title: "Diff review and worktree recovery",
      },
      {
        href: "/workspace/beads",
        label: "Ledger",
        title: "Task graph, dependencies, and ready work",
      },
      { href: "/workspace/search", label: "Search", title: "Company-wide search" },
      { href: "/workspace/files", label: "Files", title: "Workspace files and document evidence" },
      {
        href: "/workspace/web-clone",
        label: "Website studio",
        title: "Build a company website with the source-first web-clone workflow",
      },
      {
        href: "/workspace/openvid",
        label: "Presentation studio",
        title: "Record, edit, and import presentation video with Openvid",
      },
    ],
  },
  {
    heading: "Automation",
    blurb: "Daemons do narrow, repeatable company work with receipts.",
    entries: [
      {
        href: "/workspace/daemons",
        label: "Daemons",
        title: "Versioned DAEMON.md automation packages",
      },
      {
        href: "/workspace/workflows",
        label: "Daemon flows",
        title: "Multi-step compiled pipelines",
      },
      { href: "/workspace/routines", label: "Daemon runs", title: "Runs, env, and coalescing" },
      {
        href: "/workspace/automations",
        label: "One-click tasks",
        title: "Reports, triage, quality scans",
      },
      {
        href: "/workspace/mission-control",
        label: "Admission",
        title: "What can start now — decisions, limits, budgets, and receipts",
      },
      {
        href: "/workspace/playbooks",
        label: "SOPs",
        title: "Author procedures and implement them as tasks",
      },
      {
        href: "/workspace/context-canvas",
        label: "Context canvas",
        title: "Branch from documents, receipts, and tasks",
      },
    ],
  },
  {
    heading: "Review & proof",
    blurb: "Inspect what happened before it becomes durable company practice.",
    entries: [
      {
        href: "/workspace/learn",
        label: "Lessons",
        title: "Repeated human overrides ready for review",
      },
    ],
  },
  {
    heading: "Access & governance",
    blurb: "Who may act, with what authority, on whose behalf.",
    entries: [
      {
        href: "/workspace/governance",
        label: "Governance",
        title: "Principal authentication, scoped delegation, enforcement policy",
      },
      {
        href: "/workspace/prompts",
        label: "System prompts",
        title: "Versioned prompt layers, review, and activation gates",
      },
      {
        href: "/workspace/permissions",
        label: "Grants",
        title: "Protected assignment permissions",
      },
      { href: "/workspace/credentials", label: "Connectors", title: "API keys and integrations" },
      {
        href: "/financial-agents",
        label: "Financial agents",
        title: "Financial APIs, MCP gateways, SDKs, and market data",
      },
      {
        href: "/workspace/extensions",
        label: "Extensions",
        title: "Stage signed packages and manage capability grants",
      },
      {
        href: "/workspace/applications",
        label: "Applications",
        title: "Use installed company forms and records",
      },
      { href: "/workspace/models", label: "Models", title: "Provider keys and connection tests" },
    ],
  },
  {
    heading: "Team",
    blurb: "The agents doing the work.",
    entries: [
      {
        href: "/workspace/together",
        label: "Together",
        title: "Invite a partner, follow the work, and review together",
      },
      { href: "/workspace/agents", label: "Agents", title: "Team roster, skills, workspace files" },
      {
        href: "/workspace/agent-work",
        label: "Agent work",
        title: "Which agent holds each task, what has stalled, and what finished",
      },
      // Its only link used to be the always-on hub grid. That grid is gone, so
      // without this entry the surface would still route but nothing would point
      // at it — the exact orphaning WORKSPACE_SURFACE_DIRECTORY exists to prevent.
      {
        href: "/workspace/coordination",
        label: "Coordination",
        title: "Durable agent channels, delivery, and acknowledgements",
      },
      { href: "/workspace/hire", label: "Hire", title: "Build your AI team" },
      { href: "/workspace/squads", label: "Squads", title: "Stable agent-team routing" },
      { href: "/workspace/council", label: "Council", title: "Multi-agent decisions" },
      {
        href: "/workspace/marketplace",
        label: "Skills",
        title: "Install company packs and skills",
      },
    ],
  },
  {
    heading: "Data & memory",
    blurb: "What the company knows.",
    entries: [
      {
        href: "/workspace/crm",
        label: "CRM",
        title: "Accounts, pipeline health, and activity from company customers and deals",
      },
      {
        href: "/workspace/business-data",
        label: "Business Data",
        title: "Business entities, definitions, quality, and analytics",
      },
      {
        href: "/workspace/sync",
        label: "Sync",
        title: "Import, export, and local-cloud activation",
      },
      { href: "/workspace/graph", label: "Map", title: "How knowledge connects" },
      { href: "/workspace/intelligence", label: "Activity", title: "Goals and workflow feed" },
      {
        href: "/workspace/news",
        label: "News digest",
        title: "On-demand AI-news digests from the configured feed",
      },
      {
        href: "/workspace/dialogue",
        label: "Dialogue branches",
        title: "Session reasoning branches, rewind, and fork with receipts",
      },
    ],
  },
  {
    heading: "Spend & system",
    blurb: "Cost, health, and advanced configuration.",
    entries: [
      { href: "/workspace/costs", label: "Spend", title: "Cost by agent and task" },
      {
        href: "/workspace/runtime",
        label: "System health",
        title: "Local services and detected tools",
      },
      {
        href: "/workspace/rust-space",
        label: "Build & disk",
        title: "Rust, Cargo, and workspace build storage",
      },
      {
        href: "/workspace/notifications",
        label: "Notify",
        title: "Slack and Discord notifications",
      },
      {
        href: "/workspace/pixels",
        label: "Agent Pixels",
        title: "Pixel operations map for agents and tasks",
      },
      {
        href: "/workspace/browser-lab",
        label: "Browser agent",
        title: "Browser-local agent workspace, checkpoints, and receipts",
      },
      {
        href: "/workspace/dead-star",
        label: "Dead Star",
        title: "Preserved contributors and royalty ledger",
      },
      {
        href: "/workspace/fleet",
        label: "Fleet",
        title: "Opted-in installs reporting health telemetry to this collector",
      },
      {
        href: "/workspace/architecture",
        label: "Blueprint",
        title: "Advanced architecture and configuration",
      },
      {
        href: "/workspace/~architecture",
        label: "Architecture map",
        title: "Isometric map of the Company OS spine, measured from the tree",
      },
      {
        href: "/workspace/map",
        label: "Code map",
        title: "Source lines and recent edits for every file in this checkout",
      },
      { href: "/workspace/settings", label: "Settings", title: "Console preferences" },
    ],
  },
];

const POWER_NAV_ICONS = {
  "/workspace/snapshots": Camera,
  "/workspace/promotion": TrendingUp,
  "/workspace/gepa": Sparkles,
  "/workspace/dynamic-plans": GitBranch,
  "/workspace/settings": Settings,
  "/workspace/rust-space": HardDrive,
} satisfies Record<string, LucideIcon>;

/** Sibling views of one primary destination, shown as a tab strip under the header. */
type FamilyTab = { href: string; label: string };
const WORK_FAMILY_TABS: FamilyTab[] = [
  { href: "/workspace/issues", label: "All tasks" },
  { href: "/workspace/my-work", label: "Your tasks" },
  { href: "/workspace/approvals", label: "Approvals" },
  { href: "/workspace/beads", label: "Ledger" },
];
const PROOF_FAMILY_TABS: FamilyTab[] = [
  { href: "/workspace/quality", label: "Quality" },
  { href: "/workspace/diagnostics", label: "Diagnostics" },
  { href: "/workspace/quality/decision-calibration", label: "Calibration" },
  { href: "/workspace/learn", label: "Lessons" },
  { href: "/workspace/runs", label: "Run receipts" },
  { href: "/workspace/trace", label: "Trace explorer" },
  { href: "/workspace/papercuts", label: "Papercuts" },
];

function familyTabsForPath(pathname: string | null): { name: string; tabs: FamilyTab[] } | null {
  if (!pathname) return null;
  if (WORK_FAMILY_TABS.some((t) => pathname === t.href || pathname.startsWith(t.href + "/"))) {
    return { name: "Work", tabs: WORK_FAMILY_TABS };
  }
  if (PROOF_FAMILY_TABS.some((t) => pathname === t.href || pathname.startsWith(t.href + "/"))) {
    return { name: "Proof", tabs: PROOF_FAMILY_TABS };
  }
  return null;
}

function FamilyTabStrip({ pathname }: { pathname: string | null }) {
  const family = familyTabsForPath(pathname);
  if (!family) return null;
  const activeHref = family.tabs
    .filter((tab) => pathname === tab.href || (pathname ?? "").startsWith(tab.href + "/"))
    .sort((left, right) => right.href.length - left.href.length)[0]?.href;
  return (
    <nav
      aria-label={`${family.name} views`}
      className="flex shrink-0 items-center gap-1 overflow-x-auto border-b border-[color:var(--apple-sidebar-border)] bg-[color:var(--apple-sidebar)] px-3 py-1.5 sm:px-4"
    >
      {family.tabs.map((tab) => {
        const active = tab.href === activeHref;
        return (
          <Link
            key={tab.href}
            href={tab.href}
            aria-current={active ? "page" : undefined}
            className={cn(
              "whitespace-nowrap rounded-full px-3 py-1 font-sans text-[12.5px] transition-colors duration-[130ms]",
              active
                ? "bg-[color:var(--apple-fill-primary)] font-medium text-[color:var(--apple-label)]"
                : "text-[color:var(--apple-secondary-label)] hover:bg-[color:var(--apple-fill-secondary)] hover:text-[color:var(--apple-label)]",
            )}
          >
            {tab.label}
          </Link>
        );
      })}
    </nav>
  );
}

type Crumb = { label: string; href: string | null };

const SIDEBAR_OPEN_KEY = "pc-ws-sidebar-open";
const RIGHT_RAIL_WIDTH_KEY = "pc-ws-right-rail-width";
const NO_COMPANY_SELECT_VALUE = "__none__";
const RIGHT_RAIL_MIN = 320;
const RIGHT_RAIL_MAX = 720;

const AGENT_TAB_LABELS = {
  workspace: "Workspace",
  memory: "Memory",
  instructions: "Skills",
  dashboard: "Overview",
  chat: "Chat",
  configuration: "Overview",
  runs: "Runs",
} satisfies Record<string, string>;

function humanizePackName(name: string): string {
  return name
    .replace(/_/g, " ")
    .split(/\s+/)
    .filter(Boolean)
    .map((w) => w.charAt(0).toUpperCase() + w.slice(1).toLowerCase())
    .join(" ");
}

function breadcrumbsForPath(pathname: string): Crumb[] {
  const root: Crumb = { label: "Workspace", href: "/workspace/dashboard" };
  if (pathname.startsWith("/workspace/start")) return [root, { label: "Start", href: null }];
  if (pathname.startsWith("/workspace/together")) return [root, { label: "Together", href: null }];
  if (pathname.startsWith("/workspace/radar"))
    return [root, { label: "Outcome Radar", href: null }];
  if (pathname.startsWith("/workspace/recovery")) return [root, { label: "Recovery", href: null }];
  if (pathname.startsWith("/workspace/dashboard"))
    return [root, { label: "Dashboard", href: null }];
  if (/^\/workspace\/companies\/[^/]+\/runs\/[^/]+(?:\/|$)/.test(pathname)) {
    return [
      root,
      { label: "Proof", href: "/workspace/quality" },
      { label: "Run receipt", href: null },
    ];
  }
  if (/^\/workspace\/companies\/[^/]+\/agents\/[^/]+(?:\/|$)/.test(pathname)) {
    return [root, { label: "Agents", href: "/workspace/agents" }, { label: "Agent", href: null }];
  }
  if (/^\/workspace\/companies\/[^/]+\/workflows\/[^/]+(?:\/|$)/.test(pathname)) {
    return [
      root,
      { label: "Daemon flows", href: "/workspace/workflows" },
      { label: "Workflow", href: null },
    ];
  }
  if (/^\/workspace\/agents\/[0-9a-fA-F-]{36}\/?$/.test(pathname)) {
    return [root, { label: "Agents", href: "/workspace/agents" }, { label: "Agent", href: null }];
  }
  if (pathname.startsWith("/workspace/agent-work"))
    return [root, { label: "Agent work", href: null }];
  if (pathname.startsWith("/workspace/agents")) return [root, { label: "Agents", href: null }];
  if (pathname.startsWith("/workspace/credentials"))
    return [root, { label: "Connectors", href: null }];
  if (pathname.startsWith("/workspace/extensions"))
    return [root, { label: "Extensions", href: null }];
  if (pathname.startsWith("/workspace/mission-control"))
    return [root, { label: "Admission", href: null }];
  if (pathname.startsWith("/workspace/operate")) return [root, { label: "Operate", href: null }];
  if (pathname.startsWith("/workspace/issues")) return [root, { label: "Work", href: null }];
  if (pathname.startsWith("/workspace/beads"))
    return [root, { label: "Work", href: "/workspace/issues" }, { label: "Ledger", href: null }];
  if (pathname.startsWith("/workspace/scenarios"))
    return [root, { label: "Scenario Lab", href: null }];
  if (pathname.startsWith("/workspace/business-data"))
    return [root, { label: "Business Data", href: null }];
  if (pathname.startsWith("/workspace/workflows"))
    return [root, { label: "Daemon flows", href: null }];
  if (pathname.startsWith("/workspace/browser-lab"))
    return [root, { label: "Browser Agent Lab", href: null }];
  if (pathname.startsWith("/workspace/pixels"))
    return [root, { label: "Agent Pixels", href: null }];
  if (pathname.startsWith("/workspace/squads")) return [root, { label: "Squads", href: null }];
  if (pathname.startsWith("/workspace/approvals"))
    return [root, { label: "Work", href: "/workspace/issues" }, { label: "Approvals", href: null }];
  if (pathname.startsWith("/workspace/learn"))
    return [root, { label: "Proof", href: "/workspace/quality" }, { label: "Lessons", href: null }];
  if (pathname.startsWith("/workspace/quality/decision-calibration")) {
    return [
      root,
      { label: "Proof", href: "/workspace/quality" },
      { label: "Calibration", href: null },
    ];
  }
  if (pathname.startsWith("/workspace/quality")) return [root, { label: "Proof", href: null }];
  if (pathname.startsWith("/workspace/diagnostics"))
    return [
      root,
      { label: "Proof", href: "/workspace/quality" },
      { label: "Diagnostics", href: null },
    ];
  if (pathname.startsWith("/workspace/models")) return [root, { label: "Models", href: null }];
  if (pathname.startsWith("/workspace/costs")) return [root, { label: "Costs", href: null }];
  if (pathname.startsWith("/workspace/graph")) return [root, { label: "Graph", href: null }];
  if (pathname.startsWith("/workspace/fleet")) return [root, { label: "Fleet", href: null }];
  if (pathname.startsWith("/workspace/architecture"))
    return [root, { label: "Lab System", href: null }];
  if (pathname.startsWith("/workspace/intelligence"))
    return [root, { label: "Intelligence", href: null }];
  if (pathname.startsWith("/workspace/marketplace"))
    return [root, { label: "Marketplace", href: null }];
  if (pathname.startsWith("/workspace/playbooks")) return [root, { label: "SOPs", href: null }];
  if (pathname.startsWith("/workspace/my-work"))
    return [
      root,
      { label: "Work", href: "/workspace/issues" },
      { label: "Your tasks", href: null },
    ];
  if (pathname.startsWith("/workspace/files")) return [root, { label: "Files", href: null }];
  if (pathname.startsWith("/workspace/web-clone"))
    return [root, { label: "Website Studio", href: null }];
  if (pathname.startsWith("/workspace/crm")) return [root, { label: "CRM", href: null }];
  if (pathname.startsWith("/workspace/openvid"))
    return [root, { label: "Openvid Studio", href: null }];
  if (pathname.startsWith("/workspace/search")) return [root, { label: "Search", href: null }];
  if (pathname.startsWith("/workspace/voice")) return [root, { label: "Voice", href: null }];
  if (pathname.startsWith("/workspace/review")) return [root, { label: "Review", href: null }];
  if (pathname.startsWith("/workspace/runs"))
    return [
      root,
      { label: "Proof", href: "/workspace/quality" },
      { label: "Run receipts", href: null },
    ];
  if (pathname.startsWith("/workspace/papercuts"))
    return [
      root,
      { label: "Proof", href: "/workspace/quality" },
      { label: "Papercuts", href: null },
    ];
  if (pathname.startsWith("/workspace/routines"))
    return [root, { label: "Daemon runs", href: null }];
  if (pathname.startsWith("/workspace/permissions")) return [root, { label: "Grants", href: null }];
  if (pathname.startsWith("/workspace/governance"))
    return [root, { label: "Governance", href: null }];
  if (pathname.startsWith("/workspace/prompts"))
    return [root, { label: "System prompts", href: null }];
  if (pathname.startsWith("/workspace/world")) return [root, { label: "World", href: null }];
  if (pathname.startsWith("/workspace/sync")) return [root, { label: "Sync", href: null }];
  if (pathname.startsWith("/workspace/notifications"))
    return [root, { label: "Notifications", href: null }];
  if (pathname.startsWith("/workspace/automations"))
    return [root, { label: "One-click tasks", href: null }];
  if (pathname.startsWith("/workspace/hire")) return [root, { label: "Hire", href: null }];
  if (pathname.startsWith("/workspace/runtime"))
    return [root, { label: "System Health", href: null }];
  if (pathname.startsWith("/workspace/rust-space"))
    return [root, { label: "Build & disk", href: null }];
  if (pathname === "/workspace/map" || pathname.startsWith("/workspace/map/"))
    return [root, { label: "Code map", href: null }];
  if (pathname.startsWith("/workspace/trace"))
    return [
      root,
      { label: "Proof", href: "/workspace/quality" },
      { label: "Trace explorer", href: null },
    ];
  if (pathname.startsWith("/workspace/dead-star"))
    return [root, { label: "Dead Star", href: null }];
  return [root];
}

function BreadcrumbTrail({ crumbs }: { crumbs: Crumb[] }) {
  return (
    <BreadcrumbList className="flex-nowrap font-sans text-[13px] text-[color:var(--apple-tertiary-label)]">
      {crumbs.map((c, i) => (
        <span key={`${c.label}-${i}`} className="contents">
          {i > 0 ? <BreadcrumbSeparator /> : null}
          <BreadcrumbItem>
            {c.href ? (
              <BreadcrumbLink asChild>
                <Link
                  href={c.href}
                  className="transition-colors duration-[130ms] hover:text-[color:var(--apple-label)]"
                  style={{ color: "var(--apple-tertiary-label)" }}
                >
                  {c.label}
                </Link>
              </BreadcrumbLink>
            ) : (
              <BreadcrumbPage className="font-medium text-[color:var(--apple-label)]">
                {c.label}
              </BreadcrumbPage>
            )}
          </BreadcrumbItem>
        </span>
      ))}
    </BreadcrumbList>
  );
}

/**
 * Syncs `?tab=` into parent state after mount. Kept in a nested Suspense so the shell never
 * SSR/hydrates different breadcrumb text than the first client paint (useSearchParams alone
 * can diverge from the Suspense fallback and trigger hydration warnings).
 */
function AgentTabLabelSync({ setTabLabel }: { setTabLabel: Dispatch<SetStateAction<string>> }) {
  const searchParams = useSearchParams();
  useEffect(() => {
    const tab = searchParams.get("tab") ?? "workspace";
    setTabLabel(readKnownValue(AGENT_TAB_LABELS, tab) ?? AGENT_TAB_LABELS.workspace);
  }, [searchParams, setTabLabel]);
  return null;
}

function AgentDetailBreadcrumbs() {
  const pathname = usePathname() ?? "";
  const { propertiesSelection } = useWorkspace();
  /** Stable first paint: matches server and avoids hydration mismatch; AgentTabLabelSync updates from the URL. */
  const [tabLabel, setTabLabel] = useState("Workspace");

  const crumbs = useMemo((): Crumb[] => {
    const root: Crumb = { label: "Workspace", href: "/workspace/dashboard" };
    const agentMatch =
      pathname.match(/^\/workspace\/companies\/[^/]+\/agents\/([0-9a-fA-F-]{36})\/?$/i) ??
      pathname.match(/^\/workspace\/agents\/([0-9a-fA-F-]{36})\/?$/i);
    if (!agentMatch) {
      return breadcrumbsForPath(pathname);
    }
    const id = agentMatch[1];
    const rawName =
      propertiesSelection?.kind === "agent" && propertiesSelection.id === id
        ? (propertiesSelection.name ?? "")
        : "";
    const displayName = rawName ? humanizePackName(rawName) : "Agent";
    return [
      root,
      { label: "Agents", href: "/workspace/agents" },
      { label: displayName, href: null },
      { label: tabLabel, href: null },
    ];
  }, [pathname, propertiesSelection, tabLabel]);

  return (
    <div className="flex min-w-0 flex-1 items-center">
      <Suspense fallback={null}>
        <AgentTabLabelSync setTabLabel={setTabLabel} />
      </Suspense>
      <Breadcrumb className="min-w-0 flex-1">
        <BreadcrumbTrail crumbs={crumbs} />
      </Breadcrumb>
    </div>
  );
}

export function ConsoleAppShell({ children }: { children: React.ReactNode }) {
  const pathname = usePathname();
  const {
    companyId,
    setCompanyId,
    companySession,
    companySelectionPending,
    companySelectionError,
    requestCompanyAccess,
    acceptCompanyInvitation,
    companies,
    companiesLoading,
    healthLabel,
    healthRecoveryCommand,
    propertiesSelection,
  } = useWorkspace();
  const { isFeatureVisible } = usePowerMode();
  const [mounted, setMounted] = useState(false);

  const visiblePowerNav = useMemo(
    () =>
      POWER_MODE_NAV.filter((item) => isFeatureVisible(item.feature)).map((item) => ({
        href: item.href,
        label: item.label,
        icon: readKnownValue(POWER_NAV_ICONS, item.href) ?? Zap,
        title: item.title,
      })),
    [isFeatureVisible],
  );
  const hydratedPowerNav = useMemo(
    () => (mounted ? visiblePowerNav : []),
    [mounted, visiblePowerNav],
  );

  /** Keep Select controlled for component lifetime using a stable sentinel. */
  const companySelectValue = useMemo(
    () =>
      companyId && companies.some((c) => c.id === companyId) ? companyId : NO_COMPANY_SELECT_VALUE,
    [companyId, companies],
  );

  const [cmdOpen, setCmdOpen] = useState(false);
  const [propsOpen, setPropsOpen] = useState(true);
  const [sidebarOpen, setSidebarOpen] = useState(true);
  const [rightRailWidth, setRightRailWidth] = useState(352);
  const [rightRailResizing, setRightRailResizing] = useState(false);
  const [moreNavOpen, setMoreNavOpen] = useState(false);
  const [companyAccessOpen, setCompanyAccessOpen] = useState(false);
  const [companyAccessMode, setCompanyAccessMode] = useState<"request" | "invitation">("request");
  const [companyLocator, setCompanyLocator] = useState("");
  const [invitationCode, setInvitationCode] = useState("");
  const [companyAccessConfirmation, setCompanyAccessConfirmation] = useState<string | null>(null);
  const [companyAccessActionError, setCompanyAccessActionError] = useState<string | null>(null);
  const [pendingAccessRequests, setPendingAccessRequests] = useState<PendingCompanyAccessRequest[]>(
    [],
  );
  const [pendingAccessRequestId, setPendingAccessRequestId] = useState<string | null>(null);
  const rightRailResizingRef = useRef(false);
  const hasRailContext = Boolean(propertiesSelection);
  const canToggleRightRail = mounted && hasRailContext;
  const showRightRail = propsOpen && hasRailContext;

  useEffect(() => {
    const openHandoff = () => setPropsOpen(true);
    window.addEventListener(AGENT_SESSION_HANDOFF_EVENT, openHandoff);
    return () => window.removeEventListener(AGENT_SESSION_HANDOFF_EVENT, openHandoff);
  }, []);

  useEffect(() => {
    if (
      !companyAccessOpen ||
      !companyId ||
      !companySession?.role ||
      !["owner", "admin"].includes(companySession.role.toLowerCase())
    ) {
      setPendingAccessRequests([]);
      return;
    }
    let cancelled = false;
    setCompanyAccessActionError(null);
    void fetch(`/api/company/companies/${companyId}/human-access/requests`, {
      cache: "no-store",
      credentials: "include",
    })
      .then(async (response) => {
        const raw = await response.json().catch(() => null);
        const body = isRecordValue(raw) ? raw : {};
        if (!response.ok)
          throw new Error(
            isStringValue(body.error) ? body.error : "Pending access requests are unavailable",
          );
        const rows: unknown[] = Array.isArray(body.requests) ? body.requests : [];
        return rows.flatMap((value): PendingCompanyAccessRequest[] => {
          if (
            !isRecordValue(value) ||
            !isStringValue(value.id) ||
            !isStringValue(value.displayName)
          )
            return [];
          return [
            {
              id: value.id,
              displayName: value.displayName,
              deviceName: isStringValue(value.deviceName) ? value.deviceName : "This device",
              requestedRole: isStringValue(value.requestedRole) ? value.requestedRole : "member",
              note: isStringValue(value.note) ? value.note : null,
            },
          ];
        });
      })
      .then((requests) => {
        if (!cancelled) setPendingAccessRequests(requests);
      })
      .catch((error) => {
        if (!cancelled)
          setCompanyAccessActionError(error instanceof Error ? error.message : String(error));
      });
    return () => {
      cancelled = true;
    };
  }, [companyAccessOpen, companyId, companySession?.role]);
  useEffect(() => {
    try {
      const v = window.localStorage.getItem(SIDEBAR_OPEN_KEY);
      if (v === "0") setSidebarOpen(false);
    } catch {
      /* ignore */
    }
  }, []);

  useEffect(() => {
    try {
      window.localStorage.setItem(SIDEBAR_OPEN_KEY, sidebarOpen ? "1" : "0");
    } catch {
      /* ignore */
    }
  }, [sidebarOpen]);

  useEffect(() => {
    setMounted(true);
  }, []);

  useEffect(() => {
    try {
      const raw = window.localStorage.getItem(RIGHT_RAIL_WIDTH_KEY);
      const parsed = raw ? Number.parseInt(raw, 10) : NaN;
      if (Number.isFinite(parsed)) {
        setRightRailWidth(Math.min(RIGHT_RAIL_MAX, Math.max(RIGHT_RAIL_MIN, parsed)));
      }
    } catch {
      /* ignore */
    }
  }, []);

  useEffect(() => {
    try {
      window.localStorage.setItem(RIGHT_RAIL_WIDTH_KEY, String(Math.round(rightRailWidth)));
    } catch {
      /* ignore */
    }
  }, [rightRailWidth]);

  useEffect(() => {
    rightRailResizingRef.current = rightRailResizing;
  }, [rightRailResizing]);

  useEffect(() => {
    if (!mounted) return;
    const onMove = (e: PointerEvent) => {
      if (!rightRailResizingRef.current) return;
      const next = window.innerWidth - e.clientX;
      setRightRailWidth(Math.min(RIGHT_RAIL_MAX, Math.max(RIGHT_RAIL_MIN, next)));
    };
    const onUp = () => setRightRailResizing(false);
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    return () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
    };
  }, [mounted]);

  useEffect(() => {
    const down = (e: KeyboardEvent) => {
      if (e.key === "k" && (e.metaKey || e.ctrlKey)) {
        e.preventDefault();
        setCmdOpen((o) => !o);
      }
    };
    window.addEventListener("keydown", down);
    return () => window.removeEventListener("keydown", down);
  }, []);

  useEffect(() => {
    if (propertiesSelection) setPropsOpen(true);
  }, [propertiesSelection]);

  const defaultCrumbs = breadcrumbsForPath(pathname ?? "");
  const onAgentDetail = /^\/workspace\/agents\/[0-9a-fA-F-]{36}\/?$/i.test(pathname ?? "");

  const moreSectionHasActiveRoute = useMemo(() => {
    const primaryRouteActive = WORKSPACE_NAV_PRIMARY.some((item) =>
      workspaceNavActive(pathname, item.href),
    );
    return (
      WORKSPACE_SURFACE_DIRECTORY.some((section) =>
        section.entries.some(
          (entry) => !primaryRouteActive && workspaceNavActive(pathname, entry.href),
        ),
      ) || hydratedPowerNav.some((item) => workspaceNavActive(pathname, item.href))
    );
  }, [pathname, hydratedPowerNav]);

  return (
    <div
      className="cf-os-shell flex h-[100dvh] max-h-[100dvh] min-h-0 w-full flex-row overflow-hidden bg-background text-foreground"
      data-cf-os-shell=""
      suppressHydrationWarning
    >
      {sidebarOpen ? (
        <aside
          className="fixed inset-y-0 left-0 z-40 flex h-[100dvh] min-h-0 w-[min(20rem,calc(100vw-3rem))] shrink-0 flex-col overflow-hidden border-r border-[color:var(--apple-sidebar-border)] bg-[color:var(--apple-sidebar)] shadow-2xl md:relative md:inset-auto md:z-auto md:h-full md:w-[16.25rem] md:shadow-none"
          data-cf-os-sidebar=""
        >
          <div className="flex h-14 shrink-0 items-center border-b border-[color:var(--apple-sidebar-border)] px-3">
            <div className="flex min-w-0 flex-1 items-center gap-1">
              <Link
                href="/workspace/dashboard"
                className="flex min-w-0 flex-1 items-center gap-2 outline-none focus-visible:ring-2 focus-visible:ring-[color:var(--ring)]/25"
              >
                <Hexagon className="size-5 shrink-0 text-primary" strokeWidth={2} aria-hidden />
                <span className="min-w-0">
                  <span className="pc-sidebar-brand block truncate">HSM Company OS</span>
                  <span className="pc-sidebar-eyebrow">{OPERATOR_ETHOS.sidebarEyebrow}</span>
                </span>
              </Link>
              <Button
                type="button"
                variant="ghost"
                size="icon-xs"
                className="shrink-0 border border-transparent text-[color:var(--apple-tertiary-label)] hover:bg-[color:var(--apple-fill-secondary)] hover:text-[color:var(--apple-label)]"
                title="Search workspace (⌘K)"
                aria-label="Search workspace"
                onClick={() => setCmdOpen(true)}
              >
                <Search className="size-3.5" strokeWidth={1.5} aria-hidden />
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="icon-xs"
                className="shrink-0 border border-transparent text-[color:var(--apple-tertiary-label)] hover:bg-[color:var(--apple-fill-secondary)] hover:text-[color:var(--apple-label)]"
                title="Collapse workspace navigation"
                onClick={() => setSidebarOpen(false)}
              >
                <PanelLeftClose className="size-4" strokeWidth={1.5} aria-hidden />
                <span className="sr-only">Collapse workspace navigation</span>
              </Button>
            </div>
          </div>
          <nav
            className="flex min-h-0 flex-1 flex-col gap-0.5 overflow-y-auto overscroll-contain p-2"
            aria-label="Workspace"
          >
            {WORKSPACE_NAV_PRIMARY.map(({ href, label, icon: Icon, title }) => {
              const active = workspaceNavActive(pathname, href);
              return (
                <Link
                  key={href}
                  href={href}
                  title={title}
                  className={cn(
                    "nd-ws-nav-link",
                    active ? "nd-ws-nav-link--active" : "nd-ws-nav-link--idle",
                  )}
                >
                  <Icon
                    className={cn(
                      "nd-ws-nav-icon size-4 shrink-0",
                      active ? "opacity-100" : "opacity-60",
                    )}
                    strokeWidth={1.5}
                    aria-hidden
                  />
                  {label}
                </Link>
              );
            })}
            {WORKSPACE_SURFACE_DIRECTORY.length > 0 || hydratedPowerNav.length > 0 ? (
              <details
                className="mt-0.5 rounded-xl overflow-hidden"
                onToggle={(e) => {
                  const details = e.currentTarget;
                  setMoreNavOpen(details instanceof HTMLDetailsElement && details.open);
                }}
              >
                <summary
                  aria-controls="workspace-tools-nav"
                  aria-expanded={moreNavOpen}
                  className={cn(
                    "flex cursor-pointer list-none items-center gap-2.5 rounded-lg px-2.5 py-2 font-sans text-[13.5px] font-medium [&::-webkit-details-marker]:hidden",
                    "transition-colors duration-[130ms]",
                    moreSectionHasActiveRoute
                      ? "text-[color:var(--apple-label)] hover:bg-[color:var(--apple-fill-secondary)]"
                      : "text-[color:var(--apple-secondary-label)] hover:bg-[color:var(--apple-fill-secondary)] hover:text-[color:var(--apple-label)]",
                  )}
                >
                  <span className="flex min-w-0 flex-1 items-center gap-2 text-left">
                    All workspace areas
                    {moreSectionHasActiveRoute ? (
                      <span
                        className="size-1.5 shrink-0 rounded-full bg-primary"
                        title="Current page is in this section"
                      />
                    ) : null}
                  </span>
                  <ChevronDown
                    className={cn(
                      "size-3.5 shrink-0 opacity-50 transition-transform duration-200",
                      moreNavOpen && "rotate-180",
                    )}
                    aria-hidden
                  />
                </summary>
                <div id="workspace-tools-nav" className="space-y-0.5 pb-1 pl-1 pt-0.5">
                  {WORKSPACE_SURFACE_DIRECTORY.map((section) => (
                    <section key={section.heading} className="space-y-0.5">
                      <p className="px-2.5 pb-0.5 pt-2 font-mono text-[9px] uppercase tracking-wide text-[color:var(--apple-tertiary-label)]">
                        {section.heading}
                      </p>
                      {section.entries.map(({ href, label, title }) => {
                        const active = workspaceNavActive(pathname, href);
                        return (
                          <Link
                            key={href}
                            href={href}
                            title={title}
                            className={cn(
                              "nd-ws-nav-link text-[12.5px]",
                              active ? "nd-ws-nav-link--active" : "nd-ws-nav-link--idle",
                            )}
                          >
                            {label}
                          </Link>
                        );
                      })}
                    </section>
                  ))}
                  {hydratedPowerNav.length > 0 ? (
                    <>
                      <p className="px-2.5 pb-0.5 pt-2 font-mono text-[9px] uppercase tracking-wide text-amber-500/80">
                        Lab
                      </p>
                      {hydratedPowerNav.map(({ href, label, icon: Icon, title }) => {
                        const active = workspaceNavActive(pathname, href);
                        return (
                          <Link
                            key={href}
                            href={href}
                            title={title}
                            className={cn(
                              "nd-ws-nav-link text-[12.5px]",
                              active ? "nd-ws-nav-link--active" : "nd-ws-nav-link--idle",
                            )}
                          >
                            <Icon
                              className={cn(
                                "size-3.5 shrink-0",
                                active ? "opacity-100" : "opacity-55",
                              )}
                              strokeWidth={1.5}
                              aria-hidden
                            />
                            {label}
                          </Link>
                        );
                      })}
                    </>
                  ) : null}
                </div>
              </details>
            ) : null}
            <div className="mt-1 border-t border-[color:var(--apple-sidebar-border)] pt-2">
              <WorkspaceProjectsNav />
            </div>
          </nav>
          <div
            className="shrink-0 border-t border-[color:var(--apple-sidebar-border)] p-2"
            title={OPERATOR_ETHOS.stackSectionHint}
          >
            <Link
              href="/workspace/runtime"
              className="flex items-center gap-2 rounded-lg px-2 py-1.5 font-sans text-[12px] text-[color:var(--apple-secondary-label)] hover:bg-[color:var(--apple-fill-secondary)] hover:text-[color:var(--apple-label)]"
              title={healthLabel ?? "System health"}
            >
              <span
                className={`size-1.5 rounded-full ${mounted && healthLabel ? "bg-amber-500" : "bg-emerald-500"}`}
                aria-hidden
              />
              <span>System</span>
            </Link>
            <Link
              href="/classic"
              className="flex items-center gap-2 rounded-lg px-2 py-1.5 font-sans text-[12px] text-[color:var(--apple-tertiary-label)] hover:bg-[color:var(--apple-fill-secondary)] hover:text-[color:var(--apple-label)]"
            >
              <span
                className="size-1.5 rounded-full bg-[color:var(--apple-separator)]"
                aria-hidden
              />
              <span>Legacy console</span>
            </Link>
            {healthRecoveryCommand ? (
              <details className="group mt-1 border-t border-[color:var(--apple-sidebar-border)] pt-1">
                <summary className="cursor-pointer list-none rounded-md px-2 py-1 font-sans text-[10px] text-[color:var(--apple-tertiary-label)] hover:bg-[color:var(--apple-fill-secondary)] [&::-webkit-details-marker]:hidden">
                  Recovery command
                </summary>
                <code className="mt-1 block break-words px-2 pb-1 font-mono text-[9px] leading-snug text-[color:var(--apple-secondary-label)]">
                  {healthRecoveryCommand}
                </code>
              </details>
            ) : null}
          </div>
        </aside>
      ) : (
        <aside
          className="flex h-full min-h-0 w-14 shrink-0 flex-col items-center overflow-hidden border-r border-[color:var(--apple-sidebar-border)] bg-[color:var(--apple-sidebar)] py-2"
          data-cf-os-sidebar=""
          aria-label="Workspace navigation collapsed"
        >
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            className="border border-transparent text-[color:var(--apple-tertiary-label)] hover:bg-[color:var(--apple-fill-secondary)] hover:text-[color:var(--apple-label)]"
            title="Expand workspace navigation"
            onClick={() => setSidebarOpen(true)}
          >
            <PanelLeftOpen className="size-4" strokeWidth={1.5} aria-hidden />
            <span className="sr-only">Expand workspace navigation</span>
          </Button>
          {WORKSPACE_NAV_PRIMARY.map(({ href, label, icon: Icon, title }, i) => {
            const active = workspaceNavActive(pathname, href);
            return (
              <Link
                key={href}
                href={href}
                title={title}
                aria-current={active ? "page" : undefined}
                className={cn(
                  i === 0 ? "mt-3" : "mt-1",
                  "nd-ws-nav-link flex size-9 items-center justify-center rounded-xl outline-none focus-visible:ring-2 focus-visible:ring-[color:var(--ring)]/25 transition-colors duration-[130ms]",
                  active ? "nd-ws-nav-link--active" : "nd-ws-nav-link--idle",
                )}
              >
                <Icon
                  className={cn(
                    "nd-ws-nav-icon size-5 shrink-0",
                    active ? "opacity-100" : "opacity-60",
                  )}
                  strokeWidth={1.5}
                  aria-hidden
                />
                <span className="sr-only">{label}</span>
              </Link>
            );
          })}
        </aside>
      )}

      <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
        <header
          className="flex h-14 min-w-0 shrink-0 items-center gap-1.5 overflow-hidden border-b border-[color:var(--apple-sidebar-border)] bg-background px-2 sm:gap-2.5 sm:px-4"
          data-cf-os-topbar=""
        >
          {!sidebarOpen ? (
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              className="shrink-0 border border-transparent text-[color:var(--apple-tertiary-label)] hover:bg-[color:var(--apple-fill-secondary)] hover:text-[color:var(--apple-label)] sm:inline-flex"
              title="Show workspace navigation"
              onClick={() => setSidebarOpen(true)}
            >
              <PanelLeftOpen className="size-4" strokeWidth={1.5} aria-hidden />
              <span className="sr-only">Show workspace navigation</span>
            </Button>
          ) : null}
          {onAgentDetail ? (
            <AgentDetailBreadcrumbs />
          ) : (
            <Breadcrumb className="min-w-0 flex-1">
              <BreadcrumbTrail crumbs={defaultCrumbs} />
            </Breadcrumb>
          )}

          <RuntimeControl />

          <div className="flex min-w-0 max-w-[18rem] flex-1 items-center gap-2 sm:flex-none">
            <label htmlFor="workspace-company-select" className="sr-only">
              Company
            </label>
            <select
              id="workspace-company-select"
              title={OPERATOR_ETHOS.companySelectTitle}
              value={companySelectValue}
              onChange={(e) => {
                const v = e.target.value;
                setCompanyId(v === NO_COMPANY_SELECT_VALUE ? null : v);
              }}
              disabled={companiesLoading || companySelectionPending || companies.length === 0}
              className="h-8 w-full rounded-lg border border-[color:var(--apple-separator)] bg-[color:var(--apple-surface-3)] px-3 font-sans text-[13px] text-[color:var(--apple-label)] outline-none focus-visible:ring-2 focus-visible:ring-[color:var(--ring)]/25 disabled:cursor-not-allowed disabled:opacity-40"
            >
              <option value={NO_COMPANY_SELECT_VALUE}>
                {companiesLoading ? "Loading…" : "Company…"}
              </option>
              {companies.map((c) => (
                <option key={c.id} value={c.id}>
                  {c.display_name}
                </option>
              ))}
            </select>
            {companySession ? (
              <span
                className="hidden shrink-0 items-center gap-1 rounded-full border border-emerald-500/25 bg-emerald-500/10 px-2 py-1 text-[10px] font-medium text-emerald-700 xl:inline-flex dark:text-emerald-300"
                title={`Verified Company OS session · ${companySession.principal}${companySession.role ? ` · ${companySession.role}` : ""}`}
              >
                <span className="size-1.5 rounded-full bg-emerald-500" aria-hidden />
                Verified
              </span>
            ) : null}
            {companySelectionError ? (
              <span
                className="hidden shrink-0 rounded-full border border-amber-500/30 bg-amber-500/10 px-2 py-1 text-[10px] font-medium text-amber-700 xl:inline-flex dark:text-amber-300"
                title={companySelectionError}
              >
                Not authorized
              </span>
            ) : null}
            <Button
              type="button"
              size="sm"
              variant="ghost"
              className="h-8 shrink-0 px-2 text-[12px]"
              aria-expanded={companyAccessOpen}
              onClick={() => {
                setCompanyAccessOpen((open) => !open);
                setCompanyAccessConfirmation(null);
              }}
            >
              Company access
            </Button>
          </div>

          {canToggleRightRail ? (
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              className="inline-flex border border-transparent text-[color:var(--apple-tertiary-label)] hover:bg-[color:var(--apple-fill-secondary)] hover:text-[color:var(--apple-label)]"
              title={propsOpen ? "Hide agents rail" : "Show agents rail"}
              onClick={() => setPropsOpen((o) => !o)}
            >
              {propsOpen ? (
                <PanelRightClose className="size-4" aria-hidden />
              ) : (
                <PanelRight className="size-4" aria-hidden />
              )}
              <span className="sr-only">{propsOpen ? "Hide agents rail" : "Show agents rail"}</span>
            </Button>
          ) : null}
          {showRightRail && mounted ? (
            <>
              <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                className="hidden border border-transparent text-[color:var(--apple-tertiary-label)] hover:bg-[color:var(--apple-fill-secondary)] hover:text-[color:var(--apple-label)] lg:inline-flex"
                title="Narrow right rail"
                onClick={() => setRightRailWidth((w) => Math.max(RIGHT_RAIL_MIN, w - 48))}
              >
                <span className="font-sans text-[13px] font-medium">−</span>
                <span className="sr-only">Narrow right rail</span>
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                className="hidden border border-transparent text-[color:var(--apple-tertiary-label)] hover:bg-[color:var(--apple-fill-secondary)] hover:text-[color:var(--apple-label)] lg:inline-flex"
                title="Widen right rail"
                onClick={() => setRightRailWidth((w) => Math.min(RIGHT_RAIL_MAX, w + 48))}
              >
                <span className="font-sans text-[13px] font-medium">+</span>
                <span className="sr-only">Widen right rail</span>
              </Button>
            </>
          ) : null}
        </header>

        {companyAccessOpen ? (
          <section
            className="shrink-0 border-b border-[color:var(--apple-separator)] bg-[color:var(--apple-surface-2)] px-3 py-3 text-[12px] sm:px-4"
            aria-label="Company access"
          >
            <div className="mx-auto flex max-w-4xl flex-col gap-3 sm:flex-row sm:items-end">
              <div className="min-w-0 flex-1">
                <p className="font-medium text-foreground">Join another company</p>
                <p className="mt-0.5 text-muted-foreground">
                  Ask its owner for access, or use an invitation they sent you. Approval happens
                  securely on this device.
                </p>
                <div className="mt-2 flex gap-1" role="tablist" aria-label="Company access method">
                  <Button
                    type="button"
                    size="sm"
                    variant={companyAccessMode === "request" ? "secondary" : "ghost"}
                    className="h-7"
                    onClick={() => {
                      setCompanyAccessMode("request");
                      setCompanyAccessConfirmation(null);
                    }}
                  >
                    Request access
                  </Button>
                  <Button
                    type="button"
                    size="sm"
                    variant={companyAccessMode === "invitation" ? "secondary" : "ghost"}
                    className="h-7"
                    onClick={() => {
                      setCompanyAccessMode("invitation");
                      setCompanyAccessConfirmation(null);
                    }}
                  >
                    Accept invitation
                  </Button>
                </div>
              </div>

              {companyAccessMode === "request" ? (
                <form
                  className="flex min-w-0 flex-1 gap-2"
                  onSubmit={(event) => {
                    event.preventDefault();
                    setCompanyAccessConfirmation(null);
                    void requestCompanyAccess(companyLocator).then((submitted) => {
                      if (!submitted) return;
                      setCompanyLocator("");
                      setCompanyAccessConfirmation("Request pending owner approval.");
                    });
                  }}
                >
                  <label htmlFor="company-access-locator" className="sr-only">
                    Company ID or address
                  </label>
                  <input
                    id="company-access-locator"
                    value={companyLocator}
                    onChange={(event) => setCompanyLocator(event.target.value)}
                    placeholder="Company ID or address"
                    autoComplete="organization"
                    className="h-8 min-w-0 flex-1 rounded-lg border border-input bg-background px-3 text-[12px] text-foreground outline-none focus-visible:ring-2 focus-visible:ring-ring/25"
                  />
                  <Button
                    type="submit"
                    size="sm"
                    className="h-8"
                    disabled={companySelectionPending || !companyLocator.trim()}
                  >
                    {companySelectionPending ? "Sending…" : "Request access"}
                  </Button>
                </form>
              ) : (
                <form
                  className="flex min-w-0 flex-1 gap-2"
                  onSubmit={(event) => {
                    event.preventDefault();
                    setCompanyAccessConfirmation(null);
                    void acceptCompanyInvitation(invitationCode).then((accepted) => {
                      if (!accepted) return;
                      setInvitationCode("");
                      setCompanyAccessConfirmation("Invitation accepted. Updating your companies…");
                    });
                  }}
                >
                  <label htmlFor="company-invitation-code" className="sr-only">
                    Invitation link or code
                  </label>
                  <input
                    id="company-invitation-code"
                    value={invitationCode}
                    onChange={(event) => setInvitationCode(event.target.value)}
                    placeholder="Invitation link or code"
                    autoComplete="off"
                    className="h-8 min-w-0 flex-1 rounded-lg border border-input bg-background px-3 text-[12px] text-foreground outline-none focus-visible:ring-2 focus-visible:ring-ring/25"
                  />
                  <Button
                    type="submit"
                    size="sm"
                    className="h-8"
                    disabled={companySelectionPending || !invitationCode.trim()}
                  >
                    {companySelectionPending ? "Checking…" : "Accept invitation"}
                  </Button>
                </form>
              )}
            </div>
            {companyAccessConfirmation || companySelectionError ? (
              <p
                className={cn(
                  "mx-auto mt-2 max-w-4xl text-[11px]",
                  companySelectionError
                    ? "text-destructive"
                    : "text-emerald-700 dark:text-emerald-300",
                )}
                role="status"
              >
                {companySelectionError ?? companyAccessConfirmation}
              </p>
            ) : null}
            {pendingAccessRequests.length > 0 ? (
              <div className="mx-auto mt-3 max-w-4xl border-t border-[color:var(--apple-separator)] pt-3">
                <p className="font-medium text-foreground">Pending access requests</p>
                <div className="mt-2 grid gap-2">
                  {pendingAccessRequests.map((request) => (
                    <div
                      key={request.id}
                      className="flex flex-col gap-2 rounded-lg border border-[color:var(--apple-separator)] bg-background px-3 py-2 sm:flex-row sm:items-center"
                    >
                      <div className="min-w-0 flex-1">
                        <p className="font-medium text-foreground">{request.displayName}</p>
                        <p className="text-[11px] text-muted-foreground">
                          {request.deviceName} · {request.requestedRole}
                          {request.note ? ` · ${request.note}` : ""}
                        </p>
                      </div>
                      <Button
                        type="button"
                        size="sm"
                        className="h-8"
                        disabled={pendingAccessRequestId === request.id}
                        onClick={() => {
                          if (!companyId) return;
                          setPendingAccessRequestId(request.id);
                          setCompanyAccessActionError(null);
                          setCompanyAccessConfirmation(null);
                          void fetch(
                            `/api/company/companies/${companyId}/human-access/requests/${request.id}/decision`,
                            {
                              method: "POST",
                              credentials: "include",
                              headers: { "Content-Type": "application/json" },
                              body: JSON.stringify({ decision: "approve" }),
                            },
                          )
                            .then(async (response) => {
                              const raw = await response.json().catch(() => null);
                              const body = isRecordValue(raw) ? raw : {};
                              if (!response.ok) {
                                throw new Error(
                                  isStringValue(body.error)
                                    ? body.error
                                    : "This access request could not be approved",
                                );
                              }
                              setPendingAccessRequests((requests) =>
                                requests.filter((candidate) => candidate.id !== request.id),
                              );
                              setCompanyAccessConfirmation(
                                `${request.displayName} can now use this company on ${request.deviceName}.`,
                              );
                            })
                            .catch((error) => {
                              setCompanyAccessActionError(
                                error instanceof Error ? error.message : String(error),
                              );
                            })
                            .finally(() => setPendingAccessRequestId(null));
                        }}
                      >
                        {pendingAccessRequestId === request.id ? "Approving…" : "Approve"}
                      </Button>
                    </div>
                  ))}
                </div>
              </div>
            ) : null}
            {companyAccessActionError ? (
              <p className="mx-auto mt-2 max-w-4xl text-[11px] text-destructive" role="alert">
                {companyAccessActionError}
              </p>
            ) : null}
          </section>
        ) : null}

        <FamilyTabStrip pathname={pathname} />

        <div className="flex min-h-0 min-w-0 flex-1 overflow-hidden">
          <main
            className="pc-workspace-canvas nd-ws-main min-h-0 flex-1 overflow-y-auto overscroll-contain p-4 md:p-6 md:pl-8 md:pr-8"
            data-cf-os-canvas=""
          >
            {children}
          </main>

          {showRightRail ? (
            <>
              <button
                type="button"
                className="fixed inset-0 z-30 bg-black/30 lg:hidden"
                aria-label="Close agent chat rail"
                onClick={() => setPropsOpen(false)}
              />
              <div
                role="separator"
                aria-orientation="vertical"
                aria-label="Resize agent chat rail"
                className={cn(
                  "relative hidden w-[3px] shrink-0 cursor-col-resize transition-colors duration-150 lg:block",
                  rightRailResizing
                    ? "bg-[color:var(--apple-separator)]"
                    : "bg-[color:var(--apple-sidebar-border)] hover:bg-[color:var(--apple-separator)]",
                )}
                onPointerDown={(e) => {
                  e.preventDefault();
                  setRightRailResizing(true);
                }}
              />
              <aside
                data-cf-os-right-rail=""
                className={
                  mounted
                    ? "fixed inset-y-0 right-0 z-40 flex min-h-0 shrink-0 flex-col overflow-hidden border-l border-[color:var(--apple-sidebar-border)] bg-[color:var(--apple-sidebar)] lg:relative lg:inset-auto lg:z-auto lg:h-full"
                    : "fixed inset-y-0 right-0 z-40 flex min-h-0 w-[22rem] shrink-0 flex-col overflow-hidden border-l border-[color:var(--apple-sidebar-border)] bg-[color:var(--apple-sidebar)] lg:relative lg:inset-auto lg:z-auto lg:h-full"
                }
                style={mounted ? { width: `min(100vw, ${rightRailWidth}px)` } : undefined}
              >
                <WorkspaceRightRail />
              </aside>
            </>
          ) : null}
        </div>
      </div>

      <CompanySearchCommand open={cmdOpen} onOpenChange={setCmdOpen} />
    </div>
  );
}
