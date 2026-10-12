"use client";

/**
 * RunLiveAttachPane — read-only live attach to a running agent's output.
 *
 * Streams GET /api/company/companies/:id/runs/:runId/attach (SSE): one
 * `attached` event with replay metadata, redacted scrollback, then the live
 * tail. Loss is explicit (`gap`), and `closed` means the run's loop ended.
 * Attaching is a deliberate operator action (it is receipted server-side), so
 * the stream only opens on click — never automatically.
 *
 * Parsed with fetch + ReadableStream rather than EventSource: a refusal
 * (404 unknown run, 409 no live session) carries a real status and body this
 * way, instead of EventSource's anonymous error event.
 */

import { useCallback, useEffect, useRef, useState } from "react";
import { AlertCircle, CircleDot, Radio, SendHorizonal, Square } from "lucide-react";
import { getConsoleApiBase } from "@/app/lib/console-api-base";
import { isNumberValue, isStringValue } from "@/app/lib/json-value";
import { asObject } from "@/app/lib/runtime-contract";
import {
  appendLiveOutput,
  MAX_LIVE_OUTPUT_EVENT_CHARS,
  type LiveOutputView,
} from "@/app/lib/run-live-output";
import { Button } from "@/app/components/ui/button";
import { cn } from "@/app/lib/utils";

type AttachState =
  | { kind: "idle" }
  | { kind: "connecting" }
  | { kind: "live"; replayedChunks: number; evictedBeforeAttach: number }
  | { kind: "closed" }
  | { kind: "failed"; message: string }
  | { kind: "refused"; message: string };

type SteerRequest = {
  text?: string;
  focus?: string;
};

function parseSseBlock(block: string): { event: string; data: string } | null {
  let event = "message";
  const data: string[] = [];
  for (const line of block.split("\n")) {
    if (line.startsWith("event:")) event = line.slice(6).trim();
    else if (line.startsWith("data:")) data.push(line.slice(5).trimStart());
  }
  if (data.length === 0) return null;
  return { event, data: data.join("\n") };
}

