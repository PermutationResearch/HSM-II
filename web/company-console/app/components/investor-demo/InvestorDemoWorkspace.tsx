"use client";

import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import {
  ArrowDownToLine,
  ArrowRight,
  ArrowUpRight,
  BookOpen,
  Brain,
  CalendarDays,
  Check,
  ChevronRight,
  ClipboardCheck,
  Database,
  FileCheck2,
  FileText,
  FolderKanban,
  Inbox,
  LayoutDashboard,
  LockKeyhole,
  Mail,
  MessageSquareText,
  ReceiptText,
  ShieldCheck,
  Sparkles,
  Workflow as WorkflowIcon,
  Wrench,
  type LucideIcon,
} from "lucide-react";

import { Button } from "@/app/components/ui/button";
import {
  isBooleanValue,
  isJsonObject,
  isJsonString,
  isNumberValue,
  type JsonObject,
  type JsonValue,
} from "@/app/lib/json-value";
import { cn } from "@/app/lib/utils";

type WorkflowId =
  | "prepare_document"
  | "prepare_invoice"
  | "route_maintenance_request"
  | "summarize_meeting";

type DemoEvidence = { label?: string; verified?: boolean };

type DemoSession = {
  active?: boolean;
  expiresAt?: string;
  remainingSeconds?: number;
  actionsRemaining?: number;
  company?: {
    displayName?: string;
    vertical?: string;
    locale?: string;
    documentStyle?: string;
    label?: string | null;
  };
  pack?: { displayName?: string; version?: string };
};

type DemoAction = {
  workflowId?: string;
  title?: string;
  status?: string;
  output?: JsonObject;
  downloadText?: string;
  receipt?: {
    actionNumber?: number;
    policy?: string;
    evidence?: DemoEvidence[];
  };
  session?: DemoSession;
};

type Workflow = {
  id: WorkflowId;
  kind: string;
  title: string;
  requester: string;
  request: string;
  source: string;
  outputLabel: string;
  routeLabel: string;
  description: string;
  icon: LucideIcon;
};

type RunState = "ready" | "running" | "complete";
type StepState = "done" | "current" | "pending";
type WorkspaceView = "home" | WorkflowId;

type IntakeItem = {
  channel: string;
  source: string;
  title: string;
  description: string;
  outputLabel: string;
  workflowId: WorkflowId;
  icon: LucideIcon;
};

function optionalString(value: JsonValue | undefined): string | undefined {
  if (value === undefined) return undefined;
  return isJsonString(value) ? value : undefined;
}

function optionalNumber(value: JsonValue | undefined): number | undefined {
  if (value === undefined) return undefined;
  return isNumberValue(value) ? value : undefined;
}

function optionalBoolean(value: JsonValue | undefined): boolean | undefined {
  if (value === undefined) return undefined;
  return isBooleanValue(value) ? value : undefined;
}

function parseDemoSession(value: JsonValue | undefined): DemoSession | null {
  if (value === undefined || !isJsonObject(value)) return null;
  const company = isJsonObject(value.company)
    ? {
        displayName: optionalString(value.company.displayName),
        vertical: optionalString(value.company.vertical),
        locale: optionalString(value.company.locale),
        documentStyle: optionalString(value.company.documentStyle),
        label: optionalString(value.company.label),
      }
    : undefined;
  const pack = isJsonObject(value.pack)
    ? {
        displayName: optionalString(value.pack.displayName),
        version: optionalString(value.pack.version),
      }
    : undefined;
  return {
    active: optionalBoolean(value.active),
    expiresAt: optionalString(value.expiresAt),
    remainingSeconds: optionalNumber(value.remainingSeconds),
    actionsRemaining: optionalNumber(value.actionsRemaining),
    company,
    pack,
  };
}

function parseEvidence(value: JsonValue | undefined): DemoEvidence[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((item) => {
    if (!isJsonObject(item)) return [];
    return [
      {
        label: optionalString(item.label),
        verified: optionalBoolean(item.verified),
      },
    ];
  });
}

function parseDemoAction(value: JsonValue): DemoAction | null {
  if (!isJsonObject(value)) return null;
  const receipt = isJsonObject(value.receipt)
    ? {
        actionNumber: optionalNumber(value.receipt.actionNumber),
        policy: optionalString(value.receipt.policy),
        evidence: parseEvidence(value.receipt.evidence),
      }
    : undefined;
  return {
    workflowId: optionalString(value.workflowId),
    title: optionalString(value.title),
    status: optionalString(value.status),
    output: isJsonObject(value.output) ? value.output : undefined,
    downloadText: optionalString(value.downloadText),
    receipt,
    session: parseDemoSession(value.session) ?? undefined,
  };
}

const WORKFLOWS: Workflow[] = [
  {
    id: "prepare_document",
    kind: "Board document",
    title: "Prepare the procès-verbal",
    requester: "Board secretary",
    request:
      "Prepare the procès-verbal from the August board meeting. Use our company standard, capture decisions and commitments, and leave the draft ready for board review.",
    source: "August board meeting notes",
    outputLabel: "Review-ready procès-verbal",
    routeLabel: "board-document / review",
    description: "A meeting request becomes a formatted document with a clear review boundary.",
    icon: FileText,
  },
  {
    id: "prepare_invoice",
    kind: "Finance",
    title: "Prepare the service invoice",
    requester: "Property manager",
    request:
      "Prepare the monthly management invoice using the company’s legal identity and invoice format. Leave it for approval before anything is sent.",
    source: "Completed service record",
    outputLabel: "Branded invoice proposal",
    routeLabel: "invoice / approval",
    description: "A finance request becomes a branded invoice while sending stays behind approval.",
    icon: ReceiptText,
  },
  {
    id: "route_maintenance_request",
    kind: "Operations",
    title: "Route a maintenance request",
    requester: "Resident",
    request:
      "There is a strong odour near the waste chute. Please route this to the right owner, capture what needs checking, and set up the follow-up.",
    source: "Resident request",
    outputLabel: "Owned maintenance action",
    routeLabel: "maintenance / operations",
    description: "A message becomes an owner, priority, brief, and follow-up without contacting a vendor.",
    icon: Wrench,
  },
  {
    id: "summarize_meeting",
    kind: "Memory",
    title: "Keep the decisions that matter",
    requester: "Board meeting",
    request:
      "Turn this board conversation into durable decisions and commitments so the next person does not have to reconstruct what was agreed.",
    source: "Synthetic board conversation",
    outputLabel: "Decision and commitment record",
    routeLabel: "meeting-memory / ledger",
    description: "A conversation becomes durable memory instead of disappearing in a transcript.",
    icon: BookOpen,
  },
];

const FLOW_STEPS = [
  { label: "Request", short: "Captured" },
  { label: "Context", short: "Resolved" },
  { label: "Work", short: "Prepared" },
  { label: "Review", short: "Human gate" },
] as const;

const INTAKE_ITEMS: IntakeItem[] = [
  {
    channel: "Email",
    source: "Resident request",
    title: "There is a strong odour near the waste chute.",
    description: "Company OS identifies the right owner, priority, and follow-up.",
    outputLabel: "Owned maintenance action",
    workflowId: "route_maintenance_request",
    icon: Mail,
  },
  {
    channel: "Meeting notes",
    source: "Board secretary",
    title: "Prepare the procès-verbal from the August meeting.",
    description: "Company OS applies the company document standard and captures commitments.",
    outputLabel: "Review-ready board document",
    workflowId: "prepare_document",
    icon: CalendarDays,
  },
  {
    channel: "Service record",
    source: "Finance workflow",
    title: "Prepare the monthly management invoice.",
    description: "Company OS uses the legal identity and leaves sending behind approval.",
    outputLabel: "Branded invoice proposal",
    workflowId: "prepare_invoice",
    icon: ReceiptText,
  },
];

const HOME_STEPS = [
  {
    number: "01",
    title: "Work arrives",
    detail: "Email, meeting notes, forms, files, or messages.",
    icon: Inbox,
  },
  {
    number: "02",
    title: "Company OS understands",
    detail: "Company profile, memory, terminology, and rules.",
    icon: Brain,
  },
  {
    number: "03",
    title: "Useful work is prepared",
    detail: "A document, invoice, task, or next step.",
    icon: FolderKanban,
  },
  {
    number: "04",
    title: "A person decides",
    detail: "Review, approve, edit, send, or escalate.",
    icon: ClipboardCheck,
  },
] as const;

