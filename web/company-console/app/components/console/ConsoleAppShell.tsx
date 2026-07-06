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
  Activity,
  BarChart3,
  BookOpen,
  Bot,
  BrainCircuit,
  ClipboardCheck,
  ChevronDown,
  CircleDollarSign,
  ClipboardList,
  Command as CommandIcon,
  Cpu,
  Database,
  Files,
  FolderKanban,
  GitBranch,
  LayoutDashboard,
  Layers,
  Mic,
  Network,
  Settings,
  Sparkles,
  Star,
  TrendingUp,
  Camera,
  PanelLeftClose,
  PanelLeftOpen,
  PanelRight,
  PanelRightClose,
  PlugZap,
  Rocket,
  ShieldCheck,
  Store,
  Users,
  Zap,
  type LucideIcon,
} from "lucide-react";
import {
  Breadcrumb,
  BreadcrumbItem,
  BreadcrumbLink,
  BreadcrumbList,
  BreadcrumbPage,
  BreadcrumbSeparator,
} from "@/app/components/ui/breadcrumb";
import { Button } from "@/app/components/ui/button";
import { Separator } from "@/app/components/ui/separator";
import { OPERATOR_ETHOS } from "@/app/lib/operator-ethos-copy";
import { cn } from "@/app/lib/utils";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { CompanySearchCommand } from "@/app/components/console/CompanySearchCommand";
import { WorkspaceRightRail } from "@/app/components/console/WorkspaceRightRail";
import { WorkspaceProjectsNav } from "@/app/components/console/WorkspaceProjectsNav";
import { WorkspaceHubLinks } from "@/app/components/workspace/WorkspaceHubLinks";
import { ExecutionProfileControl } from "@/app/components/console/ExecutionProfileControl";
import { PowerModeBanner, PowerModeControl } from "@/app/components/console/PowerModeControl";
import { usePowerMode } from "@/app/context/PowerModeContext";
import { POWER_MODE_NAV } from "@/app/lib/power-mode";

type NavItem = { href: string; label: string; icon: LucideIcon; title: string };

/** Short primary list — everyday surfaces only (Apple-style shallow nav). */
const WORKSPACE_NAV_PRIMARY: NavItem[] = [
  { href: "/workspace/start", label: "Start", icon: Rocket, title: "First-run setup and proof demo" },
  { href: "/workspace/dashboard", label: "Dashboard", icon: LayoutDashboard, title: "Overview: agents, tasks, spend" },
  { href: "/workspace/issues", label: "Tasks", icon: FolderKanban, title: "All work — create, track, filter" },
  { href: "/workspace/beads", label: "Beads", icon: GitBranch, title: "Beads task ledger and robot triage" },
  { href: "/workspace/scenarios", label: "Scenarios", icon: BarChart3, title: "Forecasts and decision rehearsal" },
  { href: "/workspace/business-data", label: "Data", icon: Database, title: "Business entities, definitions, quality, and analytics" },
  { href: "/workspace/approvals", label: "Inbox", icon: ShieldCheck, title: "Decisions waiting on you" },
  { href: "/workspace/agents", label: "Agents", icon: Bot, title: "Team roster, skills, workspace files" },
  { href: "/workspace/quality", label: "Results", icon: ClipboardCheck, title: "Quality, evidence, and promotion readiness" },
  { href: "/workspace/files", label: "Files", icon: Files, title: "Workspace files and document evidence" },
  { href: "/workspace/hire", label: "Hire", icon: Users, title: "Build your AI team — $5/agent" },
  { href: "/workspace/models", label: "Models", icon: BrainCircuit, title: "Provider keys and connection tests" },
  { href: "/workspace/costs", label: "Costs", icon: CircleDollarSign, title: "Cost by agent and task" },
];

