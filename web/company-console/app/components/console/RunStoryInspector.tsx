import { Badge } from "@/app/components/ui/badge";
import { evidenceLabel, type RunStory, type RunStoryFrame } from "@/app/lib/run-story";
import { RunStoryFrameOperations } from "@/app/components/console/RunStoryFrameOperations";

function JsonValue({ value }: { value: unknown }) {
  return (
    <pre className="max-h-48 overflow-auto whitespace-pre-wrap break-words rounded border border-admin-border/60 bg-black/20 p-2 font-mono text-[9px] leading-4 text-muted-foreground">
      {JSON.stringify(value, null, 2)}
    </pre>
  );
}

export function RunStoryInspector({
  apiBase,
  companyId,
  story,
  frame,
}: {
  apiBase: string;
  companyId: string;
  story: RunStory;
  frame: RunStoryFrame | null;
}) {
  const receiptCount = Object.values(story.receipts).reduce((total, rows) => total + rows.length, 0);
  return (
    <section aria-labelledby="run-story-inspector-title" className="min-w-0">
      <div className="mb-3 flex items-center justify-between gap-2">
        <h2 id="run-story-inspector-title" className="text-sm font-medium text-foreground">
          {frame ? "Selected frame" : "Run inspector"}
        </h2>
        <Badge variant="secondary" className="font-mono text-[9px]">
          {frame?.status ?? story.projection.mode}
        </Badge>
      </div>
      {frame ? (
        <div className="space-y-3">
          <div>
            <p className="font-mono text-xs text-foreground">{frame.node_id}</p>
            <p className="mt-1 font-mono text-[9px] text-muted-foreground">
              {frame.node_kind} · attempt {frame.attempt} · events {frame.start_event_seq ?? "—"}–{frame.end_event_seq ?? "—"}
            </p>
          </div>
          <dl className="grid grid-cols-2 gap-x-3 gap-y-2 text-[10px]">
            <div><dt className="text-muted-foreground">Producer</dt><dd className="font-mono text-foreground">{frame.producer_actor ?? "—"}</dd></div>
            <div><dt className="text-muted-foreground">Reviewer</dt><dd className="font-mono text-foreground">{frame.reviewer_actor ?? "—"}</dd></div>
            <div><dt className="text-muted-foreground">Child task</dt><dd className="truncate font-mono text-foreground">{frame.node_task_id ?? "—"}</dd></div>
            <div><dt className="text-muted-foreground">Child run</dt><dd className="truncate font-mono text-foreground">{frame.node_run_id ?? "—"}</dd></div>
            <div><dt className="text-muted-foreground">Iteration</dt><dd className="font-mono text-foreground">{frame.iteration_index ?? "—"}</dd></div>
            <div><dt className="text-muted-foreground">Isolation</dt><dd className="truncate font-mono text-foreground">{frame.isolation_key ?? "—"}</dd></div>
          </dl>
          {frame.approval ? <div><p className="mb-1 text-[10px] text-muted-foreground">Approval receipt</p><JsonValue value={frame.approval} /></div> : null}
          {frame.wait ? <div><p className="mb-1 text-[10px] text-muted-foreground">Live wait receipt</p><JsonValue value={frame.wait} /></div> : null}
          {frame.checkpoint ? <div><p className="mb-1 text-[10px] text-muted-foreground">Frame checkpoint</p><JsonValue value={frame.checkpoint} /></div> : null}
          <div><p className="mb-1 text-[10px] text-muted-foreground">Executor evidence</p><JsonValue value={frame.executor_evidence} /></div>
          <div><p className="mb-1 text-[10px] text-muted-foreground">Output references</p><JsonValue value={frame.output_refs} /></div>
          <ul className="space-y-1" aria-label="Selected frame evidence references">
            {frame.evidence_refs.map((ref) => <li key={`${ref.kind}-${ref.id}`} className="font-mono text-[9px] text-muted-foreground">{evidenceLabel(ref)}</li>)}
          </ul>
          <RunStoryFrameOperations apiBase={apiBase} companyId={companyId} runId={story.run.id} frame={frame} />
        </div>
      ) : (
        <div className="space-y-3 text-xs text-muted-foreground">
          <p>No frame can be selected. Server-projected run receipts remain available below.</p>
          <p className="font-mono text-[10px]">{receiptCount} run-level receipts · {story.events.length} raw events</p>
        </div>
      )}
    </section>
  );
}
