"use client";

import { createContext, useContext, useEffect, useRef, useState } from "react";
import { OPENUI_MAX_SOURCE_BYTES, OPENUI_RENDERER_PATH, openuiFrameDocument } from "@/app/lib/openui-document";
import { isNumberValue, isRecordValue, isStringValue, type JsonObject, type JsonValue } from "@/app/lib/json-value";

export const OpenUICompanyContext = createContext<string | undefined>(undefined);
let runtime: Promise<string> | undefined;
function loadRuntime(): Promise<string> {
  runtime ??= fetch(OPENUI_RENDERER_PATH, { credentials: "omit", redirect: "error" })
    .then(async response => {
      if (!response.ok) throw new Error("Visual renderer could not be loaded.");
      return openuiFrameDocument(await response.text());
    }).catch(cause => { runtime = undefined; throw cause; });
  return runtime;
}
class VisualRequestError extends Error {
  status: number;
  constructor(message: string, status: number) { super(message); this.status = status; }
}
async function request(body: JsonObject) {
  const response = await fetch('/api/openui', { method: 'POST', credentials: 'same-origin',
    headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
  const data: unknown = await response.json();
  if (!isRecordValue(data)) throw new Error('Invalid visual response');
  if (!response.ok) throw new VisualRequestError(isStringValue(data.error) ? data.error : 'Visual request failed', response.status);
  return data;
}

export function OpenUIVisual({ source, isStreaming = false, surface }: {
  source: string; isStreaming?: boolean; surface?: { id: string; companyId: string };
}) {
  const companyId = useContext(OpenUICompanyContext) ?? surface?.companyId;
  const frame = useRef<HTMLIFrameElement>(null);
  const [document, setDocument] = useState<string>();
  const [compiled, setCompiled] = useState<unknown>();
  const [error, setError] = useState<string>();
  const [height, setHeight] = useState(240);
  const [busy, setBusy] = useState(false);
  const [status, setStatus] = useState('');
  const state = useRef<JsonObject>({});
  const revision = useRef<number>();
  const pending = useRef<{ signature: string; key: string; revision: number }>();
  const locked = useRef(false);
  const loadedSurface = useRef<string>();
  const identity = `${companyId ?? ""}:${surface?.id ?? "preview"}`;
  useEffect(() => {
    state.current = {}; revision.current = undefined; pending.current = undefined; loadedSurface.current = undefined;
    setCompiled(undefined); setStatus("");
  }, [identity]);
  const oversized = new TextEncoder().encode(source).length > OPENUI_MAX_SOURCE_BYTES;
  useEffect(() => {
    if (oversized) return;
    let active = true;
    loadRuntime().then(value => { if (active) setDocument(value); })
      .catch(cause => { if (active) setError(cause instanceof Error ? cause.message : "Visual unavailable."); });
    return () => { active = false; };
  }, [oversized]);
  useEffect(() => {
    if (oversized) return;
    let active = true;
    const timer = setTimeout(() => {
      const body: JsonObject = surface ? { operation: 'read', companyId: surface.companyId, surfaceId: surface.id }
        : { operation: 'compile', source, isStreaming };
      if (companyId) body.companyId = companyId;
      request(body).then(data => {
        if (!active) return;
        if (surface) {
          if (!isRecordValue(data.state) || !isRecordValue(data.surface) || !isNumberValue(data.surface.revision)) throw new Error('Invalid saved visual');
          if (loadedSurface.current !== identity) {
            state.current = data.state;
            loadedSurface.current = identity;
          }
          if (!locked.current && !pending.current) revision.current = data.surface.revision;
        }
        setCompiled(data.document); setError(undefined);
      }).catch(cause => { if (active) { setCompiled(undefined); setError(cause instanceof Error ? cause.message : 'Visual compilation failed'); } });
    }, isStreaming ? 150 : 0);
    return () => { active = false; clearTimeout(timer); };
  }, [source, isStreaming, oversized, companyId, surface?.id, surface?.companyId]);
  const update = () => {
    if (compiled && !oversized) frame.current?.contentWindow?.postMessage({
      type: 'company-os:openui-compiled', document: compiled, state: state.current,
      canSubmit: Boolean(surface && !isStreaming && !busy),
    }, '*');
  };
  useEffect(update, [compiled, document, oversized, busy, isStreaming]);
  const action = async (operation: 'save' | 'submit', formId: string, values: JsonValue) => {
    if (!surface || locked.current || isStreaming || revision.current === undefined) return false;
    locked.current = true; setBusy(true); setError(undefined);
    const signature = JSON.stringify({ operation, formId, values });
    if (pending.current?.signature !== signature) pending.current = { signature, key: crypto.randomUUID(), revision: revision.current };
    const attempt = pending.current;
    try {
      const result = await request({ operation, companyId: surface.companyId, surfaceId: surface.id,
        expectedRevision: attempt.revision, idempotencyKey: attempt.key, formId, values });
      if (!isNumberValue(result.revision)) throw new Error('Invalid saved revision');
      revision.current = result.revision; pending.current = undefined;
      setStatus(operation === 'save' ? 'Draft saved.' : 'Response queued for the agent.');
      return true;
    } catch (cause) {
      if (cause instanceof VisualRequestError && cause.status === 409) {
        try {
          const fresh = await request({ operation: 'read', companyId: surface.companyId, surfaceId: surface.id });
          if (!isRecordValue(fresh.surface) || !isNumberValue(fresh.surface.revision)) throw new Error('Invalid refreshed revision');
          revision.current = fresh.surface.revision; pending.current = undefined;
          setCompiled(fresh.document);
          setError('This view changed. Your edits are retained; review the updated view and try again.');
        } catch (refreshError) { setError(refreshError instanceof Error ? refreshError.message : 'Could not refresh the view'); }
      } else setError(cause instanceof Error ? cause.message : 'Visual action failed');
      return false;
    }
    finally { locked.current = false; setBusy(false); }
  };
  useEffect(() => {
    const receive = (event: MessageEvent) => {
      if (event.source !== frame.current?.contentWindow || !isRecordValue(event.data)) return;
      const data = event.data;
      if (data.type === 'company-os:openui-height' && isNumberValue(data.height) && Number.isFinite(data.height)) {
        setHeight(Math.max(100, Math.min(4000, Math.ceil(data.height))));
      } else if (data.type === 'company-os:openui-state' && isRecordValue(data.state)) {
        if (new TextEncoder().encode(JSON.stringify(data.state)).length <= 96 * 1024) state.current = data.state;
      } else if (data.type === 'company-os:openui-submit' && isStringValue(data.formId)) {
        void action('submit', data.formId, data.values ?? null);
      }
    };
    window.addEventListener('message', receive);
    return () => window.removeEventListener('message', receive);
  }, [surface?.id, surface?.companyId, isStreaming]);
  const failure = oversized ? "Visual source exceeds the 256 KiB limit." : error;
  return <figure className="my-3 min-w-0 font-sans" data-testid="openui-visual">
    <figcaption className="mb-2 text-[11px] text-[#999999]">Agent visual{isStreaming ? " · generating" : ""}</figcaption>
    {failure ? <p role="status" className="text-xs text-[#999999]">{failure}</p> : null}
    {document && compiled ? <iframe ref={frame} srcDoc={document} sandbox="allow-scripts" referrerPolicy="no-referrer"
      title="Agent-generated visual" onLoad={update} style={{ height }} className="w-full border-0" />
      : !failure ? <p role="status" className="text-xs text-[#999999]">Loading visual…</p> : null}
    {surface ? <div className="mt-2 flex gap-2">
      <button type="button" disabled={busy || !compiled} onClick={async () => {
        for (const [formId, values] of Object.entries(state.current)) {
          if (!await action('save', formId, values)) break;
        }
      }}>Save draft</button>
      <span role="status">{busy ? 'Saving…' : status}</span>
    </div> : null}
    <details className="mt-2 text-[11px] text-[#999999]"><summary className="cursor-pointer">View visual source</summary><pre>{source}</pre></details>
  </figure>;
}