function isWorkflowId(value: string): value is WorkflowId {
  return WORKFLOWS.some((workflow) => workflow.id === value);
}

function errorMessage(payload: JsonValue, fallback: string): string {
  if (isJsonObject(payload) && isJsonString(payload.error)) return payload.error;
  return fallback;
}

function formatExpiry(value?: string): string {
  if (!value) return "—";
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return "—";
  return new Intl.DateTimeFormat("fr-CA", {
    dateStyle: "medium",
    timeStyle: "short",
  }).format(date);
}

function formatRemaining(seconds?: number): string {
  const safeSeconds = Math.max(0, seconds ?? 0);
  if (safeSeconds < 3600) return String(Math.max(1, Math.ceil(safeSeconds / 60))) + " min";
  return String(Math.floor(safeSeconds / 3600)) + " h";
}

function outputString(output: JsonObject | undefined, key: string, fallback: string): string {
  const value = output?.[key];
  if (value === undefined) return fallback;
  return isJsonString(value) ? value : fallback;
}

function outputList(output: JsonObject | undefined, key: string): string[] {
  const value = output?.[key];
  if (!Array.isArray(value)) return [];
  return value.flatMap((item) => (isJsonString(item) ? [item] : []));
}

function stepState(index: number, state: RunState): StepState {
  if (state === "complete") return index < 3 ? "done" : "current";
  if (state === "running") {
    if (index < 2) return "done";
    if (index === 2) return "current";
    return "pending";
  }
  return index === 0 ? "current" : "pending";
}

function StatusDot({ tone = "muted" }: { tone?: "muted" | "orange" | "green" | "amber" }) {
  return (
    <span
      aria-hidden="true"
      className={cn(
        "size-2 rounded-full",
        tone === "orange" && "bg-orange-400",
        tone === "green" && "bg-emerald-400",
        tone === "amber" && "bg-amber-400",
        tone === "muted" && "bg-zinc-500",
      )}
    />
  );
}

function MonoLabel({ children, className }: { children: ReactNode; className?: string }) {
  return <div className={cn("font-mono text-[10px] uppercase text-[#77777d]", className)}>{children}</div>;
}

function StatusPill({ state }: { state: RunState }) {
  const content =
    state === "running"
      ? { label: "Running…", tone: "orange" as const }
      : state === "complete"
        ? { label: "Review required", tone: "amber" as const }
        : { label: "Ready to run", tone: "muted" as const };
  return (
    <span
      className="inline-flex items-center gap-2 rounded-md border border-white/10 bg-white/[0.04] px-2.5 py-1.5 text-[11px] text-[#b6b6bb]"
      aria-live="polite"
    >
      <StatusDot tone={content.tone} />
      {content.label}
    </span>
  );
}

function RailNavItem({
  href,
  label,
  icon: Icon,
  active,
  badge,
  onClick,
}: {
  href: string;
  label: string;
  icon: LucideIcon;
  active?: boolean;
  badge?: string;
  onClick?: () => void;
}) {
  return (
    <a
      href={href}
      onClick={onClick}
      aria-current={active ? "page" : undefined}
      className={cn(
        "flex items-center gap-3 rounded-md px-2.5 py-2 text-[12px] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-orange-400",
        active
          ? "bg-white/[0.08] text-[#f1f1f2]"
          : "text-[#8a8a90] hover:bg-white/[0.05] hover:text-[#d6d6d9]",
      )}
    >
      <Icon className="size-4 shrink-0" strokeWidth={1.7} aria-hidden="true" />
      <span className="min-w-0 flex-1 truncate">{label}</span>
      {badge ? <span className="font-mono text-[10px] tabular-nums text-[#68686f]">{badge}</span> : null}
    </a>
  );
}

function SessionRow({
  workflow,
  selected,
  onSelect,
}: {
  workflow: Workflow;
  selected: boolean;
  onSelect: () => void;
}) {
  const Icon = workflow.icon;
  return (
    <button
      type="button"
      aria-pressed={selected}
      onClick={onSelect}
      className={cn(
        "flex w-full items-center gap-2.5 rounded-md px-2.5 py-2 text-left focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-orange-400",
        selected
          ? "bg-white/[0.09] text-[#f1f1f2]"
          : "text-[#85858b] hover:bg-white/[0.05] hover:text-[#d8d8dc]",
      )}
    >
      <Icon
        className={cn("size-4 shrink-0", selected ? "text-orange-300" : "text-[#66666d]")}
        strokeWidth={1.7}
        aria-hidden="true"
      />
      <span className="min-w-0 flex-1">
        <span className="block truncate text-[11px] font-medium">{workflow.title}</span>
        <span className="mt-0.5 block truncate text-[10px] text-[#67676e]">{workflow.outputLabel}</span>
      </span>
      {selected ? <StatusDot tone="orange" /> : null}
    </button>
  );
}

function WorkspaceRail({
  company,
  pack,
  view,
  onHome,
  onSelect,
  actionCount,
}: {
  company: DemoSession["company"];
  pack: DemoSession["pack"];
  view: WorkspaceView;
  onHome: () => void;
  onSelect: (workflowId: WorkflowId) => void;
  actionCount: number;
}) {
  return (
    <aside className="hidden w-[236px] shrink-0 flex-col border-r border-white/10 bg-[#101011] lg:flex">
      <div className="px-3 py-4">
        <div className="flex items-center gap-2.5 px-1.5">
          <div className="grid size-7 place-items-center rounded-md bg-white text-[14px] font-semibold text-[#151516]" aria-hidden="true">
            ✳
          </div>
          <div className="min-w-0">
            <div className="text-[13px] font-semibold text-[#f3f3f4]">Company OS</div>
            <div className="font-mono text-[9px] uppercase text-[#68686e]">Investor preview</div>
          </div>
        </div>

        <div className="mt-5 flex w-full items-center gap-2.5 rounded-lg border border-white/10 bg-white/[0.04] px-2.5 py-2 text-left">
          <div className="grid size-6 shrink-0 place-items-center rounded-md bg-orange-400 text-[10px] font-semibold text-[#17100a]" aria-hidden="true">
            V
          </div>
          <span className="min-w-0 flex-1">
            <span className="block truncate text-[11px] font-medium text-[#e9e9eb]">
              {company?.displayName ?? "Company OS Investor Sandbox"}
            </span>
            <span className="mt-0.5 block truncate text-[10px] text-[#77777d]">
              {company?.vertical ?? "property-management"}
            </span>
          </span>
        </div>
      </div>

      <nav className="px-3" aria-label="Company OS workspace">
        <MonoLabel className="px-2.5">Workspace</MonoLabel>
        <div className="mt-2 space-y-0.5">
          <RailNavItem href="#home" label="Home" icon={LayoutDashboard} active={view === "home"} onClick={onHome} />
          <RailNavItem
            href="#route_maintenance_request"
            label="Requests"
            icon={Inbox}
            badge="03"
            active={view === "route_maintenance_request"}
            onClick={() => onSelect("route_maintenance_request")}
          />
          <RailNavItem
            href="#prepare_document"
            label="Workflows"
            icon={FolderKanban}
            active={view === "prepare_document"}
            onClick={() => onSelect("prepare_document")}
          />
          <RailNavItem
            href="#summarize_meeting"
            label="Memory"
            icon={Brain}
            active={view === "summarize_meeting"}
            onClick={() => onSelect("summarize_meeting")}
          />
          <RailNavItem
            href="#prepare_invoice"
            label="Review"
            icon={ClipboardCheck}
            badge="01"
            active={view === "prepare_invoice"}
            onClick={() => onSelect("prepare_invoice")}
          />
        </div>
      </nav>

      <div className="mt-8 px-3">
        <div className="flex items-center justify-between px-2.5">
          <MonoLabel>Work lanes</MonoLabel>
          <span className="font-mono text-[10px] tabular-nums text-[#5f5f66]">{WORKFLOWS.length}</span>
        </div>
        <div className="mt-2 space-y-0.5">
          {WORKFLOWS.map((workflow) => (
            <SessionRow
              key={workflow.id}
              workflow={workflow}
              selected={workflow.id === view}
              onSelect={() => onSelect(workflow.id)}
            />
          ))}
        </div>
      </div>

      <div className="mt-auto px-3 pb-4">
        <div className="rounded-lg border border-white/10 bg-white/[0.03] p-3">
          <div className="flex items-center gap-2 text-[11px] text-[#b6b6bb]">
            <StatusDot tone="green" />
            Sandbox lane
          </div>
          <p className="mt-2 text-pretty text-[10px] leading-4 text-[#727279]">
            Synthetic data only. No connectors or external actions are enabled.
          </p>
          <p className="mt-2 text-pretty text-[10px] leading-4 text-[#727279]">
            The pack defines the work lanes; Company OS supplies the runtime and controls.
          </p>
          <div className="mt-3 border-t border-white/[0.08] pt-3 font-mono text-[9px] uppercase text-[#65656b]">
            {pack?.displayName ?? "Property management reference pack"} · v{pack?.version ?? "1.0.0"}
          </div>
        </div>
        <div className="mt-3 flex items-center justify-between px-1 text-[10px] text-[#66666d]">
          <span>{actionCount} preview actions left</span>
          <span className="grid size-6 place-items-center rounded-full border border-white/10 bg-white/[0.04] text-[#c5c5c8]">I</span>
        </div>
      </div>
    </aside>
  );
}

