"use client";

import Link from "next/link";
import { useMemo, useState } from "react";
import {
  AlertTriangle,
  Check,
  ExternalLink,
  FileCode2,
  FolderTree,
  Globe2,
  LoaderCircle,
  Play,
  ShieldCheck,
} from "lucide-react";
import { useQueryClient } from "@tanstack/react-query";
import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";
import { Textarea } from "@/app/components/ui/textarea";
import { WorkspacePagePattern } from "@/app/components/workspace/WorkspacePagePattern";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { companyOsUrl } from "@/app/lib/company-api-url";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";
import type { JsonValue } from "@/app/lib/json-value";
import { executeViaController } from "@/app/lib/execution-controller-client";
import {
  buildWebCloneExecutionRequest,
  buildWebCloneTaskPayload,
  createdWebCloneTaskId,
  getWebCloneWorkspacePath,
  normalizeWebCloneSlug,
  validateWebCloneSourceUrl,
  WEB_CLONE_MAX_REQUIREMENTS_LENGTH,
} from "@/app/lib/web-clone-model";
import { createWorkspaceRouteState } from "@/app/lib/workspace-page-contract";

type ActionStatus = {
  kind: "idle" | "working" | "success" | "error";
  message: string;
};

type CreatedCloneTask = {
  id: string;
  slug: string;
  sourceUrl: string;
  workspacePath: string;
};

const DEFAULT_REQUIREMENTS =
  "Create a polished local company website informed by the source site's structure, content hierarchy, responsive behavior, and verified interactions. Replace source branding and copy with company-owned content where requested.";

function statusTone(kind: ActionStatus["kind"]): string {
  if (kind === "success") return "border-emerald-600/25 bg-emerald-600/[0.06] text-emerald-800";
  if (kind === "error") return "border-red-600/25 bg-red-600/[0.06] text-red-800";
  if (kind === "working") return "border-primary/25 bg-primary/[0.06] text-foreground";
  return "border-[color:var(--apple-separator)] bg-[color:var(--apple-surface-3)] text-[color:var(--apple-secondary-label)]";
}

function responseError(value: JsonValue, fallback: string): string {
  if (isRecordValue(value) && isStringValue(value.error) && value.error.trim()) return value.error;
  return fallback;
}

