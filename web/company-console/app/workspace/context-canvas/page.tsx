"use client";

import { useMemo, useState } from "react";
import { BookOpen, GitBranch, MessageSquareText, Plus, ShieldAlert, Sparkles } from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";
import { cn } from "@/app/lib/utils";

const LENSES = [
  { id: "explain", label: "Explain", icon: BookOpen, help: "Make the selected context plain and precise." },
  { id: "risk", label: "Risk", icon: ShieldAlert, help: "Find policy, evidence, security, and execution risks." },
  { id: "evidence", label: "Evidence", icon: Sparkles, help: "Separate supported claims from missing proof." },
  { id: "next_action", label: "Next action", icon: Plus, help: "Turn context into a small task with a receipt." },
  { id: "go_deeper", label: "Go deeper", icon: GitBranch, help: "Open the mechanism behind the selected text." },
] as const;

type LensId = (typeof LENSES)[number]["id"];

export default function WorkspaceContextCanvasPage() {
  const { apiBase, companyId } = useWorkspace();
  const [sourceKind, setSourceKind] = useState("proof");
  const [sourceId, setSourceId] = useState("latest-proof-run");
  const [selection, setSelection] = useState(
    "The agent checked company memory, found a stale connector setup note, created a Bead, and paused for approval before sending the customer reply.",
  );
  const [question, setQuestion] = useState("What should the operator verify before approving this?");
  const [lens, setLens] = useState<LensId>("risk");
  const [saveState, setSaveState] = useState<{
    kind: "idle" | "saving" | "success" | "error";
    message: string;
    result?: unknown;
  }>({ kind: "idle", message: "Save the branch when the selected context should become durable work." });

  const branchPreview = useMemo(() => {
    const label = LENSES.find((item) => item.id === lens)?.label ?? "Explain";
    return {
      id: `ctx-branch-${sourceKind}-${sourceId}-${lens}`.replace(/[^a-zA-Z0-9_-]/g, "-").slice(0, 56),
      title: `${label}: ${selection.slice(0, 42)}${selection.length > 42 ? "..." : ""}`,
      receipt: `company_context_canvas_branch({ source_kind: "${sourceKind}", source_id: "${sourceId}", lens: "${lens}" })`,
    };
  }, [lens, selection, sourceId, sourceKind]);

  async function saveBranch() {
    if (!companyId) {
      setSaveState({
        kind: "error",
        message: "Select a company first so the branch can be attached to company tasks and receipts.",
      });
      return;
    }
    setSaveState({ kind: "saving", message: "Saving context branch..." });
    try {
      const res = await fetch(`${apiBase}/api/company/companies/${encodeURIComponent(companyId)}/context-canvas/branches`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({
          sourceKind,
          sourceId,
          selection,
          question,
          lens,
          actor: "workspace",
          createBead: true,
        }),
      });
      const raw = await res.json().catch(() => ({}));
      const data = isRecordValue(raw) ? raw : {};
      if (!res.ok) {
        const message = isStringValue(data.error) ? data.error : `Request failed with HTTP ${res.status}`;
        throw new Error(message);
      }
      setSaveState({
        kind: "success",
        message: "Branch saved. Company OS created a receipt and optional Bead task for the next action trail.",
        result: data.persisted ?? data,
      });
    } catch (error) {
      setSaveState({ kind: "error", message: error instanceof Error ? error.message : String(error) });
    }
  }

  const saveClass =
    saveState.kind === "success"
      ? "border-emerald-500/25 bg-emerald-500/10 text-emerald-800 dark:text-emerald-200"
      : saveState.kind === "error"
        ? "border-red-500/25 bg-red-500/10 text-red-800 dark:text-red-200"
        : "border-admin-border bg-background/45 text-muted-foreground";

  return (
    <main className="space-y-5" data-testid="workspace-context-canvas">
      <header className="space-y-2">
        <div className="inline-flex items-center gap-2 rounded-md border border-admin-border bg-card px-2.5 py-1 text-[11px] font-medium uppercase tracking-[0.16em] text-muted-foreground">
          <GitBranch className="size-3.5" />
          Context canvas
        </div>
        <div className="max-w-3xl">
          <h1 className="text-[24px] font-semibold tracking-tight text-foreground">Branch from proof into work</h1>
          <p className="mt-1 text-sm leading-6 text-muted-foreground">
            Open a document, receipt, task, Bead, or memory item. Select the exact text that matters, ask a focused
            question, and save the answer path as memory, evidence, and optional work.
          </p>
        </div>
      </header>

      <section className="grid gap-4 lg:grid-cols-[minmax(0,0.95fr)_minmax(360px,1.05fr)]">
        <div className="rounded-lg border border-admin-border bg-card p-4">
          <h2 className="text-sm font-semibold text-foreground">Branch input</h2>
          <div className="mt-4 grid gap-3 sm:grid-cols-2">
            <label className="space-y-1 text-xs text-muted-foreground">
              Source kind
              <select
                value={sourceKind}
                onChange={(event) => setSourceKind(event.target.value)}
                className="h-9 w-full rounded-md border border-admin-border bg-background px-2 text-sm text-foreground"
              >
                <option value="document">Document</option>
                <option value="task">Task</option>
                <option value="bead">Bead</option>
                <option value="proof">Proof receipt</option>
                <option value="memory">Memory</option>
              </select>
            </label>
            <label className="space-y-1 text-xs text-muted-foreground">
              Source id
              <input
                value={sourceId}
                onChange={(event) => setSourceId(event.target.value)}
                className="h-9 w-full rounded-md border border-admin-border bg-background px-2 text-sm text-foreground"
              />
            </label>
          </div>
          <label className="mt-3 block space-y-1 text-xs text-muted-foreground">
            Selected text
            <textarea
              value={selection}
              onChange={(event) => setSelection(event.target.value)}
              className="min-h-28 w-full resize-y rounded-md border border-admin-border bg-background p-3 text-sm leading-6 text-foreground"
            />
          </label>
          <label className="mt-3 block space-y-1 text-xs text-muted-foreground">
            Question
            <input
              value={question}
              onChange={(event) => setQuestion(event.target.value)}
              className="h-9 w-full rounded-md border border-admin-border bg-background px-2 text-sm text-foreground"
            />
          </label>

          <div className="mt-4">
            <p className="text-xs font-medium text-muted-foreground">Lens</p>
            <div className="mt-2 grid gap-2 sm:grid-cols-2">
              {LENSES.map((item) => {
                const Icon = item.icon;
                const active = lens === item.id;
                return (
                  <button
                    key={item.id}
                    type="button"
                    onClick={() => setLens(item.id)}
                    className={cn(
                      "rounded-md border px-3 py-2 text-left transition-colors",
                      active
                        ? "border-sky-500/40 bg-sky-500/10 text-foreground"
                        : "border-admin-border bg-background/45 text-muted-foreground hover:text-foreground",
                    )}
                  >
                    <span className="flex items-center gap-2 text-sm font-medium">
                      <Icon className="size-4" />
                      {item.label}
                    </span>
                    <span className="mt-1 block text-xs leading-5">{item.help}</span>
                  </button>
                );
              })}
            </div>
          </div>
        </div>

        <div className="rounded-lg border border-admin-border bg-card p-4">
          <div className="flex items-center gap-2">
            <MessageSquareText className="size-4 text-muted-foreground" />
            <h2 className="text-sm font-semibold text-foreground">Branch preview</h2>
          </div>

          <div className="mt-4 rounded-lg border border-admin-border bg-background/45 p-4">
            <div className="rounded-md border border-admin-border bg-card p-3">
              <p className="text-[11px] uppercase tracking-[0.12em] text-muted-foreground">
                {sourceKind}:{sourceId}
              </p>
              <p className="mt-2 text-sm leading-6 text-foreground">{selection}</p>
            </div>
            <div className="mx-5 h-8 border-l border-admin-border" />
            <div className="rounded-md border border-sky-500/30 bg-sky-500/10 p-3">
              <p className="text-[11px] uppercase tracking-[0.12em] text-sky-700 dark:text-sky-300">
                {branchPreview.id}
              </p>
              <p className="mt-2 text-sm font-medium text-foreground">{branchPreview.title}</p>
              <p className="mt-2 text-xs leading-5 text-muted-foreground">{question}</p>
            </div>
          </div>

          <div className="mt-4 rounded-md border border-admin-border bg-background/45 p-3">
            <p className="text-[11px] uppercase tracking-[0.12em] text-muted-foreground">Tool receipt</p>
            <p className="mt-2 break-all font-mono text-xs leading-5 text-foreground">{branchPreview.receipt}</p>
          </div>

          <div className="mt-4 grid gap-2 sm:grid-cols-3">
            {["memory artifact", "proof edge", "optional Bead"].map((label) => (
              <div key={label} className="rounded-md border border-admin-border bg-background/45 px-3 py-2">
                <p className="text-xs font-medium text-foreground">{label}</p>
                <p className="mt-1 text-[11px] text-muted-foreground">saved as receipt data</p>
              </div>
            ))}
          </div>

          <Button type="button" className="mt-4 w-full" disabled={!companyId || saveState.kind === "saving"} onClick={saveBranch}>
            Save branch + Bead
          </Button>
          <div className={`mt-3 rounded-md border p-3 ${saveClass}`} aria-live="polite">
            <p className="text-xs leading-5">{saveState.message}</p>
            {!companyId ? <p className="mt-1 text-xs">Select a company to enable save.</p> : null}
            {saveState.result ? (
              <pre className="mt-3 max-h-44 overflow-auto rounded-md border border-current/20 bg-background/70 p-3 text-[11px] leading-5 text-foreground">
                {JSON.stringify(saveState.result, null, 2)}
              </pre>
            ) : null}
          </div>
        </div>
      </section>
    </main>
  );
}
