"use client";

import { useState } from "react";
import { Activity, CheckCircle2, FileText, GitBranch, Play, ShieldCheck } from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { isRecordValue, isStringValue, type JsonObject, type JsonValue } from "@/app/lib/json-value";

const DAEMON_FIELDS = [
  { label: "id", value: "company-os-docs-drift" },
  { label: "watch", value: "source, migration, script, or UI changes" },
  { label: "schedule", value: 'cron("0 15 * * 1")' },
  { label: "receipt", value: "daemon wake creates Bead + proof receipt" },
];

const TOOL_ROWS = [
  {
    name: "company_daemon_validate",
    description: "Checks frontmatter, no-op rules, limits, and install readiness.",
  },
  {
    name: "company_daemon_install",
    description: "Returns routines, trigger subscriptions, wake policy, and install receipt.",
  },
  {
    name: "company_daemon_wake",
    description: "Creates the Beads-shaped wake payload before external action.",
  },
  {
    name: "company_workflow_compile",
    description: "Compiles registry.yml and workflow steps into a Beads DAG.",
  },
  {
    name: "company_workflow_doctor",
    description: "Reports compile errors, warnings, and next rollout steps.",
  },
  {
    name: "company_workflow_trigger",
    description: "Matches an event and returns workflow Beads plus a trigger receipt.",
  },
  {
    name: "company_halo_trace_report",
    description: "Turns traces into prompt deltas, skill candidates, and eval cases.",
  },
];