/** Everything else — progressive disclosure so the rail stays calm. */
const WORKSPACE_NAV_MORE: NavItem[] = [
  { href: "/workspace/my-work", label: "My work", icon: ClipboardList, title: "Tasks assigned to you" },
  { href: "/workspace/search", label: "Search", icon: CommandIcon, title: "Company-wide search" },
  { href: "/workspace/voice", label: "Voice", icon: Mic, title: "Reviewed dictation to verified task evidence" },
  { href: "/workspace/review", label: "Review", icon: ClipboardCheck, title: "Diff review and worktree recovery" },
  { href: "/workspace/runs", label: "Verified runs", icon: Activity, title: "Evidence-backed task run envelopes" },
  { href: "/workspace/browser-lab", label: "Browser Lab", icon: Cpu, title: "Browser-local agent workspace, checkpoints, and receipts" },
  { href: "/workspace/pixels", label: "Agent Pixels", icon: Camera, title: "Pixel operations map for agents, tasks, proof, and approvals" },
  { href: "/workspace/routines", label: "Routines", icon: GitBranch, title: "Routine runs, env, and coalescing" },
  { href: "/workspace/squads", label: "Squads", icon: Users, title: "Stable agent-team routing" },
  { href: "/workspace/permissions", label: "Grants", icon: ShieldCheck, title: "Protected assignment permissions" },
  { href: "/workspace/sync", label: "Sync", icon: TrendingUp, title: "Import, export, and local-cloud activation" },
  { href: "/workspace/notifications", label: "Notify", icon: Zap, title: "Slack and Discord notifications" },
  { href: "/workspace/trace", label: "Trust trail", icon: Activity, title: "Evidence, verification, and run history" },
  { href: "/workspace/dead-star", label: "Dead Star", icon: Star, title: "Preserved contributors and royalty ledger" },
  { href: "/workspace/automations", label: "Automations", icon: Zap, title: "One-click agent tasks — reports, triage, quality scans" },
  { href: "/workspace/mission-control", label: "Guardrails", icon: CommandIcon, title: "When agents run — limits and concurrency" },
  { href: "/workspace/workflows", label: "Flows", icon: GitBranch, title: "Multi-step pipelines" },
  { href: "/workspace/council", label: "Council", icon: Users, title: "Multi-agent decisions" },
  { href: "/workspace/playbooks", label: "Playbooks", icon: BookOpen, title: "SOPs and procedures" },
  { href: "/workspace/marketplace", label: "Skills", icon: Store, title: "Install company packs and skills" },
  { href: "/workspace/credentials", label: "Connectors", icon: PlugZap, title: "API keys and integrations" },
  { href: "/workspace/intelligence", label: "Activity", icon: BrainCircuit, title: "Goals and workflow feed" },
  { href: "/workspace/graph", label: "Map", icon: Network, title: "How knowledge connects" },
  { href: "/workspace/runtime", label: "System health", icon: Cpu, title: "Local services and detected tools" },
  { href: "/workspace/architecture", label: "Lab system", icon: Layers, title: "Advanced architecture and configuration" },
  { href: "/workspace/settings", label: "Settings", icon: Settings, title: "Console preferences" },
];

const POWER_NAV_ICONS: Record<string, LucideIcon> = {
  "/workspace/snapshots": Camera,
  "/workspace/promotion": TrendingUp,
  "/workspace/gepa": Sparkles,
  "/workspace/dynamic-plans": GitBranch,
  "/workspace/settings": Settings,
};

function workspaceNavActive(pathname: string | null, href: string): boolean {
  if (!pathname) return false;
  if (pathname === href) return true;
  if (href === "/workspace/dashboard") return false;
  if (href === "/workspace/agents" && /^\/workspace\/agents(\/|$)/i.test(pathname)) return true;
  return pathname.startsWith(href + "/");
}

type Crumb = { label: string; href: string | null };

const SIDEBAR_OPEN_KEY = "pc-ws-sidebar-open";
const RIGHT_RAIL_WIDTH_KEY = "pc-ws-right-rail-width";
const NO_COMPANY_SELECT_VALUE = "__none__";
const RIGHT_RAIL_MIN = 320;
const RIGHT_RAIL_MAX = 720;