function MobileSessionList({
  view,
  onHome,
  onSelect,
}: {
  view: WorkspaceView;
  onHome: () => void;
  onSelect: (workflowId: WorkflowId) => void;
}) {
  return (
    <div className="flex gap-1 overflow-x-auto border-b border-white/10 bg-[#101011] p-2 lg:hidden" aria-label="Company OS navigation">
      <button
        type="button"
        aria-pressed={view === "home"}
        onClick={onHome}
        className={cn(
          "flex shrink-0 items-center gap-2 rounded-md px-2.5 py-2 text-[11px] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-orange-400",
          view === "home" ? "bg-white/[0.09] text-[#f3f3f4]" : "text-[#85858b] hover:bg-white/[0.05]",
        )}
      >
        <LayoutDashboard className={cn("size-3.5", view === "home" ? "text-orange-300" : "text-[#68686e]")} aria-hidden="true" />
        Home
      </button>
      {WORKFLOWS.map((workflow) => {
        const Icon = workflow.icon;
        const selected = workflow.id === view;
        return (
          <button
            key={workflow.id}
            type="button"
            aria-pressed={selected}
            onClick={() => onSelect(workflow.id)}
            className={cn(
              "flex shrink-0 items-center gap-2 rounded-md px-2.5 py-2 text-[11px] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-orange-400",
              selected ? "bg-white/[0.09] text-[#f3f3f4]" : "text-[#85858b] hover:bg-white/[0.05]",
            )}
          >
            <Icon className={cn("size-3.5", selected ? "text-orange-300" : "text-[#68686e]")} aria-hidden="true" />
            {workflow.kind}
          </button>
        );
      })}
    </div>
  );
}

