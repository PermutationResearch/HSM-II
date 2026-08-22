"use client";

import Link from "next/link";
import { useEffect, useMemo, useRef, useState } from "react";
import { Gamepad2, Grip, PanelsTopLeft, Play, RotateCcw, Settings2, Upload } from "lucide-react";
import { Button } from "@/app/components/ui/button";
import {
  deterministicMarket,
  emptyGomokuBoard,
  gomokuWinner,
  isDshNativeSurface,
  placeGomokuStone,
  presentationTransform,
  validateDeclarativeCards,
  type DshNativeSurface,
  type GomokuCell,
} from "@/app/lib/dsh-native-port-model";

export type DshNativePort = {
  adaptation_id: string;
  target_ref: string;
  fidelity: "native" | "partial";
  implementation: string;
  surface: string;
  effect_class: "pure" | "read_only";
  permissions: string[];
  contract_validated: boolean;
};

function MiniGomoku() {
  const [board, setBoard] = useState<GomokuCell[]>(() => emptyGomokuBoard());
  const [turn, setTurn] = useState<"black" | "white">("black");
  const winner = gomokuWinner(board);
  return (
    <div>
      <div className="grid max-w-48 grid-cols-9 gap-0.5 rounded bg-amber-950/60 p-1" aria-label="Gomoku board">
        {board.map((cell, index) => (
          <button
            // The cell index is the stable identity of a fixed-size board.
            key={index}
            type="button"
            className="aspect-square rounded-sm bg-amber-200/50 p-0.5 disabled:cursor-default"
            aria-label={`Gomoku cell ${index + 1}${cell ? `, ${cell}` : ""}`}
            disabled={Boolean(cell || winner)}
            onClick={() => {
              setBoard((current) => placeGomokuStone(current, index, turn));
              setTurn((current) => current === "black" ? "white" : "black");
            }}
          >
            {cell ? <span className={`block size-full rounded-full ${cell === "black" ? "bg-black" : "bg-white"}`} /> : null}
          </button>
        ))}
      </div>
      <div className="mt-2 flex items-center justify-between text-[10px] text-muted-foreground">
        <span>{winner ? `${winner} wins` : `${turn} to move`}</span>
        <button type="button" onClick={() => { setBoard(emptyGomokuBoard()); setTurn("black"); }}><RotateCcw className="size-3" /></button>
      </div>
    </div>
  );
}

function SafeCustomElement() {
  const host = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!customElements.get("company-os-capability-card")) {
      customElements.define("company-os-capability-card", class extends HTMLElement {
        connectedCallback() {
          const root = this.shadowRoot ?? this.attachShadow({ mode: "open" });
          root.textContent = "";
          const card = document.createElement("div");
          card.textContent = this.getAttribute("label") ?? "Company OS component";
          card.setAttribute("part", "card");
          card.style.cssText = "border:1px solid #31516b;border-radius:8px;padding:10px;color:#bfe2ff;background:#0b1822;font:12px system-ui";
          root.append(card);
        }
      });
    }
    const element = document.createElement("company-os-capability-card");
    element.setAttribute("label", "Allowlisted custom element · inert properties only");
    host.current?.replaceChildren(element);
  }, []);
  return <div ref={host} />;
}