export default function WorkspaceDaemonsPage() {
  const { apiBase, companyId } = useWorkspace();
  const [actionState, setActionState] = useState<{
    kind: "idle" | "running" | "success" | "error";
    title: string;
    detail: string;
    result?: JsonValue;
  }>({
    kind: "idle",
    title: "Ready",
    detail: "Install the sample daemon, wake it into work, or trigger the sample workflow.",
  });

  async function postWorkPackage(path: string, body: JsonObject, title: string) {
    if (!companyId) {
      setActionState({
        kind: "error",
        title: "Select a company first",
        detail: "Work packages persist into company-scoped routines, tasks, and receipts.",
      });
      return;
    }
    setActionState({ kind: "running", title, detail: "Writing Company OS rows..." });
    try {
      const res = await fetch(`${apiBase}/api/company/companies/${encodeURIComponent(companyId)}${path}`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(body),
      });
      const raw = await res.json().catch(() => ({}));
      const data = isRecordValue(raw) ? raw : {};
      if (!res.ok) {
        const message = isStringValue(data.error) ? data.error : `Request failed with HTTP ${res.status}`;
        throw new Error(message);
      }
      const persisted = isRecordValue(data.persisted) ? data.persisted : data;
      setActionState({
        kind: "success",
        title,
        detail: "Persisted into Company OS. Check tasks, routines, and receipts for the visible trail.",
        result: persisted,
      });
    } catch (error) {
      setActionState({
        kind: "error",
        title,
        detail: error instanceof Error ? error.message : String(error),
      });
    }
  }

  const actionClass =
    actionState.kind === "success"
      ? "border-emerald-500/25 bg-emerald-500/10 text-emerald-800 dark:text-emerald-200"
      : actionState.kind === "error"
        ? "border-red-500/25 bg-red-500/10 text-red-800 dark:text-red-200"
        : actionState.kind === "running"
          ? "border-sky-500/25 bg-sky-500/10 text-sky-800 dark:text-sky-200"
          : "border-admin-border bg-background/45 text-muted-foreground";

  return (
    <main className="space-y-5" data-testid="workspace-daemons">
      <header className="space-y-2">
        <div className="inline-flex items-center gap-2 rounded-md border border-admin-border bg-card px-2.5 py-1 text-[11px] font-medium uppercase tracking-[0.16em] text-muted-foreground">
          <Activity className="size-3.5" />
          Authored work packages
        </div>
        <div className="max-w-3xl">
          <h1 className="text-[24px] font-semibold tracking-tight text-foreground">DaemonPack</h1>
          <p className="mt-1 text-sm leading-6 text-muted-foreground">
            Versioned daemon files for narrow, repeatable company work. Watch conditions, routines, deny rules, limits,
            Beads, and receipts stay reviewable before anything runs.
          </p>
        </div>
      </header>

      <section className="grid gap-4 lg:grid-cols-[minmax(0,1.05fr)_minmax(320px,0.95fr)]">
        <div className="rounded-lg border border-admin-border bg-card p-4">
          <div className="flex items-start justify-between gap-3">
            <div>
              <h2 className="text-sm font-semibold text-foreground">Installed sample</h2>
              <p className="mt-1 text-xs text-muted-foreground">
                <code>.agents/daemons/company-os-docs-drift/DAEMON.md</code>
              </p>
            </div>
            <span className="inline-flex items-center gap-1 rounded-md border border-emerald-500/25 bg-emerald-500/10 px-2 py-1 text-[11px] font-medium text-emerald-700 dark:text-emerald-300">
              <CheckCircle2 className="size-3.5" />
              Contract
            </span>
          </div>

          <div className="mt-4 grid gap-2 sm:grid-cols-2">
            {DAEMON_FIELDS.map((item) => (
              <div key={item.label} className="rounded-md border border-admin-border bg-background/45 px-3 py-2">
                <p className="text-[11px] uppercase tracking-[0.12em] text-muted-foreground">{item.label}</p>
                <p className="mt-1 text-sm text-foreground">{item.value}</p>
              </div>
            ))}
          </div>

          <div className="mt-4 rounded-md border border-admin-border bg-background/45 p-3">
            <div className="flex items-center gap-2 text-sm font-medium text-foreground">
              <ShieldCheck className="size-4 text-sky-600 dark:text-sky-300" />
              Safe rollout shape
            </div>
            <p className="mt-2 text-xs leading-5 text-muted-foreground">
              Validate first, install as routines and trigger subscriptions, then wake into a Bead-shaped task and
              receipt before any external action runs.
            </p>
          </div>

          <div className="mt-4 grid gap-2 sm:grid-cols-2">
            <Button
              type="button"
              disabled={!companyId || actionState.kind === "running"}
              onClick={() =>
                void postWorkPackage(
                  "/work-packages/daemon/install",
                  { path: ".agents/daemons/company-os-docs-drift/DAEMON.md", actor: "workspace" },
                  "Install daemon",
                )
              }
            >
              Install daemon
            </Button>
            <Button
              type="button"
              variant="outline"
              disabled={!companyId || actionState.kind === "running"}
              onClick={() =>
                void postWorkPackage(
                  "/work-packages/daemon/wake",
                  {
                    path: ".agents/daemons/company-os-docs-drift/DAEMON.md",
                    actor: "workspace",
                    event: { kind: "manual", source: "workspace-daemons" },
                  },
                  "Wake daemon",
                )
              }
            >
              Wake into Bead
            </Button>
          </div>
        </div>

        <div className="rounded-lg border border-admin-border bg-card p-4">
          <h2 className="text-sm font-semibold text-foreground">Workflow pack</h2>
          <p className="mt-1 text-xs leading-5 text-muted-foreground">
            <code>company-workflows/registry.yml</code> defines agents, sandboxes, and typed events.
            Markdown steps under <code>company-workflows/workflows/</code> compile into Beads dependencies.
          </p>
          <div className="mt-4 space-y-2">
            <div className="flex items-center gap-2 rounded-md border border-admin-border bg-background/45 px-3 py-2 text-sm text-foreground">
              <FileText className="size-4 text-muted-foreground" />
              CustomerTicket → triage
            </div>
            <div className="ml-5 h-4 border-l border-admin-border" />
            <div className="flex items-center gap-2 rounded-md border border-admin-border bg-background/45 px-3 py-2 text-sm text-foreground">
              <GitBranch className="size-4 text-muted-foreground" />
              review → proof bead
            </div>
          </div>
          <div className="mt-4 rounded-md border border-admin-border bg-background/45 p-3">
            <p className="text-[11px] uppercase tracking-[0.12em] text-muted-foreground">Trigger command</p>
            <p className="mt-1 break-all font-mono text-xs text-foreground">
              company_workflow_trigger({"{"} event: "CustomerTicket" {"}"})
            </p>
          </div>
          <Button
            type="button"
            className="mt-4 w-full"
            variant="outline"
            disabled={!companyId || actionState.kind === "running"}
            onClick={() =>
              void postWorkPackage(
                "/work-packages/workflow/trigger",
                {
                  root: "company-workflows",
                  event: "CustomerTicket",
                  actor: "workspace",
                  payload: {
                    ticket_id: "sample-ticket",
                    subject: "Customer says proof receipt is unclear",
                    body: "Please triage this as a market-readiness proof task.",
                    link: "company-os://workspace/daemons",
                  },
                },
                "Trigger workflow",
              )
            }
          >
            Trigger sample workflow
          </Button>
        </div>
      </section>

      <section className={`rounded-lg border p-4 ${actionClass}`} aria-live="polite">
        <div className="flex items-center gap-2">
          <CheckCircle2 className="size-4" />
          <h2 className="text-sm font-semibold">{actionState.title}</h2>
        </div>
        <p className="mt-2 text-xs leading-5">{actionState.detail}</p>
        {!companyId ? (
          <p className="mt-2 text-xs">Select a company in the workspace header to enable persistence-backed actions.</p>
        ) : null}
        {actionState.result ? (
          <pre className="mt-3 max-h-56 overflow-auto rounded-md border border-current/20 bg-background/70 p-3 text-[11px] leading-5 text-foreground">
            {JSON.stringify(actionState.result, null, 2)}
          </pre>
        ) : null}
      </section>

      <section className="rounded-lg border border-admin-border bg-card p-4">
        <div className="flex items-center gap-2">
          <Play className="size-4 text-muted-foreground" />
          <h2 className="text-sm font-semibold text-foreground">Agent-callable commands</h2>
        </div>
        <div className="mt-3 grid gap-2 md:grid-cols-2">
          {TOOL_ROWS.map((tool) => (
            <div key={tool.name} className="rounded-md border border-admin-border bg-background/45 px-3 py-2">
              <p className="font-mono text-xs text-foreground">{tool.name}</p>
              <p className="mt-1 text-xs leading-5 text-muted-foreground">{tool.description}</p>
            </div>
          ))}
        </div>
      </section>
    </main>
  );
}
