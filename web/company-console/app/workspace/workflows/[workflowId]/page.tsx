"use client";

import { Suspense } from "react";
import { useEffect, useMemo, useState } from "react";
import Link from "next/link";
import { useParams, useSearchParams } from "next/navigation";
import { ArrowLeft, GitCompareArrows, ShieldCheck } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Skeleton } from "@/app/components/ui/skeleton";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { CompanyScopeChooser, useCompanyScope } from "@/app/components/console/CompanyScopedRoute";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";
import type { JsonObject, JsonValue } from "@/app/lib/json-value";
import {
  diffWorkflowDefinitionVersions,
  getWorkflowDefinition,
  getWorkflowDefinitionVersion,
  type WorkflowDefinitionDetail,
  type WorkflowDefinitionDiff,
  type WorkflowDefinitionVersion,
} from "@/app/lib/workflow-definitions";

function object(value: JsonValue | undefined): JsonObject | null {
  return isRecordValue(value) ? value : null;
}

function routeParam(value: string | string[] | undefined): string {
  return Array.isArray(value) ? value[0] ?? "" : value ?? "";
}

function NodeTree({ node }: { node: JsonObject }) {
  const children = Array.isArray(node.children)
    ? node.children.map(object).filter((child): child is JsonObject => child !== null)
    : [];
  return (
    <li className="ml-4 border-l border-admin-border pl-3 first:mt-0">
      <div className="flex flex-wrap items-center gap-2 py-1.5">
        <Badge variant="outline" className="font-mono text-[10px] uppercase">
          {String(node.kind ?? "node")}
        </Badge>
        <span className="font-mono text-xs text-foreground">{String(node.id ?? "unknown")}</span>
        {isStringValue(node.label) ? <span className="text-xs text-muted-foreground">{node.label}</span> : null}
      </div>
      {children.length > 0 ? (
        <ol>
          {children.map((child, index) => (
            <NodeTree key={`${String(child.id ?? "node")}-${index}`} node={child} />
          ))}
        </ol>
      ) : null}
    </li>
  );
}

