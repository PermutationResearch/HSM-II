"use client";

// Dialogue branch viewer (runtime program Task 9, bead hsm-durable-dialogue-storage-emn).
//
// Read the active branch of a session's durable dialogue sidecar and, through
// the governed endpoints, rewind the active leaf or fork a branch into a new
// session. Every mutation is principal-resolved and receipt-backed on the Rust
// side; this surface only drives those endpoints and shows the result.

import { useCallback, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { companyOsUrl } from "@/app/lib/company-api-url";
import { isNumberValue, isRecordValue, isStringValue } from "@/app/lib/json-value";
import type { JsonObject, JsonValue } from "@/app/lib/json-value";

type ThreadEvent = {
  event_id: string;
  parent_id?: string | null;
  sequence: number;
  payload?: JsonObject;
};

type ThreadResponse = {
  session_id: string;
  event_count: number;
  active_branch_len: number;
  active_leaf_id: string | null;
  fork_provenance: { source_session_id?: string; forked_at_event?: string } | null;
  window: ThreadEvent[];
};

function readJsonValue(response: Response): Promise<JsonValue | null> {
  return response.json().catch(() => null);
}

function parseThreadEvent(value: JsonValue): ThreadEvent {
  if (!isRecordValue(value) || !isStringValue(value.event_id) || !isNumberValue(value.sequence)) {
    throw new Error("dialogue response contained an invalid event");
  }
  const parentId = value.parent_id === null || isStringValue(value.parent_id) ? value.parent_id : undefined;
  return {
    event_id: value.event_id,
    parent_id: parentId,
    sequence: value.sequence,
    payload: isRecordValue(value.payload) ? value.payload : undefined,
  };
}

function parseThreadResponse(value: JsonValue | null): ThreadResponse {
  if (
    !isRecordValue(value) ||
    !isStringValue(value.session_id) ||
    !isNumberValue(value.event_count) ||
    !isNumberValue(value.active_branch_len) ||
    !Array.isArray(value.window)
  ) {
    throw new Error("dialogue response was malformed");
  }
  const forkProvenance = isRecordValue(value.fork_provenance)
    ? {
        source_session_id: isStringValue(value.fork_provenance.source_session_id)
          ? value.fork_provenance.source_session_id
          : undefined,
        forked_at_event: isStringValue(value.fork_provenance.forked_at_event)
          ? value.fork_provenance.forked_at_event
          : undefined,
      }
    : null;
  return {
    session_id: value.session_id,
    event_count: value.event_count,
    active_branch_len: value.active_branch_len,
    active_leaf_id: value.active_leaf_id === null || isStringValue(value.active_leaf_id) ? value.active_leaf_id : null,
    fork_provenance: forkProvenance,
    window: value.window.map(parseThreadEvent),
  };
}

async function fetchThread(url: string): Promise<ThreadResponse> {
  const res = await fetch(url, { cache: "no-store" });
  const json = await readJsonValue(res);
  const body = isRecordValue(json) ? json : null;
  if (!res.ok) throw new Error(String(body?.error ?? res.statusText));
  return parseThreadResponse(json);
}

function eventLabel(event: ThreadEvent): string {
  const type = event.payload?.type ?? "event";
  const text = isStringValue(event.payload?.text) ? event.payload.text : null;
  return text ? `${String(type)}: ${text.slice(0, 80)}` : String(type);
}

export function DialogueThreadViewer({ sessionId }: { sessionId: string }) {
  const { apiBase, companyId } = useWorkspace();
  const [actionState, setActionState] = useState<{ ok: boolean; message: string } | null>(null);
  const [forkTarget, setForkTarget] = useState("");
  const [compactSummary, setCompactSummary] = useState("");
  const [compactLossReport, setCompactLossReport] = useState("");
  const [compactTarget, setCompactTarget] = useState("");
  const [compactIdempotencyKey, setCompactIdempotencyKey] = useState<string | null>(null);
  const [compactPending, setCompactPending] = useState(false);
  const enabled = Boolean(companyId && sessionId);

  const base = companyId
    ? `/api/company/companies/${companyId}/dialogue/sessions/${encodeURIComponent(sessionId)}`
    : "";

  const thread = useQuery({
    queryKey: ["hsm", "dialogue-thread", companyId, sessionId],
    enabled,
    queryFn: () => fetchThread(companyOsUrl(apiBase, `${base}/thread?limit=50`)),
    refetchInterval: 20_000,
  });

  const runMutation = useCallback(
    async (path: string, body: JsonObject, label: string) => {
      setActionState(null);
      try {
        const res = await fetch(companyOsUrl(apiBase, `${base}/${path}`), {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify(body),
        });
        const response = await readJsonValue(res);
        const json = isRecordValue(response) ? response : null;
        if (!res.ok) throw new Error(String(json?.error ?? res.statusText));
        setActionState({ ok: true, message: `${label} ok — receipt ${String(json?.receipt_id ?? "").slice(0, 8)}` });
        await thread.refetch();
      } catch (err) {
        setActionState({ ok: false, message: err instanceof Error ? err.message : `${label} failed` });
      }
    },
    [apiBase, base, thread],
  );

  const compactAndContinue = useCallback(async () => {
    const summary = compactSummary.trim();
    if (!summary) {
      setActionState({ ok: false, message: "A compacted summary is required." });
      return;
    }
    const idempotencyKey = compactIdempotencyKey ?? crypto.randomUUID();
    setCompactIdempotencyKey(idempotencyKey);
    setCompactPending(true);
    setActionState(null);
    try {
      const body: JsonObject = {
        idempotency_key: idempotencyKey,
        summary,
        loss_report: compactLossReport.trim(),
      };
      if (compactTarget.trim()) body.target_session_id = compactTarget.trim();
      const res = await fetch(companyOsUrl(apiBase, `${base}/compact-continue`), {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(body),
      });
      const response = await readJsonValue(res);
      const json = isRecordValue(response) ? response : null;
      if (!res.ok) throw new Error(String(json?.error ?? res.statusText));
      if (
        !json ||
        !isStringValue(json.target_session_id) ||
        !isStringValue(json.state) ||
        !isStringValue(json.latest_receipt_id)
      ) {
        throw new Error("Compact & Continue returned an invalid receipt.");
      }
      setActionState({
        ok: true,
        message: `compacted into ${json.target_session_id} — ${json.state} — receipt ${json.latest_receipt_id.slice(0, 8)}`,
      });
      setCompactIdempotencyKey(null);
    } catch (err) {
      setActionState({
        ok: false,
        message: err instanceof Error ? err.message : "Compact & Continue failed",
      });
    } finally {
      setCompactPending(false);
    }
  }, [apiBase, base, compactIdempotencyKey, compactLossReport, compactSummary, compactTarget]);

  if (!companyId) {
    return (
      <p className="text-sm text-muted-foreground" data-testid="dialogue-no-company">
        Select a company to inspect dialogue branches.
      </p>
    );
  }
  if (!sessionId) {
    return <p className="text-sm text-muted-foreground">Enter a session id to load its dialogue branch.</p>;
  }

  const data = thread.data;
  return (
    <div className="space-y-3" data-testid="dialogue-thread-viewer">
      {thread.isLoading ? (
        <p className="text-sm text-muted-foreground">Loading dialogue branch…</p>
      ) : thread.error ? (
        <div className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm">
          {thread.error instanceof Error ? thread.error.message : "Failed to load dialogue thread"}
        </div>
      ) : data ? (
        <>
          <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
            <span className="rounded bg-sky-500/15 px-1.5 py-0.5 font-medium text-sky-600 dark:text-sky-400">
              {data.active_branch_len} on active branch
            </span>
            <span>{data.event_count} total events</span>
            {data.fork_provenance ? (
              <span className="rounded bg-violet-500/15 px-1.5 py-0.5 text-violet-600 dark:text-violet-400">
                forked from {String(data.fork_provenance.source_session_id ?? "?").slice(0, 12)}
              </span>
            ) : null}
            {data.active_leaf_id ? (
              <span className="font-mono text-[10px]">leaf {data.active_leaf_id.slice(0, 8)}</span>
            ) : null}
          </div>

          <ol className="space-y-1" data-testid="dialogue-window">
            {data.window.map((event) => (
              <li key={event.event_id} className="flex items-center gap-2 rounded border border-admin-border bg-background px-2 py-1 text-xs">
                <span className="font-mono text-[10px] text-muted-foreground">#{event.sequence}</span>
                <span className="min-w-0 truncate text-foreground">{eventLabel(event)}</span>
                <button
                  type="button"
                  className="ml-auto rounded border border-admin-border px-1.5 py-0.5 text-[10px] text-muted-foreground hover:bg-white/5"
                  onClick={() => runMutation("rewind", { event_id: event.event_id }, "rewind")}
                  title="Move the active leaf here (nothing is deleted)"
                >
                  rewind here
                </button>
                <button
                  type="button"
                  className="rounded border border-admin-border px-1.5 py-0.5 text-[10px] text-muted-foreground hover:bg-white/5 disabled:opacity-40"
                  disabled={!forkTarget.trim()}
                  onClick={() => runMutation("fork", { event_id: event.event_id, new_session_id: forkTarget.trim() }, "fork")}
                  title="Fork a new session branch at this event"
                >
                  fork here
                </button>
              </li>
            ))}
          </ol>

          <div className="flex flex-wrap items-center gap-2">
            <input
              className="h-8 rounded-md border border-admin-border bg-card px-2 text-xs text-foreground"
              placeholder="new session id to fork into"
              value={forkTarget}
              onChange={(event) => setForkTarget(event.target.value)}
              data-testid="dialogue-fork-target"
            />
            <span className="text-[10px] text-muted-foreground">Fork creates an independent session; the source is untouched.</span>
          </div>

          <section
            className="space-y-2 rounded-lg border border-admin-border bg-card/60 p-3"
            data-testid="dialogue-compact-continue"
          >
            <div>
              <h3 className="text-xs font-semibold text-foreground">Compact &amp; Continue</h3>
              <p className="text-[10px] text-muted-foreground">
                Preserve this source and create a continuation from an explicit compacted summary.
              </p>
            </div>
            <textarea
              className="min-h-20 w-full rounded-md border border-admin-border bg-background px-2 py-1.5 text-xs text-foreground"
              placeholder="Required: durable summary for the continuation"
              value={compactSummary}
              onChange={(event) => {
                setCompactSummary(event.target.value);
                setCompactIdempotencyKey(null);
              }}
              data-testid="dialogue-compact-summary"
            />
            <textarea
              className="min-h-14 w-full rounded-md border border-admin-border bg-background px-2 py-1.5 text-xs text-foreground"
              placeholder="Optional: details omitted or compressed by the summary"
              value={compactLossReport}
              onChange={(event) => {
                setCompactLossReport(event.target.value);
                setCompactIdempotencyKey(null);
              }}
              data-testid="dialogue-compact-loss-report"
            />
            <div className="flex flex-wrap items-center gap-2">
              <input
                className="h-8 min-w-64 rounded-md border border-admin-border bg-background px-2 text-xs text-foreground"
                placeholder="optional continuation session id"
                value={compactTarget}
                onChange={(event) => {
                  setCompactTarget(event.target.value);
                  setCompactIdempotencyKey(null);
                }}
                data-testid="dialogue-compact-target"
              />
              <button
                type="button"
                className="h-8 rounded-md border border-sky-500/40 bg-sky-500/10 px-3 text-xs font-medium text-sky-700 hover:bg-sky-500/15 disabled:cursor-not-allowed disabled:opacity-50 dark:text-sky-300"
                disabled={compactPending || !compactSummary.trim()}
                onClick={compactAndContinue}
                data-testid="dialogue-compact-submit"
              >
                {compactPending ? "Compacting…" : "Compact & Continue"}
              </button>
            </div>
          </section>

          {actionState ? (
            <p
              className={"text-xs " + (actionState.ok ? "text-emerald-600 dark:text-emerald-400" : "text-destructive")}
              data-testid="dialogue-action-state"
            >
              {actionState.message}
            </p>
          ) : null}
        </>
      ) : null}
    </div>
  );
}
