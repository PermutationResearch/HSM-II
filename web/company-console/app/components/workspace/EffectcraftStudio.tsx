"use client";

import { useRef, useState } from "react";
import { Button } from "@/app/components/ui/button";
import { applyEffectcraftPlan, parseEffectcraftPlan, type EffectcraftEditor, type EffectcraftPlan } from "@/app/lib/effectcraft-plan";

export function EffectcraftStudio({ requested, onRequest, companyId, brief }: { requested: boolean; onRequest: () => void; companyId: string; brief: string }) {
  const frame = useRef<HTMLIFrameElement>(null);
  const [request, setRequest] = useState("Create an opening title for this video with a smooth fade-in.");
  const [plan, setPlan] = useState<EffectcraftPlan | null>(null);
  const [model, setModel] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [result, setResult] = useState<{ comp: number; preview: string } | null>(null);
  async function draft() {
    setBusy(true); setError(""); setPlan(null); setResult(null);
    try {
      const response = await fetch("/api/video-studio/effectcraft", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ companyId, request, brief }), signal: AbortSignal.timeout(55000) });
      const payload = await response.json();
      if (!response.ok) throw new Error(payload.error || "Generation failed.");
      setPlan(parseEffectcraftPlan(payload.plan)); setModel(payload.model); onRequest();
    } catch (failure) { setError(failure instanceof Error ? failure.message : "Generation failed."); }
    finally { setBusy(false); }
  }
  async function apply() {
    if (!plan) return;
    setBusy(true); setError(""); setResult(null);
    try {
      // SAFETY: the pinned same-origin EffectCraft frame exposes this editor API; its readiness is checked below.
      const editor = (frame.current?.contentWindow as (Window & { effectcraft?: EffectcraftEditor }) | null)?.effectcraft;
      if (!editor) throw new Error("EffectCraft is still loading. Wait for the editor, then apply again.");
      setResult(await applyEffectcraftPlan(editor, plan));
    } catch (failure) { setError(`${failure instanceof Error ? failure.message : "Application failed."} If work was partially created, inspect it in the editor before retrying.`); }
    finally { setBusy(false); }
  }
  return <section id="effectcraft-editor" className="border-y border-[color:var(--apple-separator)]" aria-labelledby="effectcraft-editor-heading">
    <div className="flex items-center justify-between gap-3 p-4">
      <h2 id="effectcraft-editor-heading" className="text-lg font-semibold">EffectCraft / Effects and compositing</h2>
      <Button size="sm" variant="outline" onClick={onRequest} disabled={requested}>{requested ? "Editor open" : "Load EffectCraft"}</Button>
    </div>
    <div className="space-y-3 px-4 pb-4">
      <label className="block text-sm" htmlFor="effectcraft-request">Describe the titles you want. AI uses your selected task brief.</label>
      <textarea id="effectcraft-request" className="w-full rounded border bg-transparent p-3 text-sm" rows={2} maxLength={2000} value={request} onChange={(event) => setRequest(event.target.value)} />
      <Button size="sm" onClick={draft} disabled={busy || !companyId || !request.trim()}>{busy ? "Working…" : "Draft titles with AI"}</Button>
      {plan && <div className="space-y-2 rounded border p-3 text-sm">
        <p>{plan.summary}</p><p><strong>{plan.title}</strong>{plan.subtitle ? ` — ${plan.subtitle}` : ""}</p>
        <p>{plan.duration}s · Fade {plan.fadeIn}s · {plan.background} / {plan.foreground} · Model: {model}</p>
        <Button size="sm" onClick={apply} disabled={busy}>Apply as editable layers</Button>
        <p className="text-xs">Creates a new composition. Adjust its text, colors and timing in the editor, then save your project or render a video.</p>
      </div>}
      {error && <p role="alert" className="text-sm text-red-500">{error}</p>}
      {result && <div role="status"><p className="text-sm">Composition {result.comp} created with editable titles and fade keyframes.</p>{/* Base64 PNG comes from the local editor renderer. */}<img src={result.preview} alt="Rendered EffectCraft composition preview" className="mt-2 max-w-full rounded border" /></div>}
    </div>
    {requested ? <iframe ref={frame} title="EffectCraft effects editor" src="/vendor/effectcraft/0.4.0/index.html?nosw&nogpuworkers" className="h-[720px] w-full border-0 bg-black" allow="fullscreen; clipboard-read; clipboard-write" allowFullScreen /> : <p className="px-4 pb-4 text-sm text-[color:var(--apple-secondary-label)]">Load the editor to create titles, layer footage, and render effects here in Video Studio.</p>}
  </section>;
}
