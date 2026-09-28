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

function recordedNumber(value: number | null | undefined) {
  return value == null ? "Not recorded" : value.toLocaleString();
}

function recordedCurrency(value: number | null, unit: "usd" | "cents") {
  if (value === null) return "Not recorded";
  return unit === "usd" ? `$${value.toFixed(4)}` : `${value.toLocaleString()}¢`;
}

function recordedCharacters(value: number | null) {
  return value === null ? "Not recorded" : `${value.toLocaleString()} chars`;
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
  const receiptCount = Object.values(story.receipts).reduce<number>((total, rows) => total + (Array.isArray(rows) ? rows.length : rows ? 1 : 0), 0);
  const limits = story.effective_run_contract.limits;
  const consumption = story.effective_run_contract.consumption;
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
      <div className="mb-4 rounded border border-admin-border/60 bg-black/10 p-3" data-testid="effective-run-contract">
        <div className="flex items-start justify-between gap-3">
          <div>
            <p className="text-[10px] font-medium uppercase tracking-[0.14em] text-muted-foreground">
              Effective run contract
            </p>
            <p className="mt-1 text-xs text-foreground">{story.effective_run_contract.terminal.label}</p>
            {story.effective_run_contract.terminal.detail_code ? (
              <p className="mt-1 font-mono text-[9px] text-muted-foreground">
                {story.effective_run_contract.terminal.detail_code}
              </p>
            ) : null}
          </div>
          <Badge variant="secondary" className="font-mono text-[9px]">
            {story.effective_run_contract.terminal.code}
          </Badge>
        </div>
        <dl className="mt-3 grid grid-cols-2 gap-x-3 gap-y-2 text-[10px]">
          <div><dt className="text-muted-foreground">Mode</dt><dd className="font-mono text-foreground">{limits.work_mode ?? "Not recorded"}</dd></div>
          <div><dt className="text-muted-foreground">Worker lane</dt><dd className="font-mono text-foreground">{limits.worker_lane ?? "Not recorded"}</dd></div>
          <div><dt className="text-muted-foreground">Tool calls</dt><dd className="font-mono text-foreground">{consumption.tool_calls.toLocaleString()} / {recordedNumber(limits.max_tool_calls)}</dd></div>
          <div><dt className="text-muted-foreground">Context cap</dt><dd className="font-mono text-foreground">{recordedCharacters(limits.max_context_chars)}</dd></div>
          <div><dt className="text-muted-foreground">Evidence cap</dt><dd className="font-mono text-foreground">{recordedNumber(limits.max_evidence_items)}</dd></div>
          <div><dt className="text-muted-foreground">Evidence artifact</dt><dd className="font-mono text-foreground">{limits.require_evidence_artifact === null ? "Not recorded" : limits.require_evidence_artifact ? "Required" : "Not required"}</dd></div>
          <div><dt className="text-muted-foreground">Ralph iterations</dt><dd className="font-mono text-foreground">{recordedNumber(limits.max_ralph_iterations)}</dd></div>
          <div><dt className="text-muted-foreground">Monthly spend limit</dt><dd className="font-mono text-foreground">{recordedCurrency(limits.monthly_spend_cents, "cents")}</dd></div>
          <div><dt className="text-muted-foreground">Retries</dt><dd className="font-mono text-foreground">{consumption.retries.toLocaleString()}</dd></div>
          <div><dt className="text-muted-foreground">Subagent spawns</dt><dd className="font-mono text-foreground">{consumption.subagent_spawns.toLocaleString()}</dd></div>
          <div><dt className="text-muted-foreground">Tokens</dt><dd className="font-mono text-foreground">{recordedNumber(consumption.total_tokens)} total · {recordedNumber(consumption.prompt_tokens)} prompt · {recordedNumber(consumption.completion_tokens)} completion</dd></div>
          <div><dt className="text-muted-foreground">Prompt cache</dt><dd className="font-mono text-foreground">{recordedNumber(consumption.cached_input_tokens)} cached · {recordedNumber(consumption.cache_creation_input_tokens)} cache created</dd></div>
          <div><dt className="text-muted-foreground">Gateway cost</dt><dd className="font-mono text-foreground">{recordedCurrency(consumption.cost_usd, "usd")}</dd></div>
        </dl>
        <ul className="mt-3 space-y-1 border-t border-admin-border/40 pt-2" aria-label="Effective run contract evidence references">
          {story.effective_run_contract.terminal.evidence_refs.map((ref) => (
            <li key={`${ref.kind}-${ref.id}-${ref.event_seq ?? "run"}`} className="font-mono text-[9px] text-muted-foreground">
              {evidenceLabel(ref)}
            </li>
          ))}
        </ul>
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
