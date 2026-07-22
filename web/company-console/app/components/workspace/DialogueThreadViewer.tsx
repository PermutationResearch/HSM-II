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

type ThreadEvent = {
  event_id: string;
  parent_id?: string | null;
  sequence: number;
  payload?: { type?: string } & Record<string, unknown>;
};

type ThreadResponse = {
  session_id: string;
  event_count: number;
  active_branch_len: number;
  active_leaf_id: string | null;
  fork_provenance: { source_session_id?: string; forked_at_event?: string } | null;
  window: ThreadEvent[];
};

async function fetchThread(url: string): Promise<ThreadResponse> {
  const res = await fetch(url, { cache: "no-store" });
  const json = (await res.json().catch(() => ({}))) as Record<string, unknown>;
  if (!res.ok) throw new Error(String(json.error ?? res.statusText));
  return json as unknown as ThreadResponse;
}

function eventLabel(event: ThreadEvent): string {
  const type = event.payload?.type ?? "event";
  const text = typeof event.payload?.text === "string" ? event.payload.text : null;
  return text ? `${type}: ${text.slice(0, 80)}` : type;
}

export function DialogueThreadViewer({ sessionId }: { sessionId: string }) {
  const { apiBase, companyId } = useWorkspace();
  const [actionState, setActionState] = useState<{ ok: boolean; message: string } | null>(null);
  const [forkTarget, setForkTarget] = useState("");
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
    async (path: string, body: Record<string, unknown>, label: string) => {
      setActionState(null);
      try {
        const res = await fetch(companyOsUrl(apiBase, `${base}/${path}`), {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify(body),
        });
        const json = (await res.json().catch(() => ({}))) as Record<string, unknown>;
        if (!res.ok) throw new Error(String(json.error ?? res.statusText));
        setActionState({ ok: true, message: `${label} ok — receipt ${String(json.receipt_id ?? "").slice(0, 8)}` });
        await thread.refetch();
      } catch (err) {
        setActionState({ ok: false, message: err instanceof Error ? err.message : `${label} failed` });
      }
    },
    [apiBase, base, thread],
  );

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