export function RunLiveAttachPane({
  companyId,
  runId,
}: {
  companyId: string;
  runId: string;
}) {
  const apiBase = getConsoleApiBase();
  const [state, setState] = useState<AttachState>({ kind: "idle" });
  const [output, setOutput] = useState<LiveOutputView>({ lines: [], chars: 0, omitted: 0 });
  const [gaps, setGaps] = useState(0);
  const [steerText, setSteerText] = useState("");
  const [steerFocus, setSteerFocus] = useState("");
  const [steerBusy, setSteerBusy] = useState(false);
  const [steerNote, setSteerNote] = useState<string | null>(null);
  const abortRef = useRef<AbortController | null>(null);
  const seqRef = useRef(0);
  const scrollRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => () => abortRef.current?.abort(), []);

  useEffect(() => {
    const el = scrollRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [output]);

  const detach = useCallback(() => {
    abortRef.current?.abort();
    abortRef.current = null;
    setState((prev) => (prev.kind === "live" || prev.kind === "connecting" ? { kind: "closed" } : prev));
  }, []);

  const handleEvent = useCallback((event: string, data: string) => {
    if (event === "attached") {
      let replayedChunks = 0;
      let evictedBeforeAttach = 0;
      try {
        const meta = asObject(JSON.parse(data));
        if (isNumberValue(meta?.replayed_chunks)) replayedChunks = meta.replayed_chunks;
        if (isNumberValue(meta?.evicted_before_attach)) evictedBeforeAttach = meta.evicted_before_attach;
      } catch {
        // metadata is advisory; the stream is still usable
      }
      setState({ kind: "live", replayedChunks, evictedBeforeAttach });
      return;
    }
    if (event === "output") {
      let stream = "assistant";
      let text = data;
      try {
        const parsed = asObject(JSON.parse(data));
        if (isStringValue(parsed?.s)) stream = parsed.s;
        if (isStringValue(parsed?.t)) text = parsed.t;
      } catch {
        // fall through: render the raw payload rather than dropping it
      }
      seqRef.current += 1;
      const line = { seq: seqRef.current, stream, text };
      setOutput((prev) => appendLiveOutput(prev, line));
      return;
    }
    if (event === "gap") {
      setGaps((prev) => prev + 1);
      seqRef.current += 1;
      const line = { seq: seqRef.current, stream: "gap", text: "— output lost (viewer lagged) —" };
      setOutput((prev) => appendLiveOutput(prev, line));
      return;
    }
    if (event === "closed") {
      setState({ kind: "closed" });
    }
  }, []);

  // Interactive input rides the existing operator steer authority — the pane
  // never writes to the run directly, and a refusal (worker cannot take a
  // mid-run turn, run finished, missing principal token) is shown verbatim.
  const sendSteer = useCallback(async () => {
    const text = steerText.trim();
    const focus = steerFocus.trim();
    if ((!text && !focus) || steerBusy) return;
    const request: SteerRequest = {};
    if (text) request.text = text;
    if (focus) request.focus = focus;
    setSteerBusy(true);
    setSteerNote(null);
    try {
      const response = await fetch(
        `${apiBase}/api/company/companies/${companyId}/runs/${runId}/steer`,
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify(request),
        },
      );
      if (response.ok) {
        setSteerText("");
        setSteerFocus("");
        setSteerNote("delivered");
      } else {
        let message = `steer refused (${response.status})`;
        try {
          const body = asObject(await response.json());
          if (isStringValue(body?.error)) message = body.error;
        } catch {
          // keep the status-based message
        }
        setSteerNote(message);
      }
    } catch (error) {
      setSteerNote(error instanceof Error ? error.message : "steer failed");
    } finally {
      setSteerBusy(false);
    }
  }, [apiBase, companyId, runId, steerText, steerFocus, steerBusy]);

  const attach = useCallback(async () => {
    abortRef.current?.abort();
    const controller = new AbortController();
    abortRef.current = controller;
    setOutput({ lines: [], chars: 0, omitted: 0 });
    setGaps(0);
    seqRef.current = 0;
    setState({ kind: "connecting" });
    try {
      const response = await fetch(
        `${apiBase}/api/company/companies/${companyId}/runs/${runId}/attach`,
        { signal: controller.signal, headers: { Accept: "text/event-stream" } },
      );
      if (!response.ok || !response.body) {
        let message = `attach refused (${response.status})`;
        try {
          const error = asObject(await response.json())?.error;
          if (isStringValue(error)) message = error;
        } catch {
          // keep the status-based message
        }
        setState({ kind: "refused", message });
        return;
      }
      const reader = response.body.getReader();
      const decoder = new TextDecoder();
      let buffer = "";
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        buffer += decoder.decode(value, { stream: true });
        let boundary = buffer.indexOf("\n\n");
        while (boundary >= 0) {
          if (boundary > MAX_LIVE_OUTPUT_EVENT_CHARS) {
            throw new Error("Live output event exceeded the display limit; stream stopped.");
          }
          const block = buffer.slice(0, boundary);
          buffer = buffer.slice(boundary + 2);
          const parsed = parseSseBlock(block);
          if (parsed) handleEvent(parsed.event, parsed.data);
          boundary = buffer.indexOf("\n\n");
        }
        if (buffer.length > MAX_LIVE_OUTPUT_EVENT_CHARS) {
          throw new Error("Live output event exceeded the display limit; stream stopped.");
        }
      }
      setState((prev) => (prev.kind === "live" ? { kind: "closed" } : prev));
    } catch (error) {
      if (controller.signal.aborted) return;
      controller.abort();
      setState({
        kind: "failed",
        message: error instanceof Error ? error.message : "attach stream failed",
      });
    }
  }, [apiBase, companyId, runId, handleEvent]);

  return (
    <div className="rounded-lg border border-border bg-card">
      <div className="flex items-center justify-between px-3 py-2 border-b border-border">
        <div className="flex items-center gap-2">
          <Radio className="w-3.5 h-3.5 text-muted-foreground" />
          <span className="text-[13px] font-semibold">Live output</span>
          {state.kind === "live" && (
            <span className="flex items-center gap-1 text-[11px] text-emerald-500">
              <CircleDot className="w-3 h-3 animate-pulse" /> attached
              {state.evictedBeforeAttach > 0 && (
                <span className="text-amber-500 ml-1">
                  ({state.evictedBeforeAttach} chunks evicted before attach)
                </span>
              )}
            </span>
          )}
          {state.kind === "closed" && (
            <span className="text-[11px] text-muted-foreground">stream closed</span>
          )}
          {gaps > 0 && (
            <span className="text-[11px] text-amber-500">{gaps} gap{gaps === 1 ? "" : "s"}</span>
          )}
        </div>
        <div className="flex items-center gap-2">
          {state.kind === "live" || state.kind === "connecting" ? (
            <Button size="sm" variant="ghost" onClick={detach} className="h-6 px-2 text-[11px]">
              <Square className="w-3 h-3 mr-1" /> Detach
            </Button>
          ) : (
            <Button size="sm" variant="outline" onClick={attach} className="h-6 px-2 text-[11px]">
              <Radio className="w-3 h-3 mr-1" />
              {state.kind === "closed" || state.kind === "failed" ? "Re-attach" : "Attach live"}
            </Button>
          )}
        </div>
      </div>

      {(state.kind === "refused" || state.kind === "failed") && (
        <div className="flex items-center gap-2 px-3 py-2 text-[12px] text-muted-foreground">
          <AlertCircle className="w-3.5 h-3.5 text-amber-500" />
          {state.message}
        </div>
      )}

      {(state.kind === "live" || state.kind === "closed" || state.kind === "failed") && (
        <div
          ref={scrollRef}
          className="max-h-[320px] overflow-y-auto bg-[#0d0d0d] font-mono text-[12px] leading-relaxed p-3 rounded-b-lg"
        >
          {output.omitted > 0 && (
            <p className="mb-2 text-amber-500">{output.omitted} older output items omitted from this view</p>
          )}
          {output.lines.length === 0 ? (
            <p className="text-gray-600">Waiting for output…</p>
          ) : (
            output.lines.map((line) => (
              <p
                key={line.seq}
                className={cn(
                  "whitespace-pre-wrap break-words",
                  line.stream === "assistant" && "text-gray-200",
                  line.stream === "thinking" && "text-gray-500 italic",
                  line.stream === "tool" && "text-cyan-400",
                  line.stream === "gap" && "text-amber-500",
                )}
              >
                {line.text}
              </p>
            ))
          )}
        </div>
      )}

      {state.kind === "live" && (
        <div className="border-t border-border px-3 py-2">
          <input
            value={steerFocus}
            onChange={(e) => setSteerFocus(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                void sendSteer();
              }
            }}
            placeholder="Optional focus (what should change)…"
            aria-label="Optional steer focus"
            className="mb-1.5 w-full bg-transparent text-[12px] outline-none placeholder:text-muted-foreground"
          />
          <div className="flex items-center gap-2">
            <input
              value={steerText}
              onChange={(e) => setSteerText(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !e.shiftKey) {
                  e.preventDefault();
                  void sendSteer();
                }
              }}
              placeholder="Steer this run (operator guidance, receipted)…"
              className="flex-1 bg-transparent text-[12px] outline-none placeholder:text-muted-foreground"
            />
            <Button
              size="sm"
              variant="ghost"
              onClick={() => void sendSteer()}
              disabled={steerBusy || (!steerText.trim() && !steerFocus.trim())}
              className="h-6 px-2 text-[11px]"
            >
              <SendHorizonal className="w-3 h-3 mr-1" /> Steer
            </Button>
          </div>
          {steerNote && (
            <p
              className={cn(
                "mt-1 text-[11px]",
                steerNote === "delivered" ? "text-emerald-500" : "text-amber-500",
              )}
            >
              {steerNote}
            </p>
          )}
        </div>
      )}
    </div>
  );
}
