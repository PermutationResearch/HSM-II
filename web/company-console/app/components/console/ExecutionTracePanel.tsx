"use client";

import { useCallback, useEffect, useMemo, useState } from "react";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";
import {
  fetchTaskExecutionEvents,
  forkTaskExecution,
  listExecutionBackends,
} from "@/app/lib/execution-controller-client";
import { cn } from "@/app/lib/utils";
import type { JsonObject } from "@/app/lib/json-value";

type ExecutionEvent = {
  seq: number;
  event_type: string;
  actor: string;
  payload: JsonObject;
  created_at?: string;
};

export function ExecutionTracePanel() {
  const { apiBase } = useWorkspace();
  const [taskId, setTaskId] = useState("");
  const [afterSeq, setAfterSeq] = useState(0);
  const [events, setEvents] = useState<ExecutionEvent[]>([]);
  const [lastSeq, setLastSeq] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [backends, setBackends] = useState<{ id: string; label: string; available: boolean }[]>([]);
  const [forkSeq, setForkSeq] = useState("");

  useEffect(() => {
    if (!apiBase) return;
    listExecutionBackends(apiBase)
      .then((r) => setBackends(r.backends))
      .catch(() => setBackends([]));
  }, [apiBase]);

  const load = useCallback(
    async (reset: boolean) => {
      if (!apiBase || !taskId.trim()) return;
      setLoading(true);
      setError(null);
      try {
        const seq = reset ? 0 : afterSeq;
        const res = await fetchTaskExecutionEvents(apiBase, taskId.trim(), seq);
        // SAFETY: fetchTaskExecutionEvents decodes its versioned execution-event rows before returning them.
        const incoming = res.events as ExecutionEvent[];
        setEvents((prev) => (reset ? incoming : [...prev, ...incoming]));
        if (res.last_seq != null) {
          setLastSeq(res.last_seq);
          setAfterSeq(res.last_seq);
        }
      } catch (e) {
        setError(e instanceof Error ? e.message : String(e));
      } finally {
        setLoading(false);
      }
    },
    [apiBase, taskId, afterSeq],
  );

  const onFork = async () => {
    if (!apiBase || !taskId.trim()) return;
    const n = parseInt(forkSeq, 10);
    if (!Number.isFinite(n) || n < 1) {
      setError("fork from_seq must be a positive integer");
      return;
    }
    setError(null);
    try {
      const res = await forkTaskExecution(apiBase, taskId.trim(), n);
      setTaskId(res.dest_task_id);
      setAfterSeq(0);
      setEvents([]);
      await load(true);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  };

  const grouped = useMemo(() => events, [events]);

  return (
    <div className="space-y-4 rounded-lg border border-[#2c2c2e] bg-[#0d0d0f] p-4">
      <div className="flex flex-wrap items-end gap-3">
        <div className="min-w-[280px] flex-1">
          <label className="mb-1 block text-[11px] uppercase tracking-wide text-[#636366]">
            Task ID
          </label>
          <Input
            value={taskId}
            onChange={(e) => setTaskId(e.target.value)}
            placeholder="uuid"
            className="font-mono text-[12px]"
          />
        </div>
        <Button type="button" variant="secondary" disabled={loading} onClick={() => void load(true)}>
          Load trace
        </Button>
        <Button
          type="button"
          variant="outline"
          disabled={loading || !lastSeq}
          onClick={() => void load(false)}
        >
          Catch up (after_seq={afterSeq})
        </Button>
      </div>

      {backends.length > 0 ? (
        <p className="text-[12px] text-[#636366]">
          Backends:{" "}
          {backends
            .filter((b) => b.available)
            .map((b) => b.id)
            .join(", ") || "none configured"}
        </p>
      ) : null}

      <div className="flex flex-wrap items-end gap-2 border-t border-[#2c2c2e] pt-3">
        <div>
          <label className="mb-1 block text-[11px] text-[#636366]">Fork from seq</label>
          <Input
            value={forkSeq}
            onChange={(e) => setForkSeq(e.target.value)}
            placeholder={lastSeq != null ? String(lastSeq) : "12"}
            className="w-24 font-mono text-[12px]"
          />
        </div>
        <Button type="button" variant="outline" onClick={() => void onFork()}>
          Fork task
        </Button>
        {lastSeq != null ? (
          <span className="text-[12px] text-[#8e8e93]">last_seq={lastSeq}</span>
        ) : null}
      </div>

      {error ? <p className="text-[13px] text-red-400">{error}</p> : null}

      <div className="max-h-[480px] overflow-y-auto font-mono text-[11px] leading-relaxed">
        {grouped.length === 0 ? (
          <p className="text-[#636366]">No events yet. Load a task or run execute via controller.</p>
        ) : (
          grouped.map((ev) => (
            <div
              key={`${ev.seq}-${ev.event_type}`}
              className={cn(
                "border-b border-[#1c1c1e] py-2",
                ev.event_type.includes("error") && "text-red-300",
              )}
            >
              <div className="text-[#8e8e93]">
                #{ev.seq} · {ev.event_type} · {ev.actor}
              </div>
              <pre className="mt-1 whitespace-pre-wrap break-all text-[#d1d1d6]">
                {JSON.stringify(ev.payload, null, 0).slice(0, 1200)}
                {JSON.stringify(ev.payload).length > 1200 ? "…" : ""}
              </pre>
            </div>
          ))
        )}
      </div>
    </div>
  );
}
