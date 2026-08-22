"use client";

import { useState } from "react";
import { Button } from "@/app/components/ui/button";
import { Badge } from "@/app/components/ui/badge";
import {
  fetchFrameOperationPreview,
  type FrameOperationKind,
  type FrameOperationPreview,
  type RunStoryFrame,
} from "@/app/lib/run-story";

const OPERATIONS: FrameOperationKind[] = ["replay", "rewind", "fork"];

function title(value: string) {
  return value.replaceAll("_", " ");
}

export function RunStoryFrameOperations({
  apiBase,
  companyId,
  runId,
  frame,
}: {
  apiBase: string;
  companyId: string;
  runId: string;
  frame: RunStoryFrame;
}) {
  const [operation, setOperation] = useState<FrameOperationKind>("replay");
  const [preview, setPreview] = useState<FrameOperationPreview | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  async function loadPreview() {
    setBusy(true);
    setError("");
    setPreview(null);
    try {
      setPreview(await fetchFrameOperationPreview(apiBase, companyId, runId, frame.id, operation));
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setBusy(false);
    }
  }

  return (
    <section aria-labelledby="frame-operation-title" className="border-t border-admin-border pt-3">
      <div className="flex items-center justify-between gap-2">
        <h3 id="frame-operation-title" className="text-[10px] font-medium uppercase tracking-[0.16em] text-muted-foreground">
          Frame operation
        </h3>
        {preview ? (
          <Badge variant={preview.allowed ? "secondary" : "outline"} className="font-mono text-[9px]">
            {preview.allowed ? "safe to confirm" : "refused"}
          </Badge>
        ) : null}
      </div>
      <div className="mt-2 flex flex-wrap gap-2">
        <select
          aria-label="Frame operation"
          value={operation}
          onChange={(event) => {
            const next = OPERATIONS.find((item) => item === event.target.value);
            if (!next) return;
            setOperation(next);
            setPreview(null);
          }}
          className="h-8 rounded border border-admin-border bg-background px-2 font-mono text-xs text-foreground"
        >
          {OPERATIONS.map((item) => <option key={item} value={item}>{title(item)}</option>)}
        </select>
        <Button size="sm" variant="outline" disabled={busy} onClick={() => void loadPreview()}>
          {busy ? "Planning…" : "Preview state change"}
        </Button>
      </div>
      {error ? <p role="alert" className="mt-2 text-xs text-destructive">{error}</p> : null}
      {preview ? (
        <div className="mt-3 space-y-3 text-[10px]">
          {preview.refusals.length ? (
            <div>
              <p className="text-muted-foreground">Refused because</p>
              <ul className="mt-1 space-y-1 font-mono text-foreground">
                {preview.refusals.map((reason) => <li key={reason}>· {title(reason)}</li>)}
              </ul>
            </div>
          ) : null}
          <dl className="grid grid-cols-2 gap-2">
            {Object.entries(preview.replay_plan.counts).map(([classification, count]) => (
              <div key={classification}>
                <dt className="text-muted-foreground">{title(classification)}</dt>
                <dd className="font-mono text-foreground">{count}</dd>
              </div>
            ))}
          </dl>
          <div>
            <p className="text-muted-foreground">State story</p>
            <p className="mt-1 text-foreground">
              Restore {preview.checkpoint.rewind_point_id ? "the bound broker checkpoint" : "nothing"}; retain source history and receipts; invalidate {preview.state_effects.invalidated_in_successor.length} later frame(s) only in the successor lineage.
            </p>
          </div>
          <div className="rounded border border-admin-border/60 p-2">
            <p className="text-foreground">Confirmation unavailable</p>
            <p className="mt-1 text-muted-foreground">{preview.confirmation.reason}</p>
            <p className="mt-1 font-mono text-[9px] text-muted-foreground">
              {preview.confirmation.required_receipts.join(" · ")}
            </p>
          </div>
        </div>
      ) : null}
    </section>
  );
}