export function WebCloneStudioPanel() {
  const { apiBase, companyId, companies } = useWorkspace();
  const queryClient = useQueryClient();
  const company = useMemo(
    () => companies.find((candidate) => candidate.id === companyId),
    [companies, companyId],
  );
  const [sourceUrl, setSourceUrl] = useState("");
  const [siteSlug, setSiteSlug] = useState("");
  const [requirements, setRequirements] = useState(DEFAULT_REQUIREMENTS);
  const [createdTask, setCreatedTask] = useState<CreatedCloneTask | null>(null);
  const [createStatus, setCreateStatus] = useState<ActionStatus>({ kind: "idle", message: "No website task queued." });
  const [runStatus, setRunStatus] = useState<ActionStatus>({ kind: "idle", message: "No source-first run started." });

  const sourceValidation = useMemo(() => validateWebCloneSourceUrl(sourceUrl), [sourceUrl]);
  const normalizedSourceUrl = sourceValidation.ok ? sourceValidation.value : "";
  const effectiveSlug = normalizeWebCloneSlug(siteSlug, normalizedSourceUrl || sourceUrl);
  const workspacePath = getWebCloneWorkspacePath(effectiveSlug);
  const busy = createStatus.kind === "working" || runStatus.kind === "working";

  async function createCloneTask() {
    if (!companyId) {
      setCreateStatus({ kind: "error", message: "Select a company before creating a website task." });
      return;
    }
    if (!sourceValidation.ok) {
      setCreateStatus({ kind: "error", message: sourceValidation.message });
      return;
    }
    if (requirements.trim().length > WEB_CLONE_MAX_REQUIREMENTS_LENGTH) {
      setCreateStatus({ kind: "error", message: `Keep target requirements below ${WEB_CLONE_MAX_REQUIREMENTS_LENGTH} characters.` });
      return;
    }

    const payload = buildWebCloneTaskPayload({
      sourceUrl: sourceValidation.value,
      siteSlug: effectiveSlug,
      requirements,
    });
    setCreateStatus({ kind: "working", message: "Creating the governed website task…" });
    setRunStatus({ kind: "idle", message: "Task created; source-first execution is still waiting for your action." });
    try {
      const response = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/tasks`), {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(payload),
      });
      const raw: JsonValue = await response.json().catch(() => null);
      if (!response.ok) throw new Error(responseError(raw, `website task creation failed (${response.status})`));
      const taskId = createdWebCloneTaskId(raw);
      if (!taskId) throw new Error("The Company OS task response did not include a task id.");
      setCreatedTask({
        id: taskId,
        slug: effectiveSlug,
        sourceUrl: sourceValidation.value,
        workspacePath,
      });
      setCreateStatus({ kind: "success", message: "Website task created in the Company OS ledger." });
      void queryClient.invalidateQueries({ queryKey: ["hsm", "tasks", apiBase, companyId] });
      void queryClient.invalidateQueries({ queryKey: ["hsm", "intelligence", apiBase, companyId] });
    } catch (error) {
      setCreateStatus({
        kind: "error",
        message: error instanceof Error ? error.message : "The Company OS could not create the website task.",
      });
    }
  }

  async function startCloneRun() {
    if (!createdTask) {
      setRunStatus({ kind: "error", message: "Create the website task before starting its worker." });
      return;
    }
    setRunStatus({ kind: "working", message: "Dispatching the source-first web-clone worker…" });
    try {
      await executeViaController(
        apiBase,
        createdTask.id,
        buildWebCloneExecutionRequest(createdTask.slug),
      );
      setRunStatus({
        kind: "success",
        message: "Source-first execution was accepted. Follow the task receipt for recon, build, and verification evidence.",
      });
      void queryClient.invalidateQueries({ queryKey: ["hsm", "tasks", apiBase, companyId] });
    } catch (error) {
      setRunStatus({
        kind: "error",
        message: error instanceof Error ? error.message : "The web-clone worker could not be dispatched.",
      });
    }
  }

  const routeState = createWorkspaceRouteState({
    kind: !companyId || !sourceValidation.ok ? "needs_input" : createStatus.kind === "error" || runStatus.kind === "error" ? "degraded" : "ready",
    label: !companyId
      ? "Needs company"
      : !sourceValidation.ok
        ? "Needs source URL"
        : runStatus.kind === "success"
          ? "Run accepted"
          : createdTask
            ? "Task ready"
            : "Ready to queue",
    detail: !companyId
      ? "Select a verified company session before creating website work."
      : !sourceValidation.ok
        ? sourceValidation.message
        : createdTask
          ? `${createdTask.slug} is tracked in the task ledger at ${createdTask.workspacePath}.`
          : "Enter a public source URL and target requirements to create one auditable, task-scoped website project.",
    primaryAction: {
      label: createdTask ? "Start source-first run" : "Create website task",
      href: createdTask ? "#web-clone-run" : "#web-clone-form",
      disabledReason: busy
        ? "A website task action is in progress."
        : !companyId
          ? "Select a company first."
          : !sourceValidation.ok
            ? sourceValidation.message
            : undefined,
    },
    requirements: [
      { label: "Company selected", met: !!companyId },
      { label: "Source URL validated", met: sourceValidation.ok, detail: sourceValidation.ok ? sourceValidation.value : sourceValidation.message },
      { label: "Task-scoped workspace derived", met: sourceValidation.ok, detail: workspacePath },
      { label: "Source/license review recorded", met: false, detail: "The worker must record rights evidence before copying or redeploying source material." },
    ],
    evidence: [
      { label: "Task ledger receipt", available: !!createdTask, detail: createdTask ? `Task ${createdTask.id}` : "Created after queueing." },
      { label: "Linked web-clone skill", available: !!createdTask, detail: "Capability ref: skill:web-clone" },
      { label: "Recon/build evidence", available: runStatus.kind === "success", detail: runStatus.kind === "success" ? "Worker dispatch accepted; inspect the task receipt for results." : "Appears after the worker runs." },
      { label: "Publication approval", available: false, detail: "Always remains an explicit human decision." },
    ],
    recovery: [
      { label: "Open task ledger", href: createdTask ? `/workspace/issues?focus=${encodeURIComponent(createdTask.id)}` : "/workspace/issues", detail: "Inspect the task, run receipt, and workspace pointers." },
      { label: "Open workspace files", href: "/workspace/files", detail: "Review clone artifacts and evidence after the run." },
      { label: "Check system health", href: "/workspace/runtime", detail: "Use this if Company OS cannot create or dispatch the task." },
    ],
  });

  return (
    <WorkspacePagePattern
      eyebrow="Website capability"
      title="Website Studio"
      description="Turn a source website and company brief into one governed, task-scoped local website project using the source-first web-clone workflow."
      routeState={routeState}
    >
      <div className="space-y-6" data-testid="web-clone-studio">
        <section id="web-clone-form" className="grid overflow-hidden border-y border-[color:var(--apple-separator)] lg:grid-cols-[minmax(0,1fr)_19rem]" aria-labelledby="web-clone-brief-heading">
          <div className="p-4 sm:p-5">
            <div className="flex items-start gap-3">
              <span className="flex size-9 shrink-0 items-center justify-center rounded-xl bg-primary/10 text-primary"><Globe2 className="size-5" strokeWidth={1.6} aria-hidden /></span>
              <div>
                <p className="font-mono text-[10px] uppercase tracking-[0.12em] text-primary">01 / brief the build</p>
                <h2 id="web-clone-brief-heading" className="mt-1 font-sans text-lg font-semibold tracking-[-0.035em] text-[color:var(--apple-label)]">Give the worker a source and a destination</h2>
                <p className="mt-1 max-w-2xl text-xs leading-relaxed text-[color:var(--apple-secondary-label)]">The source URL is used for read-only reconnaissance. The derived project path becomes the stable home for code, captures, route maps, and audit notes.</p>
              </div>
            </div>

            <div className="mt-5 grid gap-4 sm:grid-cols-2">
              <div>
                <label htmlFor="web-clone-source-url" className="font-mono text-[9px] uppercase tracking-[0.1em] text-[color:var(--apple-tertiary-label)]">Source website URL</label>
                <Input
                  id="web-clone-source-url"
                  type="url"
                  value={sourceUrl}
                  onChange={(event) => setSourceUrl(event.target.value)}
                  placeholder="https://example.com"
                  className={`mt-2 h-10 ${sourceUrl && !sourceValidation.ok ? "border-red-500/60" : ""}`}
                  aria-invalid={sourceUrl.length > 0 && !sourceValidation.ok}
                />
                <p className={`mt-2 text-[11px] leading-relaxed ${sourceUrl && !sourceValidation.ok ? "text-red-700" : "text-[color:var(--apple-tertiary-label)]"}`}>
                  {sourceUrl && !sourceValidation.ok ? sourceValidation.message : "Use a complete http:// or https:// URL without embedded credentials."}
                </p>
              </div>

              <div>
                <label htmlFor="web-clone-site-slug" className="font-mono text-[9px] uppercase tracking-[0.1em] text-[color:var(--apple-tertiary-label)]">Project slug <span className="normal-case tracking-normal">(optional)</span></label>
                <Input
                  id="web-clone-site-slug"
                  value={siteSlug}
                  onChange={(event) => setSiteSlug(event.target.value)}
                  placeholder="company-site"
                  className="mt-2 h-10"
                />
                <p className="mt-2 flex items-center gap-1.5 text-[11px] text-[color:var(--apple-tertiary-label)]"><FolderTree className="size-3.5" aria-hidden /> {workspacePath}</p>
              </div>
            </div>

            <div className="mt-4">
              <label htmlFor="web-clone-requirements" className="font-mono text-[9px] uppercase tracking-[0.1em] text-[color:var(--apple-tertiary-label)]">Target requirements</label>
              <Textarea
                id="web-clone-requirements"
                value={requirements}
                maxLength={WEB_CLONE_MAX_REQUIREMENTS_LENGTH}
                onChange={(event) => setRequirements(event.target.value)}
                className="mt-2 min-h-32 resize-y text-sm leading-relaxed"
                placeholder="What should the company website preserve, replace, or add?"
              />
              <p className="mt-2 text-right font-mono text-[10px] text-[color:var(--apple-tertiary-label)]">{requirements.length}/{WEB_CLONE_MAX_REQUIREMENTS_LENGTH}</p>
            </div>

            <div className="mt-4 flex flex-wrap items-center gap-2">
              <Button type="button" onClick={() => void createCloneTask()} disabled={busy || !companyId || !sourceValidation.ok} data-testid="web-clone-create-task">
                {createStatus.kind === "working" ? <LoaderCircle className="size-3.5 animate-spin" aria-hidden /> : <FileCode2 className="size-3.5" aria-hidden />}
                {createStatus.kind === "working" ? "Creating…" : "Create website task"}
              </Button>
              {company ? <span className="text-[11px] text-[color:var(--apple-tertiary-label)]">for {company.display_name}</span> : null}
            </div>
          </div>

          <aside className="border-t border-[color:var(--apple-separator)] bg-[color:var(--apple-surface-2)] p-5 lg:border-l lg:border-t-0" aria-label="Website build guardrails">
            <p className="font-mono text-[10px] uppercase tracking-[0.1em] text-primary">Capability contract</p>
            <ul className="mt-4 space-y-3">
              <li className="flex items-start gap-2.5"><Check className="mt-0.5 size-3.5 shrink-0 text-emerald-600" aria-hidden /><span className="text-xs leading-relaxed text-[color:var(--apple-secondary-label)]">Source and runtime evidence before reconstruction.</span></li>
              <li className="flex items-start gap-2.5"><ShieldCheck className="mt-0.5 size-3.5 shrink-0 text-emerald-600" aria-hidden /><span className="text-xs leading-relaxed text-[color:var(--apple-secondary-label)]">License and attribution review in the task workspace.</span></li>
              <li className="flex items-start gap-2.5"><FolderTree className="mt-0.5 size-3.5 shrink-0 text-[color:var(--apple-tertiary-label)]" aria-hidden /><span className="text-xs leading-relaxed text-[color:var(--apple-secondary-label)]">One company-scoped project path for code and evidence.</span></li>
              <li className="flex items-start gap-2.5"><AlertTriangle className="mt-0.5 size-3.5 shrink-0 text-amber-600" aria-hidden /><span className="text-xs leading-relaxed text-[color:var(--apple-secondary-label)]">No publish, deploy, tracker capture, or external effect without human review.</span></li>
            </ul>
            <p className="mt-5 border-t border-[color:var(--apple-separator)] pt-4 text-[10px] leading-relaxed text-[color:var(--apple-tertiary-label)]">Company OS stores the request as a task. The worker owns recon and implementation evidence; publication remains outside this surface.</p>
          </aside>
        </section>

        <section id="web-clone-run" className="border-y border-[color:var(--apple-separator)]" aria-labelledby="web-clone-run-heading">
          <div className="flex flex-col gap-3 border-b border-[color:var(--apple-separator)] px-4 py-4 sm:flex-row sm:items-end sm:justify-between sm:px-5">
            <div>
              <p className="font-mono text-[10px] uppercase tracking-[0.1em] text-primary">02 / execute deliberately</p>
              <h2 id="web-clone-run-heading" className="mt-1 font-sans text-lg font-semibold tracking-[-0.035em] text-[color:var(--apple-label)]">Run the source-first worker</h2>
              <p className="mt-1 max-w-2xl text-xs leading-relaxed text-[color:var(--apple-secondary-label)]">Creating the task does not start browser recon. Start the worker only after reviewing the brief and source URL.</p>
            </div>
            {createdTask ? <span className="font-mono text-[10px] uppercase tracking-[0.08em] text-[color:var(--apple-tertiary-label)]">task {createdTask.id.slice(0, 12)}</span> : null}
          </div>

          <div className="grid lg:grid-cols-[minmax(0,1fr)_19rem]">
            <div className="p-4 sm:p-5">
              <div className="rounded-xl border border-[color:var(--apple-separator)] bg-[color:var(--apple-surface-2)] p-4">
                <div className="flex items-start gap-3">
                  <span className="flex size-9 shrink-0 items-center justify-center rounded-lg bg-primary/10 text-primary"><Play className="size-4" fill="currentColor" aria-hidden /></span>
                  <div className="min-w-0">
                    <p className="text-sm font-medium text-[color:var(--apple-label)]">{createdTask ? `Ready to run ${createdTask.slug}` : "Create a task to unlock execution"}</p>
                    <p className="mt-1 text-xs leading-relaxed text-[color:var(--apple-secondary-label)]">{createdTask ? "The request will be dispatched with the explicit web-clone skill and the task-scoped workspace pointer." : "No worker can run until the request has a task id and ledger receipt."}</p>
                    {createdTask ? <code className="mt-3 block break-all font-mono text-[10px] text-[color:var(--apple-tertiary-label)]">{createdTask.workspacePath}</code> : null}
                  </div>
                </div>
                <Button type="button" onClick={() => void startCloneRun()} disabled={!createdTask || busy} className="mt-4" data-testid="web-clone-start-run">
                  {runStatus.kind === "working" ? <LoaderCircle className="size-3.5 animate-spin" aria-hidden /> : <Play className="size-3.5" fill="currentColor" aria-hidden />}
                  {runStatus.kind === "working" ? "Dispatching…" : "Start source-first run"}
                </Button>
              </div>

              {createStatus.kind !== "idle" ? <div className={`mt-3 rounded-lg border px-3 py-3 text-xs ${statusTone(createStatus.kind)}`} role={createStatus.kind === "error" ? "alert" : "status"}><p>{createStatus.message}</p></div> : null}
              {runStatus.kind !== "idle" ? <div className={`mt-3 rounded-lg border px-3 py-3 text-xs ${statusTone(runStatus.kind)}`} role={runStatus.kind === "error" ? "alert" : "status"}><p>{runStatus.message}</p></div> : null}
            </div>

            <aside className="border-t border-[color:var(--apple-separator)] p-4 sm:p-5 lg:border-l lg:border-t-0" aria-label="Website task receipt links">
              <p className="font-mono text-[10px] uppercase tracking-[0.1em] text-[color:var(--apple-tertiary-label)]">Receipt trail</p>
              <dl className="mt-3 space-y-3 text-xs">
                <div><dt className="text-[color:var(--apple-tertiary-label)]">Capability</dt><dd className="mt-1 font-mono text-[color:var(--apple-secondary-label)]">skill:web-clone</dd></div>
                <div><dt className="text-[color:var(--apple-tertiary-label)]">Workspace</dt><dd className="mt-1 break-all font-mono text-[color:var(--apple-secondary-label)]">{createdTask?.workspacePath ?? workspacePath}</dd></div>
                <div><dt className="text-[color:var(--apple-tertiary-label)]">Publication</dt><dd className="mt-1 text-[color:var(--apple-secondary-label)]">Human gate required</dd></div>
              </dl>
              <div className="mt-5 flex flex-wrap gap-2">
                <Button asChild type="button" variant="outline" size="sm"><Link href={createdTask ? `/workspace/issues?focus=${encodeURIComponent(createdTask.id)}` : "/workspace/issues"}><ExternalLink className="size-3.5" aria-hidden /> Open task ledger</Link></Button>
              </div>
            </aside>
          </div>
        </section>

        <section className="border-y border-[color:var(--apple-separator)]" aria-labelledby="web-clone-handoff-heading">
          <div className="border-b border-[color:var(--apple-separator)] px-4 py-4 sm:px-5">
            <p className="font-mono text-[10px] uppercase tracking-[0.1em] text-primary">Delivery boundary</p>
            <h2 id="web-clone-handoff-heading" className="mt-1 font-sans text-lg font-semibold tracking-[-0.035em] text-[color:var(--apple-label)]">Evidence before launch</h2>
          </div>
          <ol className="grid divide-y divide-[color:var(--apple-separator)] sm:grid-cols-3 sm:divide-x sm:divide-y-0">
            <li className="p-4 sm:p-5"><span className="font-mono text-[10px] text-primary">01 / SOURCE</span><p className="mt-2 text-sm font-medium text-[color:var(--apple-label)]">Find rights and real evidence</p><p className="mt-1 text-xs leading-relaxed text-[color:var(--apple-secondary-label)]">The worker checks source, license, framework, routes, assets, and interactions before writing clone code.</p></li>
            <li className="p-4 sm:p-5"><span className="font-mono text-[10px] text-primary">02 / BUILD</span><p className="mt-2 text-sm font-medium text-[color:var(--apple-label)]">Build inside the task workspace</p><p className="mt-1 text-xs leading-relaxed text-[color:var(--apple-secondary-label)]">The project, screenshots, captures, notes, and reports stay under the company-scoped workspace pointer.</p></li>
            <li className="p-4 sm:p-5"><span className="font-mono text-[10px] text-primary">03 / REVIEW</span><p className="mt-2 text-sm font-medium text-[color:var(--apple-label)]">Review before anything public</p><p className="mt-1 text-xs leading-relaxed text-[color:var(--apple-secondary-label)]">Visual gaps, attribution, tracker removal, and deployment decisions remain explicit human review items.</p></li>
          </ol>
        </section>
      </div>
    </WorkspacePagePattern>
  );
}