const AGENT_TAB_LABELS: Record<string, string> = {
  workspace: "Workspace",
  memory: "Memory",
  instructions: "Skills",
  dashboard: "Overview",
  chat: "Chat",
  configuration: "Overview",
  runs: "Runs",
};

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
  if (pathname.startsWith("/workspace/dashboard")) return [root, { label: "Dashboard", href: null }];
  if (/^\/workspace\/agents\/[0-9a-fA-F-]{36}\/?$/.test(pathname)) {
    return [
      root,
      { label: "Agents", href: "/workspace/agents" },
      { label: "Agent", href: null },
    ];
  }
  if (pathname.startsWith("/workspace/agents")) return [root, { label: "Agents", href: null }];
  if (pathname.startsWith("/workspace/credentials")) return [root, { label: "Connectors", href: null }];
  if (pathname.startsWith("/workspace/mission-control")) return [root, { label: "Mission Control", href: null }];
  if (pathname.startsWith("/workspace/issues")) return [root, { label: "Issues", href: null }];
  if (pathname.startsWith("/workspace/beads")) return [root, { label: "Beads Viewer", href: null }];
  if (pathname.startsWith("/workspace/scenarios")) return [root, { label: "Scenario Lab", href: null }];
  if (pathname.startsWith("/workspace/business-data")) return [root, { label: "Business Data", href: null }];
  if (pathname.startsWith("/workspace/workflows")) return [root, { label: "Workflows", href: null }];
  if (pathname.startsWith("/workspace/browser-lab")) return [root, { label: "Browser Agent Lab", href: null }];
  if (pathname.startsWith("/workspace/pixels")) return [root, { label: "Agent Pixels", href: null }];
  if (pathname.startsWith("/workspace/squads")) return [root, { label: "Squads", href: null }];
  if (pathname.startsWith("/workspace/approvals")) return [root, { label: "Approvals", href: null }];
  if (pathname.startsWith("/workspace/quality")) return [root, { label: "Results", href: null }];
  if (pathname.startsWith("/workspace/models")) return [root, { label: "Models", href: null }];
  if (pathname.startsWith("/workspace/costs")) return [root, { label: "Costs", href: null }];
  if (pathname.startsWith("/workspace/graph")) return [root, { label: "Graph", href: null }];
  if (pathname.startsWith("/workspace/architecture")) return [root, { label: "Lab System", href: null }];
  if (pathname.startsWith("/workspace/intelligence")) return [root, { label: "Intelligence", href: null }];
  if (pathname.startsWith("/workspace/marketplace")) return [root, { label: "Marketplace", href: null }];
  if (pathname.startsWith("/workspace/playbooks")) return [root, { label: "Playbooks", href: null }];
  if (pathname.startsWith("/workspace/my-work")) return [root, { label: "My Work", href: null }];
  if (pathname.startsWith("/workspace/files")) return [root, { label: "Files", href: null }];
  if (pathname.startsWith("/workspace/search")) return [root, { label: "Search", href: null }];
  if (pathname.startsWith("/workspace/voice")) return [root, { label: "Voice", href: null }];
  if (pathname.startsWith("/workspace/review")) return [root, { label: "Review", href: null }];
  if (pathname.startsWith("/workspace/runs")) return [root, { label: "Verified Runs", href: null }];
  if (pathname.startsWith("/workspace/routines")) return [root, { label: "Routines", href: null }];
  if (pathname.startsWith("/workspace/permissions")) return [root, { label: "Grants", href: null }];
  if (pathname.startsWith("/workspace/sync")) return [root, { label: "Sync", href: null }];
  if (pathname.startsWith("/workspace/notifications")) return [root, { label: "Notifications", href: null }];
  if (pathname.startsWith("/workspace/automations")) return [root, { label: "Automations", href: null }];
  if (pathname.startsWith("/workspace/hire")) return [root, { label: "Hire", href: null }];
  if (pathname.startsWith("/workspace/runtime")) return [root, { label: "System Health", href: null }];
  if (pathname.startsWith("/workspace/trace")) return [root, { label: "Trust Trail", href: null }];
  if (pathname.startsWith("/workspace/dead-star")) return [root, { label: "Dead Star", href: null }];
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
              <BreadcrumbPage className="font-medium text-[color:var(--apple-label)]">{c.label}</BreadcrumbPage>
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
    setTabLabel(AGENT_TAB_LABELS[tab] ?? AGENT_TAB_LABELS.workspace);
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
    const agentMatch = pathname.match(/^\/workspace\/agents\/([0-9a-fA-F-]{36})\/?$/i);
    if (!agentMatch) {
      return breadcrumbsForPath(pathname);
    }
    const id = agentMatch[1];
    const rawName =
      propertiesSelection?.kind === "agent" && propertiesSelection.id === id
        ? propertiesSelection.name ?? ""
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
    apiBase,
    companyId,
    setCompanyId,
    companies,
    companiesLoading,
    healthLabel,
    healthDetail,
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
        icon: POWER_NAV_ICONS[item.href] ?? Zap,
        title: item.title,
      })),
    [isFeatureVisible],
  );
  const hydratedPowerNav = useMemo(() => (mounted ? visiblePowerNav : []), [mounted, visiblePowerNav]);

  /** Keep Select controlled for component lifetime using a stable sentinel. */
  const companySelectValue = useMemo(
    () => (companyId && companies.some((c) => c.id === companyId) ? companyId : NO_COMPANY_SELECT_VALUE),
    [companyId, companies],
  );

  const [cmdOpen, setCmdOpen] = useState(false);
  const [propsOpen, setPropsOpen] = useState(true);
  const [sidebarOpen, setSidebarOpen] = useState(true);
  const [rightRailWidth, setRightRailWidth] = useState(352);
  const [rightRailResizing, setRightRailResizing] = useState(false);
  const [moreNavOpen, setMoreNavOpen] = useState(false);
  const rightRailResizingRef = useRef(false);
  const onDashboard = pathname === "/workspace/dashboard";
  const showWorkspaceGuides = mounted && !onDashboard;
  const canToggleRightRail = mounted && (!onDashboard || Boolean(propertiesSelection));
  const showRightRail = propsOpen && (!onDashboard || Boolean(propertiesSelection));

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

  useEffect(() => {
    if (onDashboard && !propertiesSelection) setPropsOpen(false);
  }, [onDashboard, propertiesSelection]);

  const defaultCrumbs = breadcrumbsForPath(pathname ?? "");
  const onAgentDetail = /^\/workspace\/agents\/[0-9a-fA-F-]{36}\/?$/i.test(pathname ?? "");

  const moreSectionHasActiveRoute = useMemo(
    () =>
      WORKSPACE_NAV_MORE.some((item) => workspaceNavActive(pathname, item.href)) ||
      hydratedPowerNav.some((item) => workspaceNavActive(pathname, item.href)),
    [pathname, hydratedPowerNav],
  );

  return (
    <div
      className="flex h-[100dvh] max-h-[100dvh] min-h-0 w-full flex-row overflow-hidden bg-background text-foreground"
      suppressHydrationWarning
    >
      {sidebarOpen ? (
        <aside className="fixed inset-y-0 left-0 z-40 flex h-[100dvh] min-h-0 w-[min(20rem,calc(100vw-3rem))] shrink-0 flex-col overflow-hidden border-r border-[color:var(--apple-sidebar-border)] bg-[color:var(--apple-sidebar)] shadow-2xl md:relative md:inset-auto md:z-auto md:h-full md:w-[14.5rem] md:shadow-none">
          <div className="shrink-0 border-b border-[color:var(--apple-sidebar-border)] px-3 py-3">
            <div className="flex items-start gap-1">
              <Link
                href="/workspace/dashboard"
                className="min-w-0 flex-1 outline-none focus-visible:ring-2 focus-visible:ring-[color:var(--ring)]/25"
              >
                <span className="pc-sidebar-brand">{OPERATOR_ETHOS.sidebarBrand}</span>
                <span className="pc-sidebar-eyebrow">{OPERATOR_ETHOS.sidebarEyebrow}</span>
              </Link>
              <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                className="shrink-0 border border-transparent text-[color:var(--apple-tertiary-label)] hover:bg-[color:var(--apple-fill-secondary)] hover:text-[color:var(--apple-label)]"
                title="Collapse workspace navigation"
                onClick={() => setSidebarOpen(false)}
              >
                <PanelLeftClose className="size-4" strokeWidth={1.5} aria-hidden />
                <span className="sr-only">Collapse workspace navigation</span>
              </Button>
            </div>
          </div>
          <nav className="flex min-h-0 flex-1 flex-col gap-0.5 overflow-y-auto overscroll-contain p-2" aria-label="Workspace">
            {WORKSPACE_NAV_PRIMARY.map(({ href, label, icon: Icon, title }) => {
              const active = workspaceNavActive(pathname, href);
              return (
                <Link
                  key={href}
                  href={href}
                  title={title}
                  className={cn("nd-ws-nav-link", active ? "nd-ws-nav-link--active" : "nd-ws-nav-link--idle")}
                >
                  <Icon className={cn("size-4 shrink-0", active ? "opacity-100" : "opacity-60")} strokeWidth={1.5} aria-hidden />
                  {label}
                </Link>
              );
            })}
            <details
              className="mt-0.5 rounded-xl overflow-hidden"
              onToggle={(e) => setMoreNavOpen((e.target as HTMLDetailsElement).open)}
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
                  Tools
                  {moreSectionHasActiveRoute ? (
                    <span className="size-1.5 shrink-0 rounded-full bg-primary" title="Current page is in this section" />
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
                {WORKSPACE_NAV_MORE.map(({ href, label, icon: Icon, title }) => {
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
                      <Icon className={cn("size-3.5 shrink-0", active ? "opacity-100" : "opacity-55")} strokeWidth={1.5} aria-hidden />
                      {label}
                    </Link>
                  );
                })}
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
                          <Icon className={cn("size-3.5 shrink-0", active ? "opacity-100" : "opacity-55")} strokeWidth={1.5} aria-hidden />
                          {label}
                        </Link>
                      );
                    })}
                  </>
                ) : null}
              </div>
            </details>
            <div className="mt-1 border-t border-[color:var(--apple-sidebar-border)] pt-2">
              <WorkspaceProjectsNav />
            </div>
            <Separator className="my-2 bg-[color:var(--apple-sidebar-border)]" />
            <Link
              href="/"
              className="mt-0.5 rounded-lg px-2.5 py-2 font-sans text-[12.5px] text-[color:var(--apple-tertiary-label)] transition-colors duration-[130ms] hover:bg-[color:var(--apple-fill-hover)] hover:text-[color:var(--apple-secondary-label)]"
            >
              Classic console
            </Link>
          </nav>
          <div
            className="shrink-0 border-t border-[color:var(--apple-sidebar-border)] px-3 py-2.5"
            title={OPERATOR_ETHOS.stackSectionHint}
          >
            <p className="text-[11px] font-medium text-[color:var(--apple-tertiary-label)]">System health</p>
            <p className="mt-0.5 break-all font-mono text-[9.5px] text-[color:var(--apple-secondary-label)]">{apiBase || "same origin /api/*"}</p>
            {mounted && healthLabel ? (
              <div className="mt-1 space-y-1">
                <span className="block text-[11px] text-[color:var(--nd-warning)]" title={healthDetail ?? healthLabel}>
                  {healthLabel}
                </span>
                {healthRecoveryCommand ? (
                  <code
                    className="block whitespace-pre-wrap break-words rounded-md border border-[color:var(--apple-sidebar-border)] bg-[color:var(--apple-fill-secondary)] px-1.5 py-1 font-mono text-[9.5px] leading-snug text-[color:var(--apple-secondary-label)]"
                    title="Recovery command"
                  >
                    {healthRecoveryCommand}
                  </code>
                ) : null}
              </div>
            ) : null}
          </div>
        </aside>
      ) : (
        <aside
          className="flex h-full min-h-0 w-12 shrink-0 flex-col items-center overflow-hidden border-r border-[color:var(--apple-sidebar-border)] bg-[color:var(--apple-sidebar)] py-2"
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
          <Link
            href="/workspace/dashboard"
            title="Dashboard"
            className="mt-3 flex size-9 items-center justify-center rounded-xl text-[color:var(--apple-tertiary-label)] outline-none hover:bg-[color:var(--apple-fill-primary)] hover:text-[color:var(--apple-label)] focus-visible:ring-2 focus-visible:ring-[color:var(--ring)]/25 transition-colors duration-[130ms]"
          >
            <LayoutDashboard className="size-5 shrink-0" strokeWidth={1.5} aria-hidden />
            <span className="sr-only">Dashboard</span>
          </Link>
          <Link
            href="/workspace/issues"
            title="Tasks"
            className="mt-1 flex size-9 items-center justify-center rounded-xl text-[color:var(--apple-tertiary-label)] outline-none hover:bg-[color:var(--apple-fill-primary)] hover:text-[color:var(--apple-label)] focus-visible:ring-2 focus-visible:ring-[color:var(--ring)]/25 transition-colors duration-[130ms]"
          >
            <FolderKanban className="size-5 shrink-0" strokeWidth={1.5} aria-hidden />
            <span className="sr-only">Tasks</span>
          </Link>
          <Link
            href="/workspace/approvals"
            title="Approvals"
            className="mt-1 flex size-9 items-center justify-center rounded-xl text-[color:var(--apple-tertiary-label)] outline-none hover:bg-[color:var(--apple-fill-primary)] hover:text-[color:var(--apple-label)] focus-visible:ring-2 focus-visible:ring-[color:var(--ring)]/25 transition-colors duration-[130ms]"
          >
            <ShieldCheck className="size-5 shrink-0" strokeWidth={1.5} aria-hidden />
            <span className="sr-only">Approvals</span>
          </Link>
          <Link
            href="/workspace/agents"
            title="Agents"
            className="mt-1 flex size-9 items-center justify-center rounded-xl text-[color:var(--apple-tertiary-label)] outline-none hover:bg-[color:var(--apple-fill-primary)] hover:text-[color:var(--apple-label)] focus-visible:ring-2 focus-visible:ring-[color:var(--ring)]/25 transition-colors duration-[130ms]"
          >
            <Bot className="size-5 shrink-0" strokeWidth={1.5} aria-hidden />
            <span className="sr-only">Agents</span>
          </Link>
          <Link
            href="/workspace/quality"
            title="Results"
            className="mt-1 flex size-9 items-center justify-center rounded-xl text-[color:var(--apple-tertiary-label)] outline-none hover:bg-[color:var(--apple-fill-primary)] hover:text-[color:var(--apple-label)] focus-visible:ring-2 focus-visible:ring-[color:var(--ring)]/25 transition-colors duration-[130ms]"
          >
            <ClipboardCheck className="size-5 shrink-0" strokeWidth={1.5} aria-hidden />
            <span className="sr-only">Results</span>
          </Link>
          <Link
            href="/workspace/costs"
            title="Spend"
            className="mt-1 flex size-9 items-center justify-center rounded-xl text-[color:var(--apple-tertiary-label)] outline-none hover:bg-[color:var(--apple-fill-primary)] hover:text-[color:var(--apple-label)] focus-visible:ring-2 focus-visible:ring-[color:var(--ring)]/25 transition-colors duration-[130ms]"
          >
            <CircleDollarSign className="size-5 shrink-0" strokeWidth={1.5} aria-hidden />
            <span className="sr-only">Spend</span>
          </Link>
        </aside>
      )}

      <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
        <header className="flex h-12 min-w-0 shrink-0 items-center gap-1.5 overflow-hidden border-b border-[color:var(--apple-sidebar-border)] bg-[color:var(--apple-sidebar)] px-2 sm:gap-2.5 sm:px-4">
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

          <PowerModeControl />
          <ExecutionProfileControl />

          <div className="flex min-w-0 max-w-[11rem] flex-1 items-center gap-2 sm:w-[min(100%,200px)] sm:flex-none">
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
              disabled={companiesLoading || companies.length === 0}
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
          </div>

          <Button
            type="button"
            variant="outline"
            size="sm"
            className="hidden h-8 rounded-lg border-[color:var(--apple-separator)] bg-[color:var(--apple-surface-3)] px-3 font-sans text-[12px] font-medium text-[color:var(--apple-secondary-label)] hover:bg-[color:var(--apple-fill-secondary)] hover:text-[color:var(--apple-label)] sm:inline-flex"
            onClick={() => setCmdOpen(true)}
          >
            <CommandIcon className="size-3.5 opacity-70" strokeWidth={1.5} aria-hidden />
            <span className="ml-1">⌘K</span>
          </Button>

            {canToggleRightRail ? (
              <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                className="hidden border border-transparent text-[color:var(--apple-tertiary-label)] hover:bg-[color:var(--apple-fill-secondary)] hover:text-[color:var(--apple-label)] lg:inline-flex"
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

        <PowerModeBanner />

        <div className="flex min-h-0 min-w-0 flex-1 overflow-hidden">
          <main className="pc-workspace-canvas nd-ws-main min-h-0 flex-1 overflow-y-auto overscroll-contain p-4 md:p-6 md:pl-8 md:pr-8">
          {showWorkspaceGuides ? (
            <>
              <section className="pc-orientation-strip" aria-label="Workspace operating loop">
                <p className="pc-orientation-step">
                  <span aria-hidden>1</span>
                  Start with the smallest clear next step
                </p>
                <p className="pc-orientation-step">
                  <span aria-hidden>2</span>
                  Document the proof
                </p>
                <p className="pc-orientation-step">
                  <span aria-hidden>3</span>
                  Ask for approval before mutation
                </p>
              </section>
              <WorkspaceHubLinks />
            </>
          ) : null}
          {children}
        </main>

          {showRightRail ? (
            <>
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
                className={
                  mounted
                    ? "hidden h-full min-h-0 shrink-0 flex-col overflow-hidden border-l border-[color:var(--apple-sidebar-border)] bg-[color:var(--apple-sidebar)] lg:flex"
                    : "hidden h-full min-h-0 w-[22rem] shrink-0 flex-col overflow-hidden border-l border-[color:var(--apple-sidebar-border)] bg-[color:var(--apple-sidebar)] lg:flex"
                }
                style={mounted ? { width: `${rightRailWidth}px` } : undefined}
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
