"use client";

import { useRef, useState } from "react";
import { CheckCircle2, ChevronRight, FileCode2 } from "lucide-react";
import { Button } from "@/app/components/ui/button";
import {
  previewWorkflowDefinition,
  type WorkflowDefinitionPreview,
  type WorkflowPreviewTreeNode,
} from "@/app/lib/workflow-authoring-preview";

const PUBLISHED_WORKFLOW_EXAMPLE = `---
name: Implement reviewed change
version: 1
driPolicy: owning-dri
capabilities: [code, review]
budgets:
  maxTokens: 12000
  maxSpendMicros: 500000
  maxDurationSeconds: 1800
  maxParallelism: 4
---

\`\`\`hsm-workflow
<Sequence id="root">
  <Task id="implement" profile="auto" output="implementation" capabilities="code,tests" tools="editor,shell" sandbox="workspace" egress="restricted" contextBudgetTokens="8000" tokenBudget="6000" adapterClasses="coding,review" fallback="standard" />
  <Loop id="review-loop" maxIterations="3" until="review.approved">
    <Task id="validate" profile="standard" output="validation" />
    <Review id="review" profile="reviewer" independent="true" />
    <Task id="repair" profile="auto" when="!review.approved" />
  </Loop>
  <Approval id="ship-gate" authority="dri" when="risk.consequential" />
</Sequence>
\`\`\`
`;

function WorkflowTreeItem({ node }: { node: WorkflowPreviewTreeNode }) {
  return (
    <li className="py-1">
      <div className="flex items-center gap-2 text-sm text-foreground">
        <ChevronRight className="size-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />
        <span className="font-medium">{node.label ?? node.id}</span>
        <span className="font-mono text-[10px] uppercase tracking-[0.08em] text-muted-foreground">
          {node.kind}
        </span>
        {node.label ? <span className="font-mono text-xs text-muted-foreground">{node.id}</span> : null}
      </div>
      {node.children.length > 0 ? (
        <ol className="ml-4 border-l border-admin-border pl-3">
          {node.children.map((child) => (
            <WorkflowTreeItem key={child.id} node={child} />
          ))}
        </ol>
      ) : null}
    </li>
  );
}

export function WorkflowAuthoringPreview({
  apiBase,
  companyId,
}: {
  apiBase: string;
  companyId: string;
}) {
  const [source, setSource] = useState(PUBLISHED_WORKFLOW_EXAMPLE);
  const [result, setResult] = useState<WorkflowDefinitionPreview | null>(null);
  const [requestError, setRequestError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const latestRequest = useRef(0);

  async function validatePreview() {
    const requestId = latestRequest.current + 1;
    latestRequest.current = requestId;
    setLoading(true);
    setRequestError(null);
    try {
      const next = await previewWorkflowDefinition(apiBase, companyId, source);
      if (requestId !== latestRequest.current) return;
      setResult(next);
    } catch (error) {
      if (requestId !== latestRequest.current) return;
      setResult(null);
      setRequestError(error instanceof Error ? error.message : "Workflow preview failed.");
    } finally {
      if (requestId === latestRequest.current) setLoading(false);
    }
  }

  const diagnostics = result?.diagnostics ?? [];

  return (
    <section className="pc-panel overflow-hidden" aria-labelledby="workflow-authoring-title">
      <div className="flex flex-wrap items-start justify-between gap-3 border-b border-admin-border p-4">
        <div className="max-w-2xl">
          <p className="pc-page-eyebrow">Read-only authoring</p>
          <h2 id="workflow-authoring-title" className="mt-1 text-lg font-medium text-foreground">
            Definition preview
          </h2>
          <p className="mt-1 text-sm text-muted-foreground">
            Validate declarative source and inspect its canonical tree. Nothing is persisted or started from this panel.
          </p>
        </div>
        <Button type="button" size="sm" onClick={() => void validatePreview()} disabled={loading}>
          <FileCode2 className="size-4" aria-hidden="true" />
          {loading ? "Validating…" : "Validate preview"}
        </Button>
      </div>

      <div className="grid gap-0 lg:grid-cols-2">
        <div className="border-b border-admin-border p-4 lg:border-b-0 lg:border-r">
          <label htmlFor="workflow-authoring-source" className="text-sm font-medium text-foreground">
            Workflow source
          </label>
          <textarea
            id="workflow-authoring-source"
            value={source}
            onChange={(event) => setSource(event.target.value)}
            spellCheck={false}
            className="mt-2 min-h-[32rem] w-full resize-y rounded-lg border border-admin-border bg-background p-3 font-mono text-xs leading-5 text-foreground outline-none focus-visible:ring-2 focus-visible:ring-ring"
          />
        </div>

        <div className="space-y-4 p-4">
          <div aria-live="polite" aria-atomic="true">
            {loading ? <p className="text-sm text-muted-foreground">Compiling preview…</p> : null}
            {requestError ? <p className="text-sm text-destructive">{requestError}</p> : null}
            {result?.valid ? (
              <p className="flex items-center gap-2 text-sm text-emerald-700 dark:text-emerald-300">
                <CheckCircle2 className="size-4" aria-hidden="true" />
                Definition is valid.
              </p>
            ) : null}
            {result && !result.valid ? <p className="text-sm text-destructive">{result.error}</p> : null}
            {diagnostics.length > 0 ? (
              <ul className="mt-3 space-y-2">
                {diagnostics.map((diagnostic, index) => (
                  <li key={`${diagnostic.code}-${diagnostic.span.line}-${diagnostic.span.column}-${index}`} className="text-sm">
                    <span className="font-medium text-foreground">Line {diagnostic.span.line}, column {diagnostic.span.column}:</span>{" "}
                    <span className="text-muted-foreground">{diagnostic.message}</span>
                  </li>
                ))}
              </ul>
            ) : null}
          </div>

          {result?.valid ? (
            <>
              <dl className="grid gap-3 rounded-lg border border-admin-border bg-muted/30 p-3 text-xs sm:grid-cols-2">
                <div>
                  <dt className="text-muted-foreground">Preview schema</dt>
                  <dd className="mt-1 break-all font-mono text-foreground">{result.schema}</dd>
                </div>
                <div>
                  <dt className="text-muted-foreground">Definition schema</dt>
                  <dd className="mt-1 break-all font-mono text-foreground">
                    {String(result.definition.schema ?? "Unknown")}
                  </dd>
                </div>
                <div className="sm:col-span-2">
                  <dt className="text-muted-foreground">Content hash</dt>
                  <dd className="mt-1 break-all font-mono text-foreground">{result.contentHash}</dd>
                </div>
              </dl>

              <div>
                <h3 className="text-sm font-medium text-foreground">Authored tree</h3>
                <ol className="mt-2">
                  <WorkflowTreeItem node={result.tree} />
                </ol>
              </div>

              <details className="rounded-lg border border-admin-border p-3">
                <summary className="cursor-pointer text-sm font-medium text-foreground">Canonical JSON</summary>
                <pre className="mt-3 max-h-80 overflow-auto whitespace-pre-wrap break-words font-mono text-xs leading-5 text-muted-foreground">
                  {result.canonicalJson}
                </pre>
              </details>
            </>
          ) : null}
        </div>
      </div>
    </section>
  );
}
