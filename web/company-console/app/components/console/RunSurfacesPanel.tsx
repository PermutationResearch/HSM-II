"use client";

import Link from "next/link";
import { OpenUIVisual } from "./OpenUIVisual";
import { decodeOpenUISurface } from "@/app/lib/openui-surface-storage";
import { useEffect, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { WorkspaceMarkdownBody } from "@/app/components/console/WorkspaceMarkdownBody";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { companyOsUrl } from "@/app/lib/company-api-url";
import { fetchRunSurfaces, submitSurfaceInput, type CompanySurfaceDocument, type SurfaceNode } from "@/app/lib/company-surface";

function SurfaceInput({ node, submit }: {
  node: Extract<SurfaceNode, { type: "input" }>;
  submit: (key: string, value: string, idempotencyKey: string) => Promise<void>;
}) {
  const [value, setValue] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const idempotencyKey = useRef<string | null>(null);
  return <form className="space-y-2" onSubmit={async (event) => {
    event.preventDefault();
    if (!value.trim() || busy) return;
    setBusy(true); setError(null);
    idempotencyKey.current ??= crypto.randomUUID();
    try { await submit(node.key, value, idempotencyKey.current); setValue(""); idempotencyKey.current = null; }
    catch (cause) { setError(cause instanceof Error ? cause.message : "Surface submit failed"); }
    finally { setBusy(false); }
  }}>
    <label className="block text-sm" htmlFor={`surface-input-${node.key}`}>{node.label}</label>
    <textarea id={`surface-input-${node.key}`} className="w-full rounded border border-admin-border bg-background p-2 text-sm"
      maxLength={node.maxLength} value={value} onChange={(event) => setValue(event.target.value)} />
    <button className="rounded border border-admin-border px-3 py-1 text-sm disabled:opacity-50"
      type="submit" disabled={busy || !value.trim()}>{busy ? "Sending…" : "Send response"}</button>
    {error ? <p role="alert" className="text-xs text-destructive">{error}</p> : null}
  </form>;
}

function SurfaceElement({ node, taskId, submit }: { node: SurfaceNode; taskId?: string | null; submit: (key: string, value: string, idempotencyKey: string) => Promise<void> }) {
  switch (node.type) {
    case "stack":
      return <div className="space-y-3">{node.children.map((child) => <SurfaceElement key={child.key} node={child} taskId={taskId} submit={submit} />)}</div>;
    case "row":
      return <div className="flex flex-wrap gap-3">{node.children.map((child) => <SurfaceElement key={child.key} node={child} taskId={taskId} submit={submit} />)}</div>;
    case "section":
      return <section className="space-y-2 border-t border-admin-border pt-3"><h4 className="text-sm font-medium">{node.title}</h4>{node.children.map((child) => <SurfaceElement key={child.key} node={child} taskId={taskId} submit={submit} />)}</section>;
    case "text": return <p className="whitespace-pre-wrap text-sm leading-6">{node.text}</p>;
    case "markdown": return <WorkspaceMarkdownBody text={node.text} />;
    case "badge": return <span className="inline-flex rounded border border-admin-border px-2 py-1 text-xs">{node.label}</span>;
    case "kv": return <dl className="grid gap-2 sm:grid-cols-2">{node.entries.map((entry, index) => <div key={`${node.key}-${index}`}><dt className="text-xs text-muted-foreground">{entry.label}</dt><dd className="text-sm">{entry.value}</dd></div>)}</dl>;
    case "table": return <div className="overflow-x-auto"><table className="w-full border-collapse text-left text-sm"><thead><tr>{node.columns.map((column, index) => <th key={`${node.key}-col-${index}`} scope="col" className="border-b border-admin-border px-2 py-2 font-medium">{column}</th>)}</tr></thead><tbody>{node.rows.map((row, rowIndex) => <tr key={`${node.key}-row-${rowIndex}`}>{row.map((cell, columnIndex) => <td key={`${node.key}-${rowIndex}-${columnIndex}`} className="border-b border-admin-border/60 px-2 py-2">{cell}</td>)}</tr>)}</tbody></table></div>;
    case "code": return <pre className="overflow-auto rounded bg-black/30 p-3 font-mono text-xs"><code>{node.text}</code></pre>;
    case "diff": return <pre className="overflow-auto rounded bg-black/30 p-3 font-mono text-xs">{node.text}</pre>;
    case "artifactRef": return <p className="text-sm">Artifact: {node.label} <span className="font-mono text-xs text-muted-foreground">{node.artifactId}</span></p>;
    case "resourceRef": return <p className="text-sm">Resource: {node.label} <span className="font-mono text-xs text-muted-foreground">{node.resourceId}</span></p>;
    case "actionRef": return <div className="rounded border border-admin-border p-3 text-sm"><p>{node.label}</p><p className="mt-1 font-mono text-xs text-muted-foreground">Referenced action {node.actionId}</p><Link className="mt-2 inline-block underline underline-offset-2" href={taskId ? `/workspace/approvals?focus=${encodeURIComponent(taskId)}` : "/workspace/approvals"}>Inspect governed approvals</Link></div>;
    case "input": return <SurfaceInput node={node} submit={submit} />;
    case "workspaceRequest": return <div className="rounded border border-admin-border p-3 text-sm">
      <p>{node.label}</p>
      <p className="mt-1 text-xs text-muted-foreground">Open and split requests require an operator action in Company OS Desktop.</p>
    </div>;
    case "unsupported": return <div className="rounded border border-admin-border p-3 text-xs text-muted-foreground">
      Unsupported optional Surface element: {node.sourceType}
    </div>;
  }
}

function SurfaceCard({ surface, apiBase }: { surface: CompanySurfaceDocument; apiBase: string }) {
  const queryClient = useQueryClient();
  const submit = async (key: string, value: string, idempotencyKey: string) => {
    await submitSurfaceInput(apiBase, surface.companyId, surface.id, surface.revision, key, value, idempotencyKey);
    await queryClient.invalidateQueries({ queryKey: ["company-surfaces-v0", apiBase, surface.companyId, surface.content.runId] });
  };
  const visual = decodeOpenUISurface(surface);
  return <article className="rounded border border-admin-border bg-card p-4" data-testid="company-surface">
    <header className="mb-4 flex flex-wrap items-start justify-between gap-2 border-b border-admin-border pb-3">
      <div><p className="text-[10px] uppercase tracking-wider text-muted-foreground">{surface.provenance.kind} supplied Surface · {surface.lifecycle}</p><h3 className="mt-1 text-base font-medium">{surface.content.title}</h3></div>
      <span className="font-mono text-[10px] text-muted-foreground">revision {surface.revision}</span>
    </header>
    {visual ? <OpenUIVisual source={visual.source} surface={{ id: surface.id, companyId: surface.companyId }} /> : <SurfaceElement node={surface.content.tree} taskId={surface.content.taskId} submit={submit} />}
  </article>;
}

export function RunSurfacesPanel({ companyId, runId }: { companyId: string; runId: string }) {
  const { apiBase } = useWorkspace();
  const enabled = process.env.NEXT_PUBLIC_COMPANY_SURFACES === "1";
  const queryClient = useQueryClient();
  const queryKey = ["company-surfaces-v0", apiBase, companyId, runId];
  useEffect(() => {
    if (!enabled || !companyId || !runId) return;
    const url = companyOsUrl(apiBase,
      `/api/company/companies/${encodeURIComponent(companyId)}/surfaces/stream?runId=${encodeURIComponent(runId)}`);
    const source = new EventSource(url, { withCredentials: true });
    const refresh = () => {
      void queryClient.invalidateQueries({ queryKey: ["company-surfaces-v0", apiBase, companyId, runId] });
    };
    source.addEventListener("surface_event", refresh);
    source.addEventListener("surface_snapshot", refresh);
    return () => source.close();
  }, [enabled, apiBase, companyId, runId, queryClient]);
  const query = useQuery({
    queryKey,
    enabled: enabled && Boolean(companyId && runId),
    queryFn: () => fetchRunSurfaces(apiBase, companyId, runId),
    refetchInterval: 10_000,
  });
  if (!enabled || query.isLoading || (query.data?.length === 0 && !query.error)) return null;
  return <section className="space-y-3" aria-labelledby="run-surfaces-title">
    <div><h2 id="run-surfaces-title" className="text-sm font-medium">Run surfaces</h2><p className="text-xs text-muted-foreground">Persistent views supplied by agents. Governed actions open in the approval inbox.</p></div>
    {query.error ? <p role="alert" className="text-xs text-destructive">{query.error instanceof Error ? query.error.message : "Surface read failed"}</p> : null}
    {query.data?.map((surface) => <SurfaceCard key={surface.id} surface={surface} apiBase={apiBase} />)}
  </section>;
}