function WorkflowDefinitionDetailContent() {
  const params = useParams<{ companySlug?: string | string[]; workflowId?: string | string[] }>();
  const workflowId = routeParam(params.workflowId);
  const searchParams = useSearchParams();
  const companySlug = routeParam(params.companySlug);
  const { apiBase } = useWorkspace();
  const { company } = useCompanyScope(companySlug || null);
  const companyId = company?.id ?? "";
  const [detail, setDetail] = useState<WorkflowDefinitionDetail | null>(null);
  const [selectedVersion, setSelectedVersion] = useState<number | null>(null);
  const [version, setVersion] = useState<WorkflowDefinitionVersion | null>(null);
  const [diff, setDiff] = useState<WorkflowDefinitionDiff | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);

  useEffect(() => {
    if (!companyId || !workflowId) return;
    const controller = new AbortController();
    setLoading(true);
    setError(null);
    void getWorkflowDefinition(apiBase, companyId, workflowId, controller.signal)
      .then((next) => {
        setDetail(next);
        setSelectedVersion(next.versions[0]?.version ?? null);
      })
      .catch((reason) => {
        if (!controller.signal.aborted) setError(reason instanceof Error ? reason.message : "Workflow definition failed to load.");
      })
      .finally(() => {
        if (!controller.signal.aborted) setLoading(false);
      });
    return () => controller.abort();
  }, [apiBase, companyId, workflowId]);

  const previousVersion = useMemo(() => {
    if (!detail || selectedVersion === null) return null;
    const index = detail.versions.findIndex((candidate) => candidate.version === selectedVersion);
    return index >= 0 ? detail.versions[index + 1]?.version ?? null : null;
  }, [detail, selectedVersion]);

  useEffect(() => {
    if (!companyId || !workflowId || selectedVersion === null) return;
    const controller = new AbortController();
    setVersion(null);
    setDiff(null);
    setError(null);
    const requests: Promise<unknown>[] = [
      getWorkflowDefinitionVersion(apiBase, companyId, workflowId, selectedVersion, controller.signal).then(setVersion),
    ];
    if (previousVersion !== null) {
      requests.push(
        diffWorkflowDefinitionVersions(
          apiBase,
          companyId,
          workflowId,
          previousVersion,
          selectedVersion,
          controller.signal,
        ).then(setDiff),
      );
    }
    void Promise.all(requests).catch((reason) => {
      if (!controller.signal.aborted) setError(reason instanceof Error ? reason.message : "Workflow version failed to load.");
    });
    return () => controller.abort();
  }, [apiBase, companyId, previousVersion, selectedVersion, workflowId]);

  if (!company) {
    return <CompanyScopeChooser companySlug={companySlug} resource="workflows" resourceId={workflowId} query={searchParams} />;
  }
  if (loading) return <Skeleton className="h-[34rem] w-full rounded-xl border border-admin-border" />;
  if (error && !detail) return <div role="alert" className="pc-panel border-destructive/40 p-4 text-destructive">{error}</div>;
  if (!detail) return <div className="pc-panel p-4 text-sm text-muted-foreground">Workflow definition not found.</div>;

  const ir = version?.compiledIr ?? null;
  const root = ir ? object(ir.root) : null;
  const promotion = version?.promotionEvents.at(-1)?.status ?? "draft";

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-start justify-between gap-4 border-b border-admin-border pb-4">
        <div>
          <Button variant="ghost" size="sm" className="-ml-3 mb-2" asChild>
            <Link href="/workspace/workflows"><ArrowLeft className="size-4" /> Workflow catalog</Link>
          </Button>
          <p className="pc-page-eyebrow">Immutable definition</p>
          <h1 className="pc-page-title">{isStringValue(ir?.name) ? ir.name : detail.slug}</h1>
          <p className="mt-1 font-mono text-xs text-muted-foreground">{detail.slug} · {detail.id}</p>
        </div>
        <div className="flex items-center gap-2">
          <Badge variant={promotion === "promoted" ? "secondary" : "outline"}>{promotion}</Badge>
          {detail.archivedAt ? <Badge variant="outline">Archived</Badge> : null}
        </div>
      </div>

      <section className="pc-panel p-4" aria-labelledby="versions-title">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div>
            <h2 id="versions-title" className="text-sm font-medium text-foreground">Versions</h2>
            <p className="mt-1 text-xs text-muted-foreground">Select an immutable source and compiled IR pair.</p>
          </div>
          <div className="flex flex-wrap gap-2">
            {detail.versions.map((candidate) => (
              <Button
                key={candidate.id}
                size="sm"
                variant={candidate.version === selectedVersion ? "default" : "outline"}
                onClick={() => setSelectedVersion(candidate.version)}
              >
                v{candidate.version}
              </Button>
            ))}
          </div>
        </div>
      </section>

      {error ? <div role="alert" className="pc-panel border-destructive/40 p-4 text-sm text-destructive">{error}</div> : null}
      {!version ? <Skeleton className="h-72 w-full rounded-xl border border-admin-border" /> : (
        <>
          <div className="grid gap-4 xl:grid-cols-[1.2fr_0.8fr]">
            <section className="pc-panel p-4" aria-labelledby="tree-title">
              <h2 id="tree-title" className="text-sm font-medium text-foreground">Definition tree</h2>
              <p className="mt-1 text-xs text-muted-foreground">Authored structure; runtime enforcement begins in Phase 3.</p>
              {root ? <ol className="mt-3"><NodeTree node={root} /></ol> : <p className="mt-3 text-sm text-muted-foreground">No root node.</p>}
            </section>
            <section className="pc-panel p-4" aria-labelledby="contract-title">
              <h2 id="contract-title" className="text-sm font-medium text-foreground">Contract</h2>
              <dl className="mt-3 space-y-3 text-xs">
                <div><dt className="text-muted-foreground">Definition hash</dt><dd className="mt-1 break-all font-mono text-foreground">{version.definitionHash}</dd></div>
                <div><dt className="text-muted-foreground">Source hash</dt><dd className="mt-1 break-all font-mono text-foreground">{version.sourceHash}</dd></div>
                <div><dt className="text-muted-foreground">Created</dt><dd className="mt-1 text-foreground">{version.createdBy} · {new Date(version.createdAt).toLocaleString()}</dd></div>
                <div><dt className="text-muted-foreground">Capabilities</dt><dd className="mt-1 font-mono text-foreground">{JSON.stringify(ir?.capabilities ?? [])}</dd></div>
                <div><dt className="text-muted-foreground">Budgets</dt><dd className="mt-1 whitespace-pre-wrap font-mono text-foreground">{JSON.stringify(ir?.budgets ?? {}, null, 2)}</dd></div>
                <div><dt className="text-muted-foreground">Inputs / outputs</dt><dd className="mt-1 whitespace-pre-wrap font-mono text-foreground">{JSON.stringify({ inputs: ir?.inputs ?? {}, outputs: ir?.outputs ?? {} }, null, 2)}</dd></div>
              </dl>
            </section>
          </div>

          <section className="pc-panel p-4" aria-labelledby="promotion-title">
            <div className="flex items-center gap-2"><ShieldCheck className="size-4 text-emerald-600" aria-hidden="true" /><h2 id="promotion-title" className="text-sm font-medium text-foreground">Promotion evidence</h2></div>
            <div className="mt-3 space-y-2">
              {version.promotionEvents.map((event) => (
                <div key={event.id} className="rounded-lg border border-admin-border bg-muted/20 p-3 text-xs">
                  <div className="flex flex-wrap items-center justify-between gap-2"><Badge variant="outline">#{event.sequence} · {event.status}</Badge><span className="text-muted-foreground">{event.createdBy} · {new Date(event.createdAt).toLocaleString()}</span></div>
                  <pre className="mt-2 overflow-auto whitespace-pre-wrap font-mono text-muted-foreground">{JSON.stringify(event.evidence, null, 2)}</pre>
                </div>
              ))}
            </div>
          </section>

          <section className="pc-panel p-4" aria-labelledby="diff-title">
            <div className="flex items-center gap-2"><GitCompareArrows className="size-4 text-sky-600" aria-hidden="true" /><h2 id="diff-title" className="text-sm font-medium text-foreground">Version diff</h2></div>
            {previousVersion === null ? <p className="mt-3 text-sm text-muted-foreground">This is the first recorded version.</p> : diff ? (
              <div className="mt-3 space-y-2">
                <p className="text-xs text-muted-foreground">v{diff.leftVersion} → v{diff.rightVersion} · {diff.changes.length} structural changes</p>
                {diff.changes.map((change, index) => (
                  <div key={`${change.path}-${index}`} className="rounded-lg border border-admin-border p-3 text-xs">
                    <p className="font-mono text-foreground">{change.path || "/"}</p>
                    <pre className="mt-2 overflow-auto whitespace-pre-wrap font-mono text-muted-foreground">{JSON.stringify({ left: change.left, right: change.right }, null, 2)}</pre>
                  </div>
                ))}
              </div>
            ) : <Skeleton className="mt-3 h-24 w-full" />}
          </section>

          <details className="pc-panel p-4">
            <summary className="cursor-pointer text-sm font-medium text-foreground">Authored source and canonical IR</summary>
            <div className="mt-4 grid gap-4 xl:grid-cols-2">
              <pre className="max-h-[38rem] overflow-auto whitespace-pre-wrap rounded-lg border border-admin-border bg-muted/20 p-3 font-mono text-xs text-muted-foreground">{version.source}</pre>
              <pre className="max-h-[38rem] overflow-auto whitespace-pre-wrap rounded-lg border border-admin-border bg-muted/20 p-3 font-mono text-xs text-muted-foreground">{JSON.stringify(version.compiledIr, null, 2)}</pre>
            </div>
          </details>
        </>
      )}
    </div>
  );
}

export default function WorkflowDefinitionDetailPage() {
  return (
    <Suspense fallback={<Skeleton className="h-[34rem] w-full rounded-xl border border-admin-border" />}>
      <WorkflowDefinitionDetailContent />
    </Suspense>
  );
}
