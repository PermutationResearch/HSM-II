"use client";

import Link from "next/link";
import { useCallback, useEffect, useState } from "react";
import { ExternalLink, RefreshCw } from "lucide-react";
import { TrailGraphView, type GraphLink, type GraphNode, type TrailGraphPayload } from "@/app/components/TrailGraphView";
import { Button } from "@/app/components/ui/button";
import { useWorkspace } from "@/app/context/WorkspaceContext";

function downloadJson(
  filename: string,
  data: TrailGraphPayload | { nodes?: GraphNode[]; links?: GraphLink[] },
) {
  const blob = new Blob([JSON.stringify(data, null, 2)], { type: "application/json" });
  const a = document.createElement("a");
  a.href = URL.createObjectURL(blob);
  a.download = filename;
  a.click();
  URL.revokeObjectURL(a.href);
}

export default function WorkspaceGraphPage() {
  const { apiBase, companyId, companies } = useWorkspace();
  const companyLabel = companies.find((c) => c.id === companyId)?.display_name ?? null;
  const [trailGraph, setTrailGraph] = useState<TrailGraphPayload | null>(null);
  const [hyperFileGraph, setHyperFileGraph] = useState<{
    path: string | null;
    graph: { nodes?: GraphNode[]; links?: GraphLink[] };
    source?: string | null;
  } | null>(null);
  const [hyperHint, setHyperHint] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);

  const load = useCallback(async () => {
    setErr(null);
    setLoading(true);
    try {
      const hyperUrl = new URL(`${apiBase}/api/console/graph/hypergraph`, window.location.origin);
      if (companyId) hyperUrl.searchParams.set("company_id", companyId);
      const [g, hg] = await Promise.all([
        fetch(`${apiBase}/api/console/graph/trail?limit=500`).then((r) => {
          /**
          * Console API may be unavailable if HSM core isn’t running on apiBase.
           */
          if (!r.ok) throw new Error(`trail graph ${r.status}`);
          // SAFETY: the trail graph endpoint returns the TrailGraphPayload consumed by TrailGraphView.
          return r.json() as Promise<TrailGraphPayload>;
        }),
        fetch(hyperUrl.toString()).then((r) => {
          if (!r.ok) throw new Error(`hypergraph ${r.status}`);
          // SAFETY: the hypergraph endpoint owns this optional path/graph/hint/source response shape.
          return r.json() as Promise<{
            path?: string | null;
            graph?: { nodes?: GraphNode[]; links?: GraphLink[] };
            hint?: string;
            source?: string | null;
          }>;
        }),
      ]);
      setTrailGraph(g);
      setHyperFileGraph(
        hg?.graph
          ? {
              path: hg.path ?? null,
              graph: hg.graph ?? {},
              source: hg.source ?? null,
            }
          : null,
      );
      if (hg?.hint && !hg?.path) setHyperHint(String(hg.hint));
      else setHyperHint(null);
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
      setTrailGraph(null);
      setHyperFileGraph(null);
      setHyperHint(null);
    } finally {
      setLoading(false);
    }
  }, [apiBase, companyId]);

  useEffect(() => {
    void load();
  }, [load]);

  const trailHasContent =
    ((trailGraph?.graph?.nodes?.length ?? 0) > 0 || (trailGraph?.graph?.links?.length ?? 0) > 0);
  const fallbackHasContent =
    ((hyperFileGraph?.graph?.nodes?.length ?? 0) > 0 || (hyperFileGraph?.graph?.links?.length ?? 0) > 0);
  const primaryGraph = trailHasContent
    ? trailGraph?.graph
    : fallbackHasContent
      ? {
          nodes: hyperFileGraph?.graph.nodes ?? [],
          links: hyperFileGraph?.graph.links ?? [],
        }
      : undefined;
  const primaryLabel = trailHasContent ? "Task connections" : fallbackHasContent ? "Workspace map" : "Task connections";

  const trailPreviewUrl = `${apiBase}/api/console/graph/trail?limit=500`;
  const hyperPreviewUrl = companyId
    ? `${apiBase}/api/console/graph/hypergraph?company_id=${encodeURIComponent(companyId)}`
    : `${apiBase}/api/console/graph/hypergraph`;

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div>
          <p className="pc-page-eyebrow">Visualization</p>
          <h1 className="pc-page-title">Graph</h1>
          <p className="pc-page-desc">
            See how goals, tasks, and agents connect inside this workspace.
            {companyLabel ? (
              <>
                {" "}
                Showing: <span className="text-foreground/90">{companyLabel}</span>.{" "}
                <Link href="/workspace/intelligence" className="text-primary underline-offset-4 hover:underline">
                  Intelligence
                </Link>{" "}
                has company-specific metrics.
              </>
            ) : null}
          </p>
        </div>
        <Button type="button" variant="outline" size="sm" disabled={loading} onClick={() => void load()}>
          <RefreshCw className={`size-3.5 ${loading ? "animate-spin" : ""}`} />
          Refresh
        </Button>
      </div>

      {err ? (
        <div className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm text-destructive-foreground">
          {err}
        </div>
      ) : null}

        {hyperHint ? (
        <div className="rounded border border-amber-900/40 bg-amber-950/20 px-3 py-2 text-xs text-amber-200">
          {hyperHint}
        </div>
      ) : null}

      {!trailHasContent && fallbackHasContent ? (
        <div className="rounded border border-[#1f3a5f] bg-[#0b1522] px-3 py-2 text-xs text-[#9ecbff]">
          Live relation events have not been recorded yet, so this view is using the workspace map built from your current company records.
        </div>
      ) : null}

      <div className="flex flex-wrap gap-2">
        <Button type="button" variant="secondary" size="sm" asChild>
          <a href={trailPreviewUrl} target="_blank" rel="noreferrer">
            <ExternalLink className="size-3.5" />
            Open trail graph JSON
          </a>
        </Button>
        <Button type="button" variant="secondary" size="sm" asChild>
          <a href={hyperPreviewUrl} target="_blank" rel="noreferrer">
            <ExternalLink className="size-3.5" />
            Open fallback graph JSON
          </a>
        </Button>
        <Button
          type="button"
          variant="outline"
          size="sm"
          disabled={!trailGraph?.graph}
          onClick={() => trailGraph && downloadJson("trail_graph_export.json", trailGraph)}
        >
          Download trail graph
        </Button>
        {hyperFileGraph &&
        ((hyperFileGraph.graph.nodes?.length ?? 0) > 0 || (hyperFileGraph.graph.links?.length ?? 0) > 0) ? (
          <Button
            type="button"
            variant="outline"
            size="sm"
            onClick={() => downloadJson("hyper_graph_export.json", hyperFileGraph.graph)}
          >
            Download current map
          </Button>
        ) : null}
        {hyperFileGraph?.path ? (
          <Button
            type="button"
            variant="ghost"
            size="sm"
            className="font-mono text-xs"
            onClick={() => void navigator.clipboard.writeText(hyperFileGraph.path!)}
          >
            Copy server path
          </Button>
        ) : null}
      </div>

      <div>
        <div className="mb-2 text-xs text-muted-foreground">
          {primaryLabel}
        </div>
        {loading ? (
          <div className="rounded border border-admin-border bg-card p-8 text-sm text-muted-foreground">Loading graph…</div>
        ) : (
          <TrailGraphView
            graph={primaryGraph}
            emptyClassName="rounded border border-admin-border bg-card p-8 text-center text-sm text-muted-foreground"
          />
        )}
      </div>

      {trailHasContent &&
      hyperFileGraph?.path &&
      ((hyperFileGraph.graph.nodes?.length ?? 0) > 0 || (hyperFileGraph.graph.links?.length ?? 0) > 0) ? (
        <div>
          <div className="mb-2 mt-8 text-xs text-muted-foreground">
            Saved snapshot
          </div>
          <TrailGraphView
            graph={{
              nodes: hyperFileGraph.graph.nodes ?? [],
              links: hyperFileGraph.graph.links ?? [],
            }}
            emptyClassName="rounded border border-admin-border bg-card p-8 text-center text-sm text-muted-foreground"
          />
        </div>
      ) : null}
    </div>
  );
}
