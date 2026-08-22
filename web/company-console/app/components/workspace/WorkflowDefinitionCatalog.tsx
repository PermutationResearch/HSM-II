"use client";

import { useEffect, useState } from "react";
import Link from "next/link";
import { Archive, BookOpen, GitCommitHorizontal } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Skeleton } from "@/app/components/ui/skeleton";
import {
  listWorkflowDefinitions,
  type WorkflowDefinitionSummary,
} from "@/app/lib/workflow-definitions";
import { companyScopedWorkflowHref } from "@/app/lib/company-scoped-routes";

export function WorkflowDefinitionCatalog({
  apiBase,
  companyId,
  companySlug,
}: {
  apiBase: string;
  companyId: string;
  companySlug: string;
}) {
  const [definitions, setDefinitions] = useState<WorkflowDefinitionSummary[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const controller = new AbortController();
    setLoading(true);
    setError(null);
    void listWorkflowDefinitions(apiBase, companyId, controller.signal)
      .then(setDefinitions)
      .catch((reason) => {
        if (controller.signal.aborted) return;
        setError(reason instanceof Error ? reason.message : "Workflow catalog failed to load.");
      })
      .finally(() => {
        if (!controller.signal.aborted) setLoading(false);
      });
    return () => controller.abort();
  }, [apiBase, companyId]);

  return (
    <section className="space-y-3" aria-labelledby="workflow-catalog-title">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <p className="pc-page-eyebrow">Versioned definitions</p>
          <h2 id="workflow-catalog-title" className="mt-1 text-lg font-medium text-foreground">
            Workflow catalog
          </h2>
          <p className="mt-1 text-sm text-muted-foreground">
            Immutable company-scoped procedures with exact source and definition hashes.
          </p>
        </div>
        <Badge variant="outline" className="font-mono text-[10px] uppercase tracking-[0.08em]">
          {definitions.length} definitions
        </Badge>
      </div>

      {loading ? (
        <div className="grid gap-3 lg:grid-cols-2 2xl:grid-cols-3">
          {Array.from({ length: 3 }).map((_, index) => (
            <Skeleton key={index} className="h-44 rounded-xl border border-admin-border bg-card" />
          ))}
        </div>
      ) : error ? (
        <div role="alert" className="pc-panel border-destructive/40 p-4 text-sm text-destructive">
          {error}
        </div>
      ) : definitions.length === 0 ? (
        <div className="pc-panel p-5">
          <p className="text-sm font-medium text-foreground">No imported definitions yet</p>
          <p className="mt-1 text-sm text-muted-foreground">
            Validate source above, then import it through the governed definition API. Repository recipes remain source artifacts until imported as immutable company versions.
          </p>
        </div>
      ) : (
        <div className="grid gap-3 lg:grid-cols-2 2xl:grid-cols-3">
          {definitions.map((definition) => (
            <article key={definition.id} className="pc-panel flex min-h-44 flex-col p-4">
              <div className="flex items-start gap-3">
                <span className="rounded-xl border border-admin-border bg-muted/40 p-2">
                  <BookOpen className="size-4 text-sky-600 dark:text-sky-400" aria-hidden="true" />
                </span>
                <div className="min-w-0 flex-1">
                  <h3 className="truncate text-sm font-medium text-foreground">{definition.name}</h3>
                  <p className="mt-0.5 font-mono text-[10px] text-muted-foreground">{definition.slug}</p>
                </div>
                <Badge variant={definition.promotionStatus === "promoted" ? "secondary" : "outline"}>
                  {definition.promotionStatus}
                </Badge>
              </div>
              {definition.description ? (
                <p className="mt-3 line-clamp-2 text-sm text-muted-foreground">{definition.description}</p>
              ) : null}
              <dl className="mt-3 grid gap-2 text-xs text-muted-foreground sm:grid-cols-2">
                <div className="flex items-center gap-1.5">
                  <GitCommitHorizontal className="size-3.5" aria-hidden="true" />
                  <dt className="sr-only">Latest version</dt>
                  <dd>Version {definition.latestVersion}</dd>
                </div>
                <div className="min-w-0">
                  <dt className="sr-only">Definition hash</dt>
                  <dd className="truncate font-mono">{definition.definitionHash.slice(0, 18)}…</dd>
                </div>
              </dl>
              <div className="mt-auto flex items-center gap-2 border-t border-admin-border pt-3">
                <Button size="sm" variant="outline" asChild>
                  <Link href={companyScopedWorkflowHref(companySlug, definition.id)}>Inspect versions</Link>
                </Button>
                {definition.archivedAt ? (
                  <span className="ml-auto inline-flex items-center gap-1 text-xs text-muted-foreground">
                    <Archive className="size-3.5" aria-hidden="true" /> Archived
                  </span>
                ) : null}
              </div>
            </article>
          ))}
        </div>
      )}
    </section>
  );
}