function HomeView({
  company,
  pack,
  actionCount,
  onSelect,
}: {
  company: DemoSession["company"];
  pack: DemoSession["pack"];
  actionCount: number;
  onSelect: (workflowId: WorkflowId) => void;
}) {
  const companyName = company?.displayName ?? "Company OS Investor Sandbox";
  const vertical = company?.vertical ?? "property-management";
  const documentStyle = company?.documentStyle ?? "Velora Core adapted";

  return (
    <div id="home" className="mx-auto w-full max-w-[1220px] px-4 py-6 sm:px-8 sm:py-8">
      <section className="grid gap-6 border-b border-white/10 pb-7 md:grid-cols-[minmax(0,1fr)_280px] md:items-end" aria-labelledby="home-heading">
        <div className="min-w-0">
          <MonoLabel className="text-orange-300">Company OS / Home</MonoLabel>
          <h1 id="home-heading" className="mt-3 max-w-[760px] text-balance font-serif text-3xl leading-[1.02] text-[#f2f2f3] sm:text-4xl">
            Turn everyday requests into work your team can trust.
          </h1>
          <p className="mt-4 max-w-[680px] text-pretty text-[14px] leading-6 text-[#a4a4aa]">
            Company OS is the desktop layer between where work arrives and where it gets done. It remembers how this company works, prepares the next useful step, and keeps a person in control.
          </p>
          <div className="mt-5 flex flex-wrap items-center gap-2 text-[10px] text-[#8f8f96]">
            <span className="inline-flex items-center gap-1.5 rounded-md border border-orange-400/20 bg-orange-400/[0.07] px-2.5 py-1.5 text-orange-200">
              <Sparkles className="size-3" aria-hidden="true" />
              Company-aware by default
            </span>
            <span className="inline-flex items-center gap-1.5 rounded-md border border-white/10 bg-white/[0.04] px-2.5 py-1.5">
              <MessageSquareText className="size-3" aria-hidden="true" />
              Model and harness can change
            </span>
          </div>
          <div className="mt-5 border-l border-orange-400/50 pl-3" aria-label="Example Company OS transformation">
            <div className="flex flex-wrap items-center gap-x-2 gap-y-1 font-mono text-[9px] uppercase text-[#77777e]">
              <span className="text-orange-300">Example from the inbox</span>
              <span className="size-1 rounded-full bg-[#54545b]" aria-hidden="true" />
              <span>Resident email</span>
            </div>
            <div className="mt-2 flex flex-wrap items-center gap-2 text-[11px] text-[#c9c9cd]">
              <span>“There is a strong odour near the waste chute.”</span>
              <ArrowRight className="size-3.5 text-orange-300" aria-hidden="true" />
              <span className="font-medium text-emerald-200">Owned maintenance action</span>
            </div>
          </div>
        </div>

        <section className="rounded-xl border border-white/10 bg-[#111113] p-4" aria-label="Active company context">
          <div className="flex items-start justify-between gap-3">
            <MonoLabel>Active company</MonoLabel>
            <span className="inline-flex items-center gap-1.5 font-mono text-[9px] uppercase text-emerald-300">
              <StatusDot tone="green" /> Ready
            </span>
          </div>
          <div className="mt-4 flex items-center gap-3">
            <div className="grid size-9 shrink-0 place-items-center rounded-lg bg-orange-400 text-[13px] font-semibold text-[#17100a]" aria-hidden="true">V</div>
            <div className="min-w-0">
              <div className="truncate text-[13px] font-medium text-[#e9e9eb]">{companyName}</div>
              <div className="mt-1 text-[10px] text-[#77777d]">{vertical} · {company?.locale ?? "fr-CA"}</div>
            </div>
          </div>
          <dl className="mt-4 grid grid-cols-2 divide-x divide-white/[0.08] border-t border-white/[0.08] pt-3">
            <div className="pr-3">
              <dt className="font-mono text-[9px] uppercase text-[#65656c]">Operating pack</dt>
              <dd className="mt-1 truncate text-[10px] text-[#b5b5ba]">{pack?.displayName ?? "Property management"}</dd>
            </div>
            <div className="pl-3">
              <dt className="font-mono text-[9px] uppercase text-[#65656c]">Document standard</dt>
              <dd className="mt-1 truncate text-[10px] text-[#b5b5ba]">{documentStyle}</dd>
            </div>
          </dl>
        </section>
      </section>

      <section className="mt-6 overflow-hidden rounded-xl border border-white/10 bg-[#111113]" aria-labelledby="loop-heading">
        <div className="flex flex-col gap-2 border-b border-white/[0.08] px-4 py-4 sm:flex-row sm:items-end sm:justify-between sm:px-5">
          <div>
            <MonoLabel className="text-orange-300">The Company OS loop</MonoLabel>
            <h2 id="loop-heading" className="mt-1.5 text-[15px] font-medium text-[#e1e1e4]">One request. One accountable outcome.</h2>
          </div>
          <span className="font-mono text-[9px] uppercase text-[#6e6e75]">The operating model stays the same across industries</span>
        </div>
        <ol className="grid gap-px bg-white/[0.07] sm:grid-cols-2 xl:grid-cols-4">
          {HOME_STEPS.map((step) => {
            const Icon = step.icon;
            return (
              <li key={step.number} className="bg-[#111113] px-4 py-4 sm:px-5">
                <div className="flex items-center justify-between gap-3">
                  <span className="font-mono text-[10px] text-orange-300">{step.number}</span>
                  <Icon className="size-4 text-[#77777e]" strokeWidth={1.6} aria-hidden="true" />
                </div>
                <div className="mt-4 text-[12px] font-medium text-[#d9d9dc]">{step.title}</div>
                <p className="mt-1.5 max-w-[15rem] text-pretty text-[11px] leading-5 text-[#7c7c83]">{step.detail}</p>
              </li>
            );
          })}
        </ol>
        <div className="flex items-start gap-2.5 border-t border-white/[0.08] px-4 py-3.5 text-[11px] leading-5 text-[#a4a4aa] sm:px-5">
          <ShieldCheck className="mt-0.5 size-3.5 shrink-0 text-emerald-300" aria-hidden="true" />
          <p className="text-pretty"><span className="font-medium text-[#d8d8db]">The AI proposes.</span> Company OS supplies the company context, permissions, workflow rules, approvals, evidence, and record of what happened.</p>
        </div>
      </section>

      <div className="mt-6 grid gap-6 xl:grid-cols-[minmax(0,1fr)_310px] xl:items-start">
        <section className="overflow-hidden rounded-xl border border-white/10 bg-[#111113]" aria-labelledby="requests-heading">
          <div className="flex flex-col gap-2 border-b border-white/[0.08] px-4 py-4 sm:flex-row sm:items-end sm:justify-between sm:px-5">
            <div>
              <MonoLabel className="text-orange-300">Try the workspace</MonoLabel>
              <h2 id="requests-heading" className="mt-1.5 text-[15px] font-medium text-[#e1e1e4]">Pick a request that normally gets lost.</h2>
              <p className="mt-1.5 max-w-xl text-pretty text-[11px] leading-5 text-[#7c7c83]">Each example starts with ordinary company work and ends with something a person can review.</p>
            </div>
            <span className="shrink-0 font-mono text-[9px] uppercase text-[#6e6e75]">{actionCount > 0 ? `${actionCount} preview runs available` : "Preview runs used"}</span>
          </div>
          <div className="divide-y divide-white/[0.08]">
            {INTAKE_ITEMS.map((item) => {
              const Icon = item.icon;
              return (
                <button
                  key={item.workflowId}
                  type="button"
                  onClick={() => onSelect(item.workflowId)}
                  className="group flex w-full items-start gap-3 px-4 py-4 text-left transition-colors hover:bg-white/[0.035] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-orange-400 sm:px-5"
                >
                  <div className="grid size-8 shrink-0 place-items-center rounded-lg border border-white/10 bg-white/[0.04] text-[#9a9aa0] group-hover:border-orange-400/30 group-hover:text-orange-200">
                    <Icon className="size-4" strokeWidth={1.6} aria-hidden="true" />
                  </div>
                  <div className="min-w-0 flex-1">
                    <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
                      <span className="font-mono text-[9px] uppercase text-orange-300">{item.channel}</span>
                      <span className="size-1 rounded-full bg-[#54545b]" aria-hidden="true" />
                      <span className="text-[10px] text-[#707077]">{item.source}</span>
                    </div>
                    <div className="mt-2 text-[13px] font-medium leading-5 text-[#e1e1e4]">“{item.title}”</div>
                    <p className="mt-1 text-pretty text-[11px] leading-5 text-[#85858b]">{item.description}</p>
                    <div className="mt-3 flex flex-wrap items-center gap-2 text-[10px]">
                      <span className="inline-flex items-center gap-1.5 rounded-md border border-emerald-400/20 bg-emerald-400/[0.06] px-2 py-1 text-emerald-200">
                        <ArrowRight className="size-3" aria-hidden="true" />
                        {item.outputLabel}
                      </span>
                      <span className="inline-flex items-center gap-1 text-[#77777e] group-hover:text-[#c7c7ca]">
                        Open guided run <ArrowUpRight className="size-3" aria-hidden="true" />
                      </span>
                    </div>
                  </div>
                </button>
              );
            })}
          </div>
        </section>

        <div className="space-y-6">
          <section className="rounded-xl border border-white/10 bg-[#111113] p-4 sm:p-5" aria-labelledby="runtime-heading">
            <div className="flex items-center justify-between gap-3">
              <MonoLabel className="text-orange-300">Runtime boundary</MonoLabel>
              <LockKeyhole className="size-3.5 text-[#77777e]" aria-hidden="true" />
            </div>
            <h2 id="runtime-heading" className="mt-2 text-[15px] font-medium text-[#e1e1e4]">Swap the model. Keep the company system.</h2>
            <p className="mt-2 text-pretty text-[11px] leading-5 text-[#85858b]">Company OS is not tied to one model, vendor, or harness. The runtime can change without losing the company’s way of working.</p>
            <dl className="mt-4 divide-y divide-white/[0.08] border-y border-white/[0.08]">
              <div className="flex items-center justify-between gap-3 py-2.5 text-[10px]"><dt className="text-[#797980]">Company memory & rules</dt><dd className="font-medium text-[#d0d0d4]">Company OS</dd></div>
              <div className="flex items-center justify-between gap-3 py-2.5 text-[10px]"><dt className="text-[#797980]">AI model / harness</dt><dd className="font-medium text-orange-200">Replaceable</dd></div>
              <div className="flex items-center justify-between gap-3 py-2.5 text-[10px]"><dt className="text-[#797980]">Permissions & approvals</dt><dd className="font-medium text-[#d0d0d4]">Company OS</dd></div>
              <div className="flex items-center justify-between gap-3 py-2.5 text-[10px]"><dt className="text-[#797980]">Evidence & receipt</dt><dd className="font-medium text-[#d0d0d4]">Company OS</dd></div>
            </dl>
          </section>

          <section className="rounded-xl border border-white/10 bg-[#111113] p-4 sm:p-5" aria-labelledby="preview-heading">
            <div className="flex items-center gap-2">
              <StatusDot tone="green" />
              <MonoLabel className="text-emerald-300">Safe preview</MonoLabel>
            </div>
            <h2 id="preview-heading" className="mt-2 text-[15px] font-medium text-[#e1e1e4]">See the result before it can affect the outside world.</h2>
            <p className="mt-2 text-pretty text-[11px] leading-5 text-[#85858b]">This investor workspace uses synthetic inputs. It prepares the work, shows its evidence, and stops at the human review boundary.</p>
            <div className="mt-4 flex items-center justify-between border-t border-white/[0.08] pt-3 text-[10px]">
              <span className="text-[#77777e]">Actions remaining</span>
              <span className="font-mono tabular-nums text-[#d5d5d8]">{actionCount}</span>
            </div>
          </section>
        </div>
      </div>
    </div>
  );
}

function FlowBar({ state }: { state: RunState }) {
  return (
    <ol className="grid grid-cols-4 gap-1 rounded-lg border border-white/10 bg-[#111113] p-1.5" aria-label="Company OS work flow">
      {FLOW_STEPS.map((step, index) => {
        const status = stepState(index, state);
        return (
          <li
            key={step.label}
            className={cn("flex min-w-0 items-center gap-2 rounded-md px-2 py-2", status === "current" && "bg-white/[0.07]")}
          >
            <span
              className={cn(
                "grid size-5 shrink-0 place-items-center rounded-full border font-mono text-[9px]",
                status === "done" && "border-emerald-400/60 bg-emerald-400/10 text-emerald-300",
                status === "current" && "border-orange-400 bg-orange-400 text-[#1a110b]",
                status === "pending" && "border-white/10 text-[#616168]",
              )}
            >
              {status === "done" ? <Check className="size-3" aria-hidden="true" /> : index + 1}
            </span>
            <span className="min-w-0">
              <span className={cn("block truncate text-[10px] font-medium", status === "pending" ? "text-[#73737a]" : "text-[#d8d8db]")}>
                {step.label}
              </span>
              <span className="mt-0.5 block truncate text-[9px] text-[#66666d]">
                {status === "current" && state === "running" ? "Working…" : step.short}
              </span>
            </span>
          </li>
        );
      })}
    </ol>
  );
}