function PortExperience({ surface, companyId }: { surface: DshNativeSurface; companyId: string }) {
  const storageKey = `hsm:dsh-port-settings:${companyId}`;
  const statusStorageKey = `hsm:dsh-status-label:${companyId}`;
  const [statusLabel, setStatusLabel] = useState("Mapping the company…");
  const [files, setFiles] = useState<string[]>([]);
  const [marketStep, setMarketStep] = useState(0);
  const [sticker, setSticker] = useState("👍");
  const [petMood, setPetMood] = useState("curious");
  const [game, setGame] = useState("Word grid");
  const [video, setVideo] = useState(0);
  const [showAd, setShowAd] = useState(true);
  const cards = useMemo(() => validateDeclarativeCards([
    { kind: "metric", label: "Validated ports", value: "20 / 20" },
    { kind: "bars", label: "Readiness", values: [48, 40, 7] },
    { kind: "prompt", label: "Next action", choices: ["Inspect receipt", "Run validation"] },
    { kind: "scene", label: "Scene", description: "A bounded declarative 3D scene placeholder; no model-authored JavaScript." },
  ]), []);

  if (surface === "operator_tui") return <pre className="overflow-auto rounded bg-black/60 p-3 text-[10px] text-emerald-200">{`COMPANY OS / OPERATOR\n[1] RUNS     healthy\n[2] TASKS    governed\n[3] RECEIPTS append-only\n> keyboard-first Console port`}</pre>;
  if (surface === "status_label") return <label className="block text-xs text-muted-foreground">Thinking label<input className="mt-1 w-full rounded border border-admin-border bg-black/20 px-2 py-1 text-foreground" value={statusLabel} maxLength={80} onChange={(event) => { const value = event.target.value; setStatusLabel(value); localStorage.setItem(statusStorageKey, value); window.dispatchEvent(new CustomEvent("hsm:dsh-status-label", { detail: { companyId, value } })); }} /><span className="mt-2 block text-sky-200">● {statusLabel || "Thinking…"}</span></label>;
  if (surface === "design_canvas") return <div className="rounded border border-dashed border-sky-500/40 p-3 text-xs"><p>Governed design canvas handoff</p><Button asChild size="sm" variant="secondary" className="mt-2"><Link href="/workspace/mission-control">Open review canvas</Link></Button></div>;
  if (surface === "sandboxed_visualization" || surface === "declarative_genui") return <div className="grid gap-2 sm:grid-cols-2">{cards.map((card) => <div key={`${card.kind}:${card.label}`} className="rounded border border-admin-border bg-black/20 p-2 text-xs"><p className="font-medium text-foreground">{card.label}</p>{card.kind === "metric" ? <strong className="text-lg text-sky-200">{card.value}</strong> : null}{card.kind === "bars" ? <div className="mt-2 flex h-10 items-end gap-1">{card.values.map((value, index) => <span key={index} className="w-5 bg-sky-400/70" style={{ height: `${Math.max(4, Math.min(100, value))}%` }} />)}</div> : null}{card.kind === "prompt" ? <div className="mt-2 flex flex-wrap gap-1">{card.choices.map((choice) => <Button key={choice} size="sm" variant="ghost">{choice}</Button>)}</div> : null}{card.kind === "scene" ? <p className="mt-1 text-muted-foreground">{card.description}</p> : null}</div>)}</div>;
  if (surface === "safe_file_drop") return <label className="flex min-h-24 cursor-pointer flex-col items-center justify-center rounded border border-dashed border-admin-border text-xs text-muted-foreground" onDragOver={(event) => event.preventDefault()} onDrop={(event) => { event.preventDefault(); setFiles(Array.from(event.dataTransfer.files).map((file) => `${file.name} · ${file.size} B`)); }}><Upload className="mb-2 size-4" />Drop browser File handles; host paths stay private<input type="file" multiple className="sr-only" onChange={(event) => setFiles(Array.from(event.target.files ?? []).map((file) => `${file.name} · ${file.size} B`))} />{files.map((file) => <span key={file}>{file}</span>)}</label>;
  if (surface === "capability_settings") return <div className="space-y-2 text-xs"><label className="flex items-center justify-between"><span>Compact mode</span><input type="checkbox" onChange={(event) => localStorage.setItem(storageKey, JSON.stringify({ compact: event.target.checked }))} /></label><p className="text-muted-foreground">Device-local, company-keyed presentation setting. Promotion remains server-governed.</p></div>;
  if (surface === "safe_web_components") return <SafeCustomElement />;
  if (surface === "parody_ads") return showAd ? <div className="relative rounded border-2 border-fuchsia-400 bg-gradient-to-r from-yellow-300 to-cyan-300 p-3 text-center text-xs font-black text-black"><button type="button" className="absolute right-1 top-0 text-[9px]" aria-label="Close parody ad" onClick={() => setShowAd(false)}>×</button>★ FICTIONAL 2005 MEGA CLOUD ★<br />100% more blinking, 0% tracking</div> : <Button size="sm" variant="ghost" onClick={() => setShowAd(true)}>Show fictional ad</Button>;
  if (surface === "gomoku") return <MiniGomoku />;
  if (surface === "paper_market") return <div className="text-xs"><p>HSM Paper Index</p><strong className="text-xl text-emerald-300">${deterministicMarket(42, marketStep).toFixed(2)}</strong><p className="text-muted-foreground">Virtual balance only · no orders · no financial effect</p><Button size="sm" variant="secondary" className="mt-2" onClick={() => setMarketStep((step) => step + 1)}>Next tick</Button></div>;
  if (surface === "emoji_style" || surface === "manners") return <pre className="whitespace-pre-wrap rounded bg-black/20 p-2 text-xs">{presentationTransform("Validation evidence is ready.", surface === "emoji_style" ? "emoji" : "manners")}</pre>;
  if (surface === "minigames" || surface === "generation_games") return <div className="text-xs"><div className="flex gap-1">{["Word grid", "Match 3", "Memory"].map((name) => <Button key={name} size="sm" variant={game === name ? "secondary" : "ghost"} onClick={() => setGame(name)}>{name}</Button>)}</div><p className="mt-2 rounded bg-black/20 p-3"><Gamepad2 className="mr-2 inline size-4" />{game} is ready offline while the agent works.</p></div>;
  if (surface === "sticker_reactions") return <div className="flex gap-2">{["👍", "🎉", "🧠", "🚀"].map((value) => <button key={value} type="button" className={`rounded p-2 text-xl ${sticker === value ? "bg-sky-500/20" : "bg-black/20"}`} onClick={() => setSticker(value)} aria-label={`React ${value}`}>{value}</button>)}</div>;
  if (surface === "desktop_pet") return <button type="button" className="flex items-center gap-3 rounded-full border border-sky-500/30 bg-sky-500/10 px-4 py-2 text-xs motion-safe:transition-transform motion-safe:hover:-translate-y-0.5" onClick={() => setPetMood((mood) => mood === "curious" ? "fed" : "curious")}><Grip className="size-4" /><span className="text-2xl">🐳</span>Whale is {petMood}. Click to feed.</button>;
  if (surface === "auto_chess") return <div className="text-xs"><div className="grid max-w-52 grid-cols-4 gap-1 rounded bg-black/30 p-2">{["♜", "♞", "♝", "♛", "♟", "♟", "♟", "♟"].map((piece, index) => <span key={index} className="grid aspect-square place-items-center rounded bg-white/5 text-lg">{piece}</span>)}</div><Button size="sm" variant="secondary" className="mt-2"><Play className="mr-1 size-3" />Simulate round</Button></div>;
  return <div className="text-xs"><div className="rounded bg-black/30 p-3"><PanelsTopLeft className="mb-2 size-4" /><strong>Approved video {video + 1}</strong><p className="text-muted-foreground">Native controls · no recommender tracking · history stays local</p></div><div className="mt-2 flex gap-1">{[0, 1, 2].map((index) => <Button key={index} size="sm" variant={video === index ? "secondary" : "ghost"} onClick={() => setVideo(index)}>Part {index + 1}</Button>)}</div></div>;
}

export function DshNativePortSurface({ port, companyId, available }: { port: DshNativePort; companyId: string; available: boolean }) {
  if (!isDshNativeSurface(port.surface)) return null;
  return (
    <details className="mt-3 rounded border border-admin-border bg-black/15 p-2" data-dsh-native-port={port.target_ref}>
      <summary className="cursor-pointer text-[10px] font-medium uppercase tracking-wide text-sky-200">
        <Settings2 className="mr-1 inline size-3" />{available ? "Open native port" : "Implementation preview locked"}
      </summary>
      <p className="mt-2 text-[10px] leading-relaxed text-muted-foreground">{port.implementation}</p>
      {available ? <div className="mt-3"><PortExperience surface={port.surface} companyId={companyId} /></div> : <p className="mt-2 text-[10px] text-amber-200/80">Prepare, validate, and promote this company-scoped capability before use.</p>}
    </details>
  );
}
