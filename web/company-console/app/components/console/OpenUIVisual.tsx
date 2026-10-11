"use client";

import { useEffect, useRef, useState } from "react";
import { OPENUI_MAX_SOURCE_BYTES, OPENUI_RENDERER_PATH, openuiFrameDocument } from "@/app/lib/openui-document";
import { isNumberValue, isRecordValue } from "@/app/lib/json-value";

let runtime: Promise<string> | undefined;
function loadRuntime(): Promise<string> {
  runtime ??= fetch(OPENUI_RENDERER_PATH, { credentials: "omit", redirect: "error" })
    .then(async response => {
      if (!response.ok) throw new Error("Visual renderer could not be loaded.");
      return openuiFrameDocument(await response.text());
    }).catch(cause => { runtime = undefined; throw cause; });
  return runtime;
}

export function OpenUIVisual({ source, isStreaming = false }: { source: string; isStreaming?: boolean }) {
  const frame = useRef<HTMLIFrameElement>(null);
  const [document, setDocument] = useState<string>();
  const [error, setError] = useState<string>();
  const [height, setHeight] = useState(240);
  const oversized = new TextEncoder().encode(source).length > OPENUI_MAX_SOURCE_BYTES;
  useEffect(() => {
    if (oversized) return;
    let active = true;
    loadRuntime().then(value => { if (active) { setDocument(value); setError(undefined); } })
      .catch(cause => { if (active) setError(cause instanceof Error ? cause.message : "Visual unavailable."); });
    return () => { active = false; };
  }, [oversized]);
  useEffect(() => {
    const receive = (event: MessageEvent) => {
      if (event.source !== frame.current?.contentWindow || !isRecordValue(event.data) || event.data.type !== "company-os:openui-height") return;
      if (!isNumberValue(event.data.height) || !Number.isFinite(event.data.height)) return;
      setHeight(Math.max(100, Math.min(4000, Math.ceil(event.data.height))));
    };
    window.addEventListener("message", receive);
    return () => window.removeEventListener("message", receive);
  }, []);
  const update = () => {
    if (!oversized) frame.current?.contentWindow?.postMessage({ type: "company-os:openui-render", response: source, isStreaming }, "*");
  };
  useEffect(update, [source, isStreaming, document, oversized]);
  const failure = oversized ? "Visual source exceeds the 256 KiB limit." : error;
  return <figure className="my-3 min-w-0 font-sans" data-testid="openui-visual">
    <figcaption className="mb-2 text-[11px] text-[#999999]">Agent visual{isStreaming ? " · generating" : ""}</figcaption>
    {failure ? <p role="status" className="text-xs text-[#999999]">{failure}</p>
      : document ? <iframe ref={frame} srcDoc={document} sandbox="allow-scripts" referrerPolicy="no-referrer"
          title="Agent-generated visual" onLoad={update} style={{ height }} className="w-full border-0" />
        : <p role="status" className="text-xs text-[#999999]">Loading visual…</p>}
    <details className="mt-2 text-[11px] text-[#999999]"><summary className="cursor-pointer">View visual source</summary><pre>{source}</pre></details>
  </figure>;
}