function OperatingModel() {
  return (
    <section className="mt-5 overflow-hidden rounded-xl border border-white/10 bg-[#111113]" aria-labelledby="operating-model-heading">
      <div className="flex flex-col gap-2 border-b border-white/[0.08] px-4 py-3 sm:flex-row sm:items-center sm:justify-between">
        <div>
          <MonoLabel className="text-orange-300">The product in one run</MonoLabel>
          <h2 id="operating-model-heading" className="mt-1 text-[12px] font-medium text-[#e0e0e3]">
            The operating layer between a request and the action.
          </h2>
          <p className="mt-1 max-w-3xl text-pretty text-[10px] leading-4 text-[#85858b]">
            Company OS receives work from email, meetings, forms, and files; applies the company’s memory and rules; then creates or routes the next step.
          </p>
        </div>
        <span className="font-mono text-[9px] uppercase text-[#696970]">This preview stops before external action</span>
      </div>
      <div className="grid gap-px bg-white/[0.07] sm:grid-cols-3">
        <div className="bg-[#111113] px-4 py-3">
          <div className="font-mono text-[9px] text-orange-300">01 · Intake</div>
          <div className="mt-1 text-[11px] font-medium text-[#d9d9dc]">Read the work</div>
          <p className="mt-1 text-pretty text-[10px] leading-4 text-[#77777e]">An email, meeting, form, file, or message becomes a structured request.</p>
        </div>
        <div className="bg-[#111113] px-4 py-3">
          <div className="font-mono text-[9px] text-orange-300">02 · Operate</div>
          <div className="mt-1 text-[11px] font-medium text-[#d9d9dc]">Execute the playbook</div>
          <p className="mt-1 text-pretty text-[10px] leading-4 text-[#77777e]">The right agent and workflow use company context to produce an artifact or assigned action.</p>
        </div>
        <div className="bg-[#111113] px-4 py-3">
          <div className="font-mono text-[9px] text-orange-300">03 · Govern</div>
          <div className="mt-1 text-[11px] font-medium text-[#d9d9dc]">Keep humans in charge</div>
          <p className="mt-1 text-pretty text-[10px] leading-4 text-[#77777e]">Approvals, evidence, commitments, and external actions stay explicit and accountable.</p>
        </div>
      </div>
    </section>
  );
}

function TraceMark({ state }: { state: StepState }) {
  return (
    <span
      className={cn(
        "grid size-5 shrink-0 place-items-center rounded-full border",
        state === "done" && "border-emerald-400/60 bg-emerald-400/10 text-emerald-300",
        state === "current" && "border-orange-400/70 bg-orange-400/10 text-orange-300",
        state === "pending" && "border-white/10 text-[#55555c]",
      )}
    >
      {state === "done" ? <Check className="size-3" aria-hidden="true" /> : state === "current" ? <span className="size-1.5 rounded-full bg-orange-300" aria-hidden="true" /> : null}
    </span>
  );
}

function ExecutionTrace({ workflow, state, result }: { workflow: Workflow; state: RunState; result: DemoAction | null }) {
  const statuses: StepState[] =
    state === "complete" ? ["done", "done", "done", "current"] : state === "running" ? ["done", "done", "current", "pending"] : ["current", "pending", "pending", "pending"];
  const rows = [
    {
      label: "Request accepted",
      detail: state === "ready" ? "Ready to route this request through Company OS." : "Synthetic request entered the work queue.",
    },
    {
      label: "Company context resolved",
      detail: "Identity, locale, pack, and document style selected for this run.",
    },
    {
      label: "Workflow prepared",
      detail: state === "running" ? `Preparing ${workflow.routeLabel}…` : state === "complete" ? `${workflow.outputLabel} is ready.` : "The workflow will create the useful work product.",
    },
    {
      label: "Human review boundary",
      detail: result?.receipt?.policy ?? "The preview stops here. Nothing is sent or changed.",
    },
  ];

  return (
    <section className="mt-5 overflow-hidden rounded-xl border border-white/10 bg-[#111113]" aria-labelledby="trace-heading">
      <div className="flex items-center justify-between border-b border-white/[0.08] px-4 py-3">
        <div className="flex items-center gap-2">
          <WorkflowIcon className="size-3.5 text-[#98989e]" aria-hidden="true" />
          <h2 id="trace-heading" className="text-[11px] font-medium text-[#d5d5d8]">Execution trace</h2>
        </div>
        <span className="font-mono text-[9px] uppercase text-[#696970]">4 stages</span>
      </div>
      <ol className="divide-y divide-white/[0.06]">
        {rows.map((row, index) => (
          <li key={row.label} className="flex gap-3 px-4 py-3">
            <TraceMark state={statuses[index]} />
            <div className="min-w-0">
              <div className={cn("text-[11px] font-medium", statuses[index] === "pending" ? "text-[#77777e]" : "text-[#d9d9dc")}>{row.label}</div>
              <div className="mt-1 text-pretty text-[10px] leading-4 text-[#77777e]">{row.detail}</div>
            </div>
          </li>
        ))}
      </ol>
      <div className="flex items-center gap-2 border-t border-white/[0.08] px-4 py-3 text-[10px] text-emerald-300">
        <ShieldCheck className="size-3.5" aria-hidden="true" />
        <span>{state === "complete" ? `Receipt recorded${result?.receipt?.actionNumber ? ` · #${result.receipt.actionNumber}` : ""}` : "Governed preview lane"}</span>
      </div>
    </section>
  );
}

function ContextChips({ company, pack, workflow }: { company: DemoSession["company"]; pack: DemoSession["pack"]; workflow: Workflow }) {
  return (
    <div className="mt-4 flex flex-wrap gap-2">
      <span className="inline-flex items-center gap-1.5 rounded-md border border-white/10 bg-white/[0.04] px-2 py-1.5 text-[10px] text-[#a7a7ad]">
        <Database className="size-3" aria-hidden="true" />
        {company?.displayName ?? "Company OS Investor Sandbox"}
      </span>
      <span className="inline-flex items-center gap-1.5 rounded-md border border-white/10 bg-white/[0.04] px-2 py-1.5 text-[10px] text-[#a7a7ad]">
        <WorkflowIcon className="size-3" aria-hidden="true" />
        {pack?.displayName ?? "Property management pack"}
      </span>
      <span className="inline-flex items-center gap-1.5 rounded-md border border-orange-400/20 bg-orange-400/[0.07] px-2 py-1.5 text-[10px] text-orange-200">
        <LockKeyhole className="size-3" aria-hidden="true" />
        Review required
      </span>
      <span className="sr-only">Selected workflow: {workflow.routeLabel}</span>
    </div>
  );
}

function PreflightCard({ workflow, actionCount, onRun, running }: { workflow: Workflow; actionCount: number; onRun: () => void; running: boolean }) {
  return (
    <section className="mt-5 rounded-xl border border-white/10 bg-[#111113] p-4" aria-labelledby="preflight-heading">
      <div className="flex items-start gap-3">
        <div className="grid size-7 shrink-0 place-items-center rounded-md bg-orange-400/10 text-orange-300">
          <Sparkles className="size-3.5" aria-hidden="true" />
        </div>
        <div className="min-w-0 flex-1">
          <h2 id="preflight-heading" className="text-[12px] font-medium text-[#e0e0e3]">Ready to run this request</h2>
          <p className="mt-1 text-pretty text-[10px] leading-4 text-[#85858b]">
            Company OS will prepare a {workflow.outputLabel.toLowerCase()}, record the evidence, and stop before any external action.
          </p>
        </div>
      </div>
      <div className="mt-4 flex flex-col gap-3 border-t border-white/[0.08] pt-3 sm:flex-row sm:items-center sm:justify-between">
        <div className="flex items-center gap-2 text-[10px] text-[#77777e]">
          <ShieldCheck className="size-3.5 text-emerald-300" aria-hidden="true" />
          Synthetic preview · {actionCount} actions left
        </div>
        <Button
          type="button"
          onClick={onRun}
          disabled={running || actionCount <= 0}
          className="h-8 rounded-md bg-[#f2f2f2] px-3 text-[11px] font-medium text-[#171719] hover:bg-white focus-visible:ring-orange-400"
        >
          {running ? "Running…" : "Run preview"}
          <ArrowRight className="size-3.5" aria-hidden="true" />
        </Button>
      </div>
    </section>
  );
}

function ArtifactPreview({ workflow, result, onDownload }: { workflow: Workflow; result: DemoAction; onDownload: () => void }) {
  const output = result.output;
  const documentSections = outputList(output, "sections");
  const decisions = outputList(output, "decisions");
  const commitments = outputList(output, "commitments");

  return (
    <section className="mt-5 overflow-hidden rounded-xl border border-white/10 bg-[#111113]" aria-labelledby="artifact-heading">
      <div className="flex flex-col gap-3 border-b border-white/[0.08] px-4 py-3 sm:flex-row sm:items-center sm:justify-between">
        <div className="flex min-w-0 items-center gap-2.5">
          <div className="grid size-7 shrink-0 place-items-center rounded-md border border-white/10 bg-white/[0.04] text-[#a8a8ae]">
            <FileCheck2 className="size-3.5" aria-hidden="true" />
          </div>
          <div className="min-w-0">
            <MonoLabel>Artifact returned</MonoLabel>
            <h2 id="artifact-heading" className="mt-1 truncate text-[12px] font-medium text-[#e3e3e5]">{workflow.outputLabel}</h2>
          </div>
        </div>
        {result.downloadText ? (
          <Button
            type="button"
            variant="outline"
            size="sm"
            onClick={onDownload}
            className="h-7 rounded-md border-white/10 bg-transparent px-2.5 text-[10px] text-[#c4c4c8] hover:bg-white/[0.06] hover:text-white"
          >
            <ArrowDownToLine className="size-3" aria-hidden="true" />
            Download preview
          </Button>
        ) : null}
      </div>

      <div className="p-3 sm:p-4">
        <div className="rounded-lg border border-[#dcdad4] bg-[#f8f7f3] p-5 text-[#191918] shadow-sm sm:p-6">
          <div className="flex items-start justify-between gap-4 border-b border-[#dedcd6] pb-4">
            <div>
              <div className="font-mono text-[9px] uppercase text-[#6d6a63]">Gestion Velora</div>
              <div className="mt-1 text-[10px] text-[#77736b]">Velora immobilier inc.</div>
            </div>
            <div className="rounded-md border border-[#e0a53b] bg-[#fff3d8] px-2 py-1 font-mono text-[9px] uppercase text-[#9a6200]">Draft</div>
          </div>

          {workflow.id === "prepare_document" ? (
            <>
              <h3 className="mt-5 max-w-lg text-balance font-serif text-2xl leading-tight text-[#171715]">
                {outputString(output, "documentType", "Procès-verbal — conseil d’administration")}
              </h3>
              <div className="mt-5 grid gap-2 border-t border-[#dedcd6] pt-4 sm:grid-cols-2">
                {(documentSections.length > 0 ? documentSections : ["Attendance", "Agenda", "Decisions", "Commitments"]).map((section) => (
                  <div key={section} className="flex items-center gap-2 text-[10px] text-[#5e5b55]">
                    <Check className="size-3 text-[#398c50]" aria-hidden="true" />
                    {section}
                  </div>
                ))}
              </div>
            </>
          ) : null}

          {workflow.id === "prepare_invoice" ? (
            <>
              <div className="mt-5 flex items-end justify-between gap-4">
                <h3 className="text-balance font-serif text-2xl leading-tight text-[#171715]">Service invoice</h3>
                <div className="text-right">
                  <div className="font-mono text-[9px] uppercase text-[#77736b]">Amount</div>
                  <div className="mt-1 font-serif text-2xl text-[#b26600]">{outputString(output, "amount", "$1,250.00")}</div>
                </div>
              </div>
              <div className="mt-5 border-y border-[#dedcd6] py-3 text-[10px] text-[#5e5b55]">
                <div className="flex justify-between gap-4"><span>Property management services</span><span>{outputString(output, "amount", "$1,250.00")}</span></div>
                <div className="mt-2 flex justify-between gap-4 font-medium text-[#252421]"><span>Total</span><span>{outputString(output, "amount", "$1,250.00")}</span></div>
              </div>
              <div className="mt-4 text-[10px] text-[#77736b]">Human approval required before sending.</div>
            </>
          ) : null}

          {workflow.id === "route_maintenance_request" ? (
            <>
              <div className="mt-5 flex items-start justify-between gap-4">
                <div>
                  <div className="font-mono text-[9px] uppercase text-[#77736b]">Operations brief</div>
                  <h3 className="mt-2 text-balance font-serif text-2xl leading-tight text-[#171715]">{outputString(output, "request", "Waste-chute odour reported")}</h3>
                </div>
                <div className="rounded-md border border-[#e0a53b] bg-[#fff3d8] px-2 py-1 font-mono text-[9px] uppercase text-[#9a6200]">{outputString(output, "priority", "Medium")}</div>
              </div>
              <div className="mt-5 border-t border-[#dedcd6] pt-4">
                <div className="font-mono text-[9px] uppercase text-[#77736b]">Next owner</div>
                <div className="mt-1 text-[11px] text-[#4d4b46]">{outputString(output, "nextOwner", "Property operations")}</div>
              </div>
              <div className="mt-4 space-y-2">
                {outputList(output, "nextSteps").map((step, index) => (
                  <div key={step} className="flex items-start gap-2 text-[10px] text-[#5e5b55]"><span className="font-mono text-[9px] text-[#b26600]">{String(index + 1).padStart(2, "0")}</span>{step}</div>
                ))}
              </div>
            </>
          ) : null}

          {workflow.id === "summarize_meeting" ? (
            <>
              <h3 className="mt-5 text-balance font-serif text-2xl leading-tight text-[#171715]">{outputString(output, "meeting", "Synthetic board meeting")}</h3>
              <div className="mt-5 grid gap-5 border-t border-[#dedcd6] pt-4 sm:grid-cols-2">
                <div>
                  <div className="font-mono text-[9px] uppercase text-[#77736b]">Decisions</div>
                  <div className="mt-3 space-y-2">{decisions.map((item) => <div key={item} className="flex items-start gap-2 text-[10px] text-[#5e5b55]"><Check className="mt-0.5 size-3 text-[#398c50]" aria-hidden="true" />{item}</div>)}</div>
                </div>
                <div>
                  <div className="font-mono text-[9px] uppercase text-[#77736b]">Commitments</div>
                  <div className="mt-3 space-y-2">{commitments.map((item) => <div key={item} className="flex items-start gap-2 text-[10px] text-[#5e5b55]"><Check className="mt-0.5 size-3 text-[#398c50]" aria-hidden="true" />{item}</div>)}</div>
                </div>
              </div>
            </>
          ) : null}

          <div className="mt-5 border-t border-[#dedcd6] pt-3 text-[10px] text-[#77736b]">
            {outputString(output, "format", workflow.id === "prepare_document" ? "Velora Core adapted" : "Company OS reference format")} · {outputString(output, "status", "Draft preview — no external effect")}
          </div>
        </div>
      </div>
    </section>
  );
}

function Inspector({ company, pack, workflow, result }: { company: DemoSession["company"]; pack: DemoSession["pack"]; workflow: Workflow; result: DemoAction | null }) {
  const evidence = result?.receipt?.evidence ?? [];
  return (
    <aside className="space-y-3 xl:sticky xl:top-5" aria-label="Run inspector">
      <section id="memory" className="rounded-xl border border-white/10 bg-[#111113] p-4">
        <div className="flex items-center justify-between">
          <MonoLabel>Context used by this run</MonoLabel>
          <Database className="size-3.5 text-[#77777e]" aria-hidden="true" />
        </div>
        <dl className="mt-4 divide-y divide-white/[0.07]">
          <div className="py-3 first:pt-0">
            <dt className="text-[10px] text-[#6f6f76]">Company</dt>
            <dd className="mt-1 truncate text-[11px] text-[#d3d3d7]">{company?.displayName ?? "Company OS Investor Sandbox"}</dd>
            <dd className="mt-1 text-[10px] text-[#77777e]">{company?.vertical ?? "property-management"} · {company?.locale ?? "fr-CA"}</dd>
          </div>
          <div className="py-3">
            <dt className="text-[10px] text-[#6f6f76]">Pack selected</dt>
            <dd className="mt-1 text-[11px] text-[#d3d3d7]">{pack?.displayName ?? "Property management reference pack"}</dd>
            <dd className="mt-1 text-[10px] text-[#77777e]">v{pack?.version ?? "1.0.0"} · {company?.documentStyle ?? "Velora Core adapted"}</dd>
          </div>
          <div className="py-3 last:pb-0">
            <dt className="text-[10px] text-[#6f6f76]">Workflow route</dt>
            <dd className="mt-1 text-[11px] text-[#d3d3d7]">{workflow.routeLabel}</dd>
            <dd className="mt-1 truncate text-[10px] text-[#77777e]">Source · {workflow.source}</dd>
          </div>
        </dl>
      </section>

      <section id="approval" className="rounded-xl border border-orange-400/20 bg-orange-400/[0.05] p-4">
        <div className="flex items-center gap-2 text-orange-200">
          <LockKeyhole className="size-3.5" aria-hidden="true" />
          <MonoLabel className="text-orange-200">Approval boundary</MonoLabel>
        </div>
        <p className="mt-3 text-pretty text-[10px] leading-4 text-[#b7a998]">
          The model may propose the work. Company OS controls whether anything can be sent, paid, or changed.
        </p>
        <div className="mt-3 flex items-center gap-2 border-t border-orange-400/15 pt-3 text-[10px] text-emerald-300">
          <Check className="size-3.5" aria-hidden="true" />
          No external effect permitted
        </div>
      </section>

      <section className="rounded-xl border border-white/10 bg-[#111113] p-4">
        <div className="flex items-center justify-between">
          <MonoLabel>Evidence</MonoLabel>
          <FileCheck2 className="size-3.5 text-[#77777e]" aria-hidden="true" />
        </div>
        {evidence.length > 0 ? (
          <div className="mt-3 space-y-2.5">
            {evidence.map((item, index) => (
              <div key={`${item.label ?? "evidence"}-${index}`} className="flex items-start gap-2 text-[10px] leading-4 text-[#a8a8ae]">
                <Check className="mt-0.5 size-3 shrink-0 text-emerald-300" aria-hidden="true" />
                <span>{item.label ?? "Synthetic fixture"}{item.verified ? " · verified" : ""}</span>
              </div>
            ))}
          </div>
        ) : (
          <p className="mt-3 text-pretty text-[10px] leading-4 text-[#77777e]">Evidence and a receipt appear here after the run.</p>
        )}
        {result ? <div className="mt-3 border-t border-white/[0.07] pt-3 font-mono text-[9px] text-[#68686e]">Receipt #{result.receipt?.actionNumber ?? "—"}</div> : null}
      </section>
    </aside>
  );
}

export function InvestorDemoWorkspace() {
  const [session, setSession] = useState<DemoSession | null>(null);
  const [result, setResult] = useState<DemoAction | null>(null);
  const [view, setView] = useState<WorkspaceView>("home");
  const [runState, setRunState] = useState<RunState>("ready");
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const contentRef = useRef<HTMLDivElement>(null);

  const loadSession = useCallback(async () => {
    try {
      const response = await fetch("/api/investor-demo/session", { cache: "no-store" });
      const payload: JsonValue = await response.json().catch(() => null);
      if (!response.ok) {
        setError(errorMessage(payload, "This demo session is no longer active."));
        setSession(null);
        return;
      }
      const parsed = parseDemoSession(payload);
      if (!parsed) {
        setError("Company OS returned an invalid walkthrough session.");
        setSession(null);
        return;
      }
      setSession(parsed);
      setError(null);
    } catch {
      setError("The investor walkthrough is temporarily unavailable.");
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void loadSession();
    const interval = window.setInterval(() => void loadSession(), 30_000);
    return () => window.clearInterval(interval);
  }, [loadSession]);

  useEffect(() => {
    const hash = window.location.hash.slice(1);
    if (isWorkflowId(hash)) setView(hash);
  }, []);

  const selectedWorkflow = view === "home" ? "prepare_document" : view;
  const workflow = useMemo(() => WORKFLOWS.find((item) => item.id === selectedWorkflow) ?? WORKFLOWS[0], [selectedWorkflow]);
  const selectedResult = view !== "home" && result?.workflowId === workflow.id ? result : null;
  const actionCount = session?.actionsRemaining ?? 0;
  const company = session?.company;
  const pack = session?.pack;

  function selectHome() {
    setView("home");
    setResult(null);
    setRunState("ready");
    setError(null);
    contentRef.current?.scrollTo({ top: 0, behavior: "auto" });
    window.history.replaceState(null, "", "/investor-demo/workspace");
  }

  function selectWorkflow(workflowId: WorkflowId) {
    setView(workflowId);
    setResult(null);
    setRunState("ready");
    setError(null);
    contentRef.current?.scrollTo({ top: 0, behavior: "auto" });
    window.history.replaceState(null, "", `#${workflowId}`);
  }

  async function runWorkflow() {
    const startedAt = Date.now();
    setRunState("running");
    setResult(null);
    setError(null);
    try {
      const response = await fetch("/api/investor-demo/action", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ workflowId: workflow.id }),
      });
      const payload: JsonValue = await response.json().catch(() => null);
      if (!response.ok) {
        setError(errorMessage(payload, "That walkthrough request could not be completed."));
        setRunState("ready");
        if (response.status === 401) setSession(null);
        return;
      }
      const parsed = parseDemoAction(payload);
      if (!parsed) {
        setError("Company OS returned an invalid walkthrough result.");
        setRunState("ready");
        return;
      }
      const minimumRunTime = 800;
      const remainingRunTime = Math.max(0, minimumRunTime - (Date.now() - startedAt));
      if (remainingRunTime > 0) {
        await new Promise<void>((resolve) => window.setTimeout(resolve, remainingRunTime));
      }
      setResult(parsed);
      setRunState("complete");
      await loadSession();
    } catch {
      setError("The investor walkthrough is temporarily unavailable.");
      setRunState("ready");
    }
  }

  function downloadResult() {
    const text = selectedResult?.downloadText;
    if (!text) return;
    const filename = `${workflow.id.replaceAll("_", "-")}-company-os-preview.txt`;
    const url = URL.createObjectURL(new Blob([text], { type: "text/plain;charset=utf-8" }));
    const anchor = document.createElement("a");
    anchor.href = url;
    anchor.download = filename;
    document.body.appendChild(anchor);
    anchor.click();
    anchor.remove();
    URL.revokeObjectURL(url);
  }

  if (loading) {
    return (
      <main className="min-h-dvh bg-[#0b0b0c] p-4 text-[#ededed] sm:p-6" style={{ colorScheme: "dark" }}>
        <div className="mx-auto max-w-[1200px]">
          <div className="h-8 w-36 rounded-md bg-white/[0.08]" />
          <div className="mt-10 h-4 w-52 rounded bg-white/[0.08]" />
          <div className="mt-3 h-3 w-full max-w-lg rounded bg-white/[0.05]" />
          <div className="mt-8 h-[520px] rounded-xl border border-white/10 bg-[#111113]" />
        </div>
      </main>
    );
  }

  if (!session) {
    return (
      <main className="flex min-h-dvh items-center justify-center bg-[#0b0b0c] px-5 text-[#ededed]" style={{ colorScheme: "dark" }}>
        <section className="w-full max-w-md rounded-xl border border-white/10 bg-[#111113] p-6">
          <MonoLabel className="text-orange-300">Walkthrough unavailable</MonoLabel>
          <h1 className="mt-3 text-balance text-2xl font-semibold text-[#f3f3f4]">This invite needs attention.</h1>
          <p className="mt-3 text-pretty text-[12px] leading-5 text-[#99999f]">{error ?? "The session expired or was revoked."}</p>
          <a href="/investor-demo/accept" className="mt-6 inline-flex items-center gap-2 rounded-md bg-[#f2f2f2] px-3.5 py-2.5 text-[12px] font-medium text-[#171719] hover:bg-white focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-orange-400">
            Return to invite <ArrowRight className="size-3.5" aria-hidden="true" />
          </a>
        </section>
      </main>
    );
  }

  return (
    <main className="h-dvh min-h-dvh overflow-hidden bg-[#0b0b0c] text-[#ededed]" style={{ colorScheme: "dark" }}>
      <a href={view === "home" ? "#home" : "#work-session"} className="sr-only focus:not-sr-only focus:fixed focus:left-4 focus:top-4 focus:z-50 focus:rounded-md focus:bg-white focus:px-3 focus:py-2 focus:text-sm focus:text-black">
        Skip to main content
      </a>
      <div className="flex h-full min-h-0">
        <WorkspaceRail company={company} pack={pack} view={view} onHome={selectHome} onSelect={selectWorkflow} actionCount={actionCount} />

        <section className="flex min-h-0 min-w-0 flex-1 flex-col">
          <header className="flex min-h-[56px] items-center justify-between gap-4 border-b border-white/10 bg-[#0f0f10] px-4 sm:px-6">
            <div className="flex min-w-0 items-center gap-2 text-[11px] text-[#77777e]">
              <div className="grid size-6 place-items-center rounded-md bg-white text-[11px] font-semibold text-[#151516] lg:hidden" aria-hidden="true">✳</div>
              <span className="hidden sm:inline">Company OS desktop</span>
              <ChevronRight className="hidden size-3.5 text-[#55555c] sm:block" aria-hidden="true" />
              <span className="truncate font-medium text-[#c9c9cd]">{view === "home" ? "Home" : "Work session"}</span>
            </div>
            <div className="flex shrink-0 items-center gap-2.5">
              <span className="hidden items-center gap-2 font-mono text-[9px] uppercase text-[#707077] sm:flex"><StatusDot tone="green" /> Synthetic workspace</span>
              <span className="rounded-md border border-white/10 bg-white/[0.04] px-2.5 py-1.5 font-mono text-[10px] tabular-nums text-[#8b8b92]">{actionCount} actions left</span>
            </div>
          </header>

          <MobileSessionList view={view} onHome={selectHome} onSelect={selectWorkflow} />

          <div ref={contentRef} className="min-h-0 flex-1 overflow-y-auto">
            {error ? <div role="alert" className="mx-auto mt-5 w-full max-w-[1220px] px-4 sm:px-8"><div className="rounded-md border border-red-400/20 bg-red-400/[0.06] px-3 py-2.5 text-[11px] text-red-200">{error}</div></div> : null}

            {view === "home" ? (
              <HomeView company={company} pack={pack} actionCount={actionCount} onSelect={selectWorkflow} />
            ) : (
              <div id="work-session" className="mx-auto w-full max-w-[1220px] px-4 py-6 sm:px-8 sm:py-8">
                <div id="overview" className="flex flex-col justify-between gap-4 border-b border-white/10 pb-5 sm:flex-row sm:items-end">
                  <div className="min-w-0">
                    <MonoLabel className="text-orange-300">{workflow.kind} / work session</MonoLabel>
                    <h1 className="mt-2 text-balance text-xl font-semibold text-[#f2f2f3] sm:text-2xl">{workflow.title}</h1>
                    <p className="mt-2 max-w-2xl text-pretty text-[12px] leading-5 text-[#89898f]">{workflow.description}</p>
                  </div>
                  <StatusPill state={runState} />
                </div>

                <OperatingModel />

                <div className="mt-5 grid gap-6 xl:grid-cols-[minmax(0,760px)_272px] xl:items-start">
                  <div className="min-w-0">
                    <FlowBar state={runState} />

                    <div className="mt-7 space-y-8">
                      <div id="inbox" className="flex justify-end scroll-mt-6">
                        <div className="max-w-[680px]">
                          <div className="mb-2 flex items-center justify-end gap-2 font-mono text-[9px] uppercase text-[#68686e]">
                            <span>{workflow.requester}</span>
                            <span className="size-1 rounded-full bg-[#55555c]" aria-hidden="true" />
                            <span>Request</span>
                          </div>
                          <div className="rounded-2xl rounded-br-md border border-white/10 bg-[#1c1c1f] px-4 py-3.5 text-[13px] leading-6 text-[#e4e4e6] shadow-sm">
                            “{workflow.request}”
                          </div>
                          <div className="mt-2 text-right font-mono text-[9px] text-[#616168]">{workflow.source} · synthetic input</div>
                        </div>
                      </div>

                      <div className="flex gap-3">
                        <div className="grid size-7 shrink-0 place-items-center rounded-md bg-white text-[13px] font-semibold text-[#151516]" aria-hidden="true">✳</div>
                        <div className="min-w-0 flex-1">
                          <div className="flex flex-wrap items-center gap-2">
                            <span className="text-[12px] font-medium text-[#e1e1e4]">Company OS</span>
                            <span className="font-mono text-[9px] uppercase text-[#696970]">company-aware work system</span>
                          </div>
                          <p className="mt-2 max-w-[700px] text-pretty text-[13px] leading-6 text-[#c6c6ca]">
                            {runState === "running"
                              ? "I’m resolving the company context, selecting the workflow, and preparing the output."
                              : selectedResult
                                ? `Prepared a ${workflow.outputLabel.toLowerCase()} using the resolved company context. It is ready for a person to review; nothing was sent.`
                                : "I’m ready to turn this request into governed work."}
                          </p>
                          <ContextChips company={company} pack={pack} workflow={workflow} />
                          <ExecutionTrace workflow={workflow} state={runState} result={selectedResult} />
                          {selectedResult ? (
                            <ArtifactPreview workflow={workflow} result={selectedResult} onDownload={downloadResult} />
                          ) : (
                            <PreflightCard workflow={workflow} actionCount={actionCount} onRun={() => void runWorkflow()} running={runState === "running"} />
                          )}
                        </div>
                      </div>
                    </div>

                    <div className="mt-9 border-t border-white/10 pt-4 text-[10px] text-[#696970]">
                      Company OS decides what may happen next. This investor lane is preview-only.
                    </div>
                  </div>

                  <Inspector company={company} pack={pack} workflow={workflow} result={selectedResult} />
                </div>
              </div>
            )}
          </div>

          {view === "home" ? (
            <div className="border-t border-white/10 bg-[#0b0b0c] px-4 pb-[calc(14px+env(safe-area-inset-bottom))] pt-3 sm:px-8">
              <div className="mx-auto flex max-w-[980px] flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
                <div className="min-w-0">
                  <MonoLabel className="text-orange-300">Your next step</MonoLabel>
                  <p className="mt-1 text-[11px] text-[#96969d]">Choose an example above to open a guided run and see the actual work product.</p>
                </div>
                <Button
                  type="button"
                  onClick={() => selectWorkflow("prepare_document")}
                  className="h-8 shrink-0 rounded-md bg-[#f2f2f2] px-3 text-[11px] font-medium text-[#171719] hover:bg-white focus-visible:ring-orange-400"
                >
                  See a board document run
                  <ArrowRight className="size-3.5" aria-hidden="true" />
                </Button>
              </div>
            </div>
          ) : (
            <div className="border-t border-white/10 bg-[#0b0b0c] px-4 pb-[calc(14px+env(safe-area-inset-bottom))] pt-3 sm:px-8">
              <div className="mx-auto max-w-[760px]">
                <div className="rounded-xl border border-white/10 bg-[#121214] shadow-sm focus-within:border-orange-400/60 focus-within:ring-2 focus-within:ring-orange-400/10">
                  <label htmlFor="selected-demo-request" className="sr-only">Selected demo request</label>
                  <textarea id="selected-demo-request" name="selected-demo-request" readOnly rows={2} value={workflow.request} className="block w-full resize-none overflow-hidden bg-transparent px-4 pt-3 text-[12px] leading-5 text-[#cfcfd2] outline-none" />
                  <div className="flex items-center justify-between gap-3 px-3 pb-2.5 pt-1.5">
                    <div className="flex items-center gap-2 text-[10px] text-[#717178]">
                      <LockKeyhole className="size-3" aria-hidden="true" />
                      Preview lane · no external action
                    </div>
                    <Button
                      type="button"
                      onClick={() => void runWorkflow()}
                      disabled={runState === "running" || actionCount <= 0}
                      className="h-8 rounded-md bg-[#f2f2f2] px-3 text-[11px] font-medium text-[#171719] hover:bg-white focus-visible:ring-orange-400"
                    >
                      {runState === "running" ? "Running…" : "Run in Company OS"}
                      <ArrowRight className="size-3.5" aria-hidden="true" />
                    </Button>
                  </div>
                </div>
                <div className="mt-2 flex items-center justify-between px-1 font-mono text-[9px] text-[#5d5d64]">
                  <span>Choose another work example from the sidebar.</span>
                  <span className="hidden sm:inline">Access remaining {formatRemaining(session.remainingSeconds)} · expires {formatExpiry(session.expiresAt)}</span>
                </div>
              </div>
            </div>
          )}
        </section>
      </div>
    </main>
  );
}
