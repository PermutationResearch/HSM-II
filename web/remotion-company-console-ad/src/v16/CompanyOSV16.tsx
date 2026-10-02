import React from "react";
import { AbsoluteFill, Audio, Sequence, staticFile, useCurrentFrame } from "remotion";
import { Calendar, Check, FileText, FolderOpen, Lock, Mail, MessageCircle, MousePointer2, Phone, Users, X as XIcon } from "lucide-react";
import { GMONO, SANS, SERIF, Sfx, wordAt, wordsFor, type Word } from "./kit";
import { V16_SCENES, type V16SceneId } from "./story";
import { V16_DURATION_FRAMES, V16_SCENE_FRAMES, V16_SCENE_STARTS } from "./timeline";

/**
 * Version XVI: "Company OS in 60 seconds." A voiced explainer after the Boxd.sh
 * one-minute film (a hero object that becomes a field, captions bottom-left with
 * marked key words, an exploded diagram, a time scrub, a logo end card), warmed
 * with the Claude Opus 4.6 film's editorial paper collage, folders and rotating
 * end-card phrases. Key words get a clay marker behind ink text; text is never
 * clay. Word timing is measured (on-device ASR, src/v16/words.ts).
 */

type P = { t: number; dur: number; index: number };
const INK = "#1b1a18";
const IVORY = "#f4f1ea";
const PAPER = "#f1efe9";
const NIGHT = "#0f0e0d";
const CLAY = "#c96f4a";
const MUTED = "#8a8478";
const clamp01 = (v: number) => Math.max(0, Math.min(1, v));
const ease = (x: number) => (x < 0.5 ? 8 * x ** 4 : 1 - (-2 * x + 2) ** 4 / 2);
const out = (x: number) => 1 - (1 - clamp01(x)) ** 3;
const hash = (n: number) => { const x = Math.sin(n * 127.1 + 311.7) * 43758.5453; return x - Math.floor(x); };
const k = (t: number, at: number, len: number) => clamp01((t - at) / len);

/* ------------------------------ backgrounds ------------------------------ */

const Dark: React.FC<{ glow?: number; x?: string; y?: string }> = ({ glow = 1, x = "50%", y = "45%" }) => (
  <>
    <AbsoluteFill style={{ background: NIGHT }} />
    <AbsoluteFill style={{ background: `radial-gradient(42% 48% at ${x} ${y}, rgba(201,111,74,${0.42 * glow}), rgba(120,50,30,${0.12 * glow}) 45%, rgba(0,0,0,0) 75%)` }} />
  </>
);
const Light: React.FC = () => (
  <AbsoluteFill style={{ background: `radial-gradient(80% 70% at 50% 40%, #f7f5f0 0%, ${PAPER} 70%)` }} />
);

/* ------------------------------ captions (Boxd grammar) ------------------------------ */

const norm = (text: string) => text.toLowerCase().replace(/[^a-z0-9']/g, "");
const Caption: React.FC<{ words: Word[]; t: number; dark: boolean; keys: readonly string[] }> = ({ words, t, dark, keys }) => (
  <div style={{ position: "absolute", left: 110, bottom: 96, width: 1180, fontFamily: SANS, fontSize: 40, lineHeight: 1.32, letterSpacing: "-0.015em", fontWeight: 500 }}>
    {words.map((word, i) => {
      const appear = k(t, word.at - 3, 6);
      const lit = k(t, word.at, 10);
      const key = keys.includes(norm(word.text));
      const mark = k(t, word.at, 12);
      const base = dark ? [120, 116, 110] : [170, 164, 152];
      const full = dark ? [244, 241, 234] : [27, 26, 24];
      const c = base.map((b, j) => Math.round(b + (full[j] - b) * lit));
      return (
        <span key={i} style={{ position: "relative", display: "inline-block", marginRight: "0.26em", opacity: appear, color: `rgb(${c.join(",")})`, transform: `translateY(${(1 - appear) * 8}px)` }}>
          {key ? <span style={{ position: "absolute", left: -4, right: -4, top: "18%", bottom: "4%", borderRadius: 5, background: dark ? "rgba(201,111,74,.55)" : "rgba(201,111,74,.3)", transformOrigin: "0 50%", transform: `scaleX(${mark})`, zIndex: -1 }} /> : null}
          <span style={{ position: "relative" }}>{word.text}</span>
        </span>
      );
    })}
  </div>
);

/* ------------------------------ isometric tiles ------------------------------ */

const A = Math.cos(Math.PI / 6), B = Math.sin(Math.PI / 6);
type TileProps = { x: number; y: number; z?: number; s?: number; cx: number; cy: number; top: string; left: string; right: string; opacity?: number; h?: number; edge?: string };
/** One rounded-looking iso block at grid (x, y), lifted by z pixels. */
const IsoTile: React.FC<TileProps> = ({ x, y, z = 0, s = 40, cx, cy, top, left, right, opacity = 1, h, edge = "rgba(255,255,255,.08)" }) => {
  const hh = h ?? s * 0.55;
  const px = cx + (x - y) * s * A, py = cy + (x + y) * s * B - z;
  const T = [[px, py - s * B], [px + s * A, py], [px, py + s * B], [px - s * A, py]];
  const L = [[px - s * A, py], [px, py + s * B], [px, py + s * B + hh], [px - s * A, py + hh]];
  const R = [[px + s * A, py], [px, py + s * B], [px, py + s * B + hh], [px + s * A, py + hh]];
  const pts = (p: number[][]) => p.map((q) => q.join(",")).join(" ");
  return (
    <g opacity={opacity}>
      <polygon points={pts(L)} fill={left} />
      <polygon points={pts(R)} fill={right} />
      <polygon points={pts(T)} fill={top} stroke={edge} strokeWidth={1.5} strokeLinejoin="round" />
    </g>
  );
};
const HERO = { top: "#f6f3ec", left: "#d9d3c7", right: "#bcb5a8" };
const DIM = { top: "#6e3a28", left: "#4a2519", right: "#3a1d13" };

/** An organic cluster of tiles (holes and a blob outline, not a grid). */
const FIELD = (() => {
  const cells: { x: number; y: number; seed: number }[] = [];
  for (let x = -9; x <= 9; x += 1) for (let y = -9; y <= 9; y += 1) {
    const d = Math.hypot(x * 1.0, y * 1.25) + Math.sin(x * 0.9 + y * 1.3) * 1.6;
    if (d < 8.4 && hash(x * 31 + y * 7) > 0.18) cells.push({ x, y, seed: hash(x * 13 + y * 17) });
  }
  return cells.sort((a, b) => a.x + a.y - (b.x + b.y));
})();

const Field: React.FC<{ t: number; lit: (cell: { x: number; y: number; seed: number }) => number; cy?: number; s?: number; dimAll?: number; fence?: number }> = ({ t, lit, cy = 470, s = 30, dimAll = 0, fence = -1 }) => (
  <svg width="1920" height="1080" style={{ position: "absolute", inset: 0 }}>
    {FIELD.map((cell) => {
      const on = lit(cell);
      const bob = Math.sin((t + cell.seed * 200) / 30) * 3;
      const blocked = fence >= 0 && cell.x > 3;
      return (
        <IsoTile key={`${cell.x}:${cell.y}`} x={cell.x} y={cell.y} s={s} cx={960} cy={cy} z={on * 26 + bob}
          top={on > 0.5 ? HERO.top : blocked ? "#3b2a24" : DIM.top} left={on > 0.5 ? HERO.left : blocked ? "#261b17" : DIM.left} right={on > 0.5 ? HERO.right : blocked ? "#1d1512" : DIM.right}
          opacity={(0.55 + 0.45 * on) * (1 - dimAll * 0.6)} />
      );
    })}
  </svg>
);

/* ------------------------------ paper & cards ------------------------------ */

const paper = { background: "#fbf9f4", boxShadow: "0 22px 50px rgba(60,40,20,.16), 0 4px 12px rgba(60,40,20,.08)", fontFamily: SANS, color: INK } as const;
const card = { background: "#fffdf9", border: "1px solid rgba(27,26,24,.1)", borderRadius: 18, boxShadow: "0 30px 70px rgba(60,40,20,.14), 0 6px 18px rgba(60,40,20,.06)", fontFamily: SANS, color: INK } as const;
const chip = { display: "inline-flex", alignItems: "center", gap: 8, padding: "8px 14px", borderRadius: 999, border: "1px solid rgba(27,26,24,.14)", background: "#fffdf9", fontFamily: SANS, fontSize: 20, color: INK } as const;
const label = { fontFamily: GMONO, fontSize: 14, letterSpacing: "0.14em", color: MUTED } as const;

/* ------------------------------ scenes ------------------------------ */

function This({ t }: P) {
  const p = out(k(t, 4, 26));
  return (
    <>
      <Dark glow={p} />
      <svg width="1920" height="1080" style={{ position: "absolute", inset: 0, opacity: p }}>
        <IsoTile x={0} y={0} s={120} cx={960} cy={380} z={Math.sin(t / 22) * 10 + (1 - p) * -40} top={HERO.top} left={HERO.left} right={HERO.right} h={70} />
      </svg>
    </>
  );
}

const LAYERS = [
  ["GOALS", "close Q3 books · grow repeat orders", "goals"],
  ["PEOPLE", "your team and your agents · who owns what", "people"],
  ["RULES", "who approves what · what agents can't do", "rules"],
  ["WORK", "every request, task and receipt · one record", "operating"],
] as const;
function System({ t, index }: P) {
  const sep = ease(k(t, wordAt(index, "operating") - 4, 40));
  return (
    <>
      <Light />
      <svg width="1920" height="1080" style={{ position: "absolute", inset: 0 }}>
        {[...LAYERS].reverse().map(([name, , word], r) => {
          const i = 3 - r;
          const on = k(t, wordAt(index, word) - 6, 14);
          const z = (3 - i) * 90 * sep;
          const tone = on > 0.5 ? { top: i === 3 ? CLAY : "#fffdf8", left: i === 3 ? "#a9563a" : "#cfc6b5", right: i === 3 ? "#8a452e" : "#b3a996" } : { top: "#e2dccf", left: "#cdc5b5", right: "#bdb3a1" };
          return <IsoTile key={name} x={0} y={0} s={150} cx={760} cy={600} z={z} h={18} {...tone} edge="rgba(27,26,24,.22)" />;
        })}
        {LAYERS.map(([name, , word], i) => {
          const on = k(t, wordAt(index, word) - 6, 14);
          const y = 600 - (3 - i) * 90 * sep;
          return <line key={name} x1={900} y1={y} x2={1060} y2={y} stroke={INK} strokeOpacity={0.35 * on} strokeWidth={1.2} strokeDasharray="3 5" />;
        })}
      </svg>
      {LAYERS.map(([name, detail, word], i) => {
        const on = out(k(t, wordAt(index, word) - 6, 14));
        return (
          <div key={name} style={{ position: "absolute", left: 1080, top: 600 - (3 - i) * 90 * sep - 28, opacity: on, transform: `translateX(${(1 - on) * 16}px)` }}>
            <div style={{ ...label, fontSize: 17 }}>{name}</div>
            <div style={{ fontFamily: SANS, fontSize: 28, color: INK, marginTop: 4 }}>{detail}</div>
          </div>
        );
      })}
    </>
  );
}

function Requests({ t, index }: P) {
  const fold = ease(k(t, wordAt(index, "task") - 10, 26));
  const items = [
    { at: wordAt(index, "email") - 8, x: 260, y: 200, r: -5, el: (
      <div style={{ ...paper, width: 420, padding: "22px 26px", borderRadius: 4 }}>
        <div style={{ display: "flex", alignItems: "center", gap: 10, fontSize: 16, color: MUTED }}><Mail size={18} /> From Northwind Supply · 09:12</div>
        <div style={{ marginTop: 10, fontSize: 24, fontWeight: 600 }}>Invoice 2291 · due Oct 30</div>
        {[92, 80, 64].map((w0, i) => <div key={i} style={{ marginTop: 10, height: 8, width: `${w0}%`, borderRadius: 4, background: "#e4ded2" }} />)}
      </div>) },
    { at: wordAt(index, "call") - 8, x: 780, y: 360, r: 4, el: (
      <div style={{ ...paper, width: 380, padding: "22px 26px", borderRadius: 2, background: "#f6ecc9", backgroundImage: "repeating-linear-gradient(transparent 0 33px, rgba(80,70,40,.18) 33px 34px)" }}>
        <div style={{ display: "flex", alignItems: "center", gap: 10, fontSize: 16, color: "#7a6a40" }}><Phone size={18} /> Call · Omar · 10:05</div>
        <div style={{ marginTop: 12, fontFamily: SERIF, fontStyle: "italic", fontSize: 30, lineHeight: 1.15 }}>Northwind asks when invoice 2291 gets paid</div>
      </div>) },
    { at: wordAt(index, "message") - 8, x: 1300, y: 220, r: -3, el: (
      <div style={{ ...paper, width: 400, padding: "18px 22px", borderRadius: 22 }}>
        <div style={{ display: "flex", alignItems: "center", gap: 10, fontSize: 16, color: MUTED }}><MessageCircle size={18} /> Riverline · 11:20</div>
        <div style={{ marginTop: 8, fontSize: 24 }}>What did we promise on Tuesday?</div>
      </div>) },
  ];
  return (
    <>
      <Light />
      {items.map((item, i) => {
        const p = out(k(t, item.at, 16));
        const targetX = 760 + i * 150, targetY = 560;
        const x = item.x + (targetX - item.x) * fold, y = item.y + (1 - p) * -120 + (targetY - item.y) * fold;
        return (
          <div key={i} style={{ position: "absolute", left: x, top: y, opacity: p * (1 - fold), transform: `rotate(${item.r * (1 - fold) + (1 - p) * 10}deg) scale(${1.3 * (1 - 0.8 * fold)})`, transformOrigin: "50% 50%" }}>{item.el}</div>
        );
      })}
      <svg width="1920" height="1080" style={{ position: "absolute", inset: 0, opacity: fold }}>
        {[0, 1, 2].map((i) => <IsoTile key={i} x={i * 1.6 - 1.6} y={0} s={62} cx={960} cy={560} z={(1 - fold) * 40 + Math.sin((t + i * 20) / 20) * 4} top={CLAY} left="#a9563a" right="#8a452e" />)}
      </svg>
    </>
  );
}

function Owned({ t, index }: P) {
  const p = out(k(t, 2, 18));
  const owner = out(k(t, wordAt(index, "owner") - 4, 12));
  const due = out(k(t, wordAt(index, "deadline") - 4, 12));
  const ev = out(k(t, wordAt(index, "evidence") - 4, 14));
  return (
    <>
      <Light />
      <div style={{ ...card, position: "absolute", left: 460, top: 220, width: 1000, padding: "36px 42px", opacity: p, transform: `translateY(${(1 - p) * 30}px) scale(1.18)`, transformOrigin: "50% 0" }}>
        <div style={label}>TASK #482 · FINANCE</div>
        <div style={{ marginTop: 10, fontSize: 46, fontWeight: 600, letterSpacing: "-0.03em" }}>Pay Northwind invoice 2291</div>
        <div style={{ marginTop: 22, display: "flex", gap: 12 }}>
          <span style={{ ...chip, opacity: owner, transform: `translateY(${(1 - owner) * 10}px)` }}><span style={{ width: 30, height: 30, borderRadius: "50%", background: "#ebe4d6", display: "grid", placeItems: "center", fontSize: 13, fontWeight: 600 }}>LK</span> Owner · Lena K.</span>
          <span style={{ ...chip, opacity: due, transform: `translateY(${(1 - due) * 10}px)` }}><span style={{ width: 9, height: 9, borderRadius: "50%", background: CLAY }} /> Due Oct 30</span>
        </div>
        <div style={{ marginTop: 26, display: "flex", gap: 16, opacity: ev, transform: `translateY(${(1 - ev) * 14}px)` }}>
          {[["invoice-2291.pdf", "from the email"], ["PO-2291.pdf", "found by the finance agent"]].map(([name, note]) => (
            <div key={name} style={{ display: "flex", alignItems: "center", gap: 14, padding: "14px 18px", borderRadius: 14, background: PAPER, border: "1px solid rgba(27,26,24,.08)" }}>
              <FileText size={24} /><div><div style={{ fontSize: 20, fontWeight: 600 }}>{name}</div><div style={{ fontSize: 16, color: MUTED }}>{note}</div></div>
            </div>
          ))}
        </div>
      </div>
    </>
  );
}

function Agents({ t, index }: P) {
  const start = wordAt(index, "agents") - 6;
  const limits = wordAt(index, "limits");
  // Agents light cells in a travelling wave that stays inside the limit line (x <= 3).
  const lit = (cell: { x: number; y: number; seed: number }) => {
    if (cell.x > 3) return 0;
    const reach = (t - start) / 3.2;
    return k(reach, (cell.x + 9) + cell.seed * 4 + Math.abs(cell.y) * 0.4, 3);
  };
  return (
    <>
      <Dark glow={0.8} y="40%" />
      <Field t={t} lit={lit} fence={t >= limits - 4 ? 1 : -1} />
      <svg width="1920" height="1080" style={{ position: "absolute", inset: 0, opacity: k(t, limits - 4, 14) }}>
        <path d={`M ${960 + (3.5 + 9) * 30 * A} ${470 + (3.5 - 9) * 30 * B} L ${960 + (3.5 - 9) * 30 * A} ${470 + (3.5 + 9) * 30 * B}`} stroke={CLAY} strokeWidth={2.5} strokeDasharray="10 8" />
      </svg>
      <div style={{ position: "absolute", left: 1330, top: 520, fontFamily: GMONO, fontSize: 22, letterSpacing: "0.14em", color: "rgba(244,241,234,.8)", opacity: k(t, limits, 12) }}>YOUR LIMIT</div>
    </>
  );
}

function Fence({ t, index }: P) {
  const [, cannot] = wordsFor(index);
  const canChips = [["Read", "read"], ["Draft", "draft"], ["Match", "match"]] as const;
  const noChips = [["Spend money", "spend"], ["Make promises", "promise"]] as const;
  const bounce = t >= cannot[0].at ? Math.abs(Math.sin((t - cannot[0].at) / 6)) * Math.exp(-(t - cannot[0].at) / 18) : 0;
  return (
    <>
      <Dark glow={0.6} y="38%" />
      <Field t={t} lit={(cell) => (cell.x <= 3 && cell.seed > 0.35 ? 1 : 0)} fence={1} dimAll={0.3} />
      <svg width="1920" height="1080" style={{ position: "absolute", inset: 0 }}>
        <IsoTile x={3 - bounce * 0.9} y={-1} s={30} cx={960} cy={470} z={60 + bounce * 40} top={HERO.top} left={HERO.left} right={HERO.right} />
      </svg>
      <div style={{ position: "absolute", left: 0, right: 0, top: 150, display: "flex", justifyContent: "center", gap: 14 }}>
        {canChips.map(([text, word]) => {
          const on = out(k(t, wordAt(index, word) - 4, 10));
          return <span key={text} style={{ ...chip, fontSize: 28, padding: "12px 20px", background: IVORY, opacity: on, transform: `translateY(${(1 - on) * 12}px)` }}><Check size={24} /> {text}</span>;
        })}
        {noChips.map(([text, word]) => {
          const on = out(k(t, wordAt(index, word) - 4, 10));
          return <span key={text} style={{ ...chip, fontSize: 28, padding: "12px 20px", background: "rgba(244,241,234,.12)", color: IVORY, border: "1px solid rgba(244,241,234,.3)", opacity: on, transform: `translateY(${(1 - on) * 12}px)` }}><Lock size={22} /> {text} <XIcon size={20} /></span>;
        })}
      </div>
      <div style={{ position: "absolute", left: 0, right: 0, top: 236, textAlign: "center", fontFamily: GMONO, fontSize: 18, letterSpacing: "0.14em", color: "rgba(244,241,234,.6)", opacity: k(t, wordAt(index, "without"), 12) }}>NOT WITHOUT YOU</div>
    </>
  );
}

function Waits({ t, index }: P) {
  const rise = out(k(t, 4, 28));
  const person = out(k(t, wordAt(index, "person") - 4, 14));
  return (
    <>
      <Dark glow={0.5} y="42%" />
      <Field t={t} lit={() => 0} dimAll={0.55} />
      <svg width="1920" height="1080" style={{ position: "absolute", inset: 0 }}>
        <ellipse cx={960} cy={470} rx={80 + rise * 60} ry={(80 + rise * 60) * 0.5} fill="none" stroke={CLAY} strokeWidth={2} opacity={rise} />
        <IsoTile x={0} y={0} s={46} cx={960} cy={470} z={rise * 150} top={CLAY} left="#a9563a" right="#8a452e" />
      </svg>
      <div style={{ ...card, position: "absolute", left: 1090, top: 250, width: 440, padding: "18px 22px", opacity: rise, transform: `translateX(${(1 - rise) * 20}px)` }}>
        <div style={label}>NEEDS A PERSON</div>
        <div style={{ marginTop: 6, fontSize: 24, fontWeight: 600 }}>Pay Northwind · $4,200</div>
        <div style={{ marginTop: 12, display: "flex", alignItems: "center", gap: 10, opacity: person, fontSize: 19 }}>
          <span style={{ width: 32, height: 32, borderRadius: "50%", background: "#ebe4d6", display: "grid", placeItems: "center", fontSize: 13, fontWeight: 600 }}>M</span> Waiting for Maya
        </div>
      </div>
    </>
  );
}

function Approve({ t, index }: P) {
  const tap = wordAt(index, "tap");
  const pressed = t >= tap;
  const cursor = clamp01((t - (tap - 24)) / 22);
  const receipt = out(k(t, wordAt(index, "receipt") - 10, 26));
  return (
    <>
      <Light />
      <svg width="1920" height="1080" style={{ position: "absolute", inset: 0 }}>
        {[0, 1, 2].map((i) => {
          const p = clamp01((t - tap - i * 7) / 32);
          return p > 0 && p < 1 ? <circle key={i} cx={960} cy={300} r={60 + p * 380} fill="none" stroke={CLAY} strokeWidth={2} opacity={1 - p} /> : null;
        })}
      </svg>
      <div style={{ position: "absolute", left: 960 - 190, top: 256, width: 380, height: 92, borderRadius: 999, background: pressed ? "#fffdf9" : CLAY, border: pressed ? `2px solid ${INK}` : "none", display: "flex", alignItems: "center", justifyContent: "center", gap: 12, fontFamily: SANS, fontSize: 34, fontWeight: 600, color: pressed ? INK : "#fff8f0",
        transform: `scale(${t >= tap - 3 && t < tap + 3 ? 0.94 : 1})`, boxShadow: "0 20px 44px rgba(120,60,30,.22)" }}>
        {pressed ? <><Check size={32} /> Approved</> : "Approve · $4,200"}
      </div>
      {cursor > 0 && t < tap + 20 ? <MousePointer2 size={38} fill="#fff" color={INK} style={{ position: "absolute", left: 1010 + (1 - ease(cursor)) * 300, top: 300 + (1 - ease(cursor)) * 160 }} /> : null}
      <div style={{ position: "absolute", left: 960 - 230, top: 380, width: 460, height: 440 * receipt, overflow: "hidden" }}>
        <div style={{ ...paper, width: 460, padding: "26px 28px", fontFamily: GMONO, fontSize: 18, lineHeight: 1.7, borderRadius: 2, backgroundImage: "radial-gradient(circle at 10px -2px, transparent 7px, #fbf9f4 8px)", backgroundSize: "20px 100%" }}>
          <div style={{ fontSize: 15, letterSpacing: "0.16em", color: MUTED }}>RECEIPT R-4821</div>
          {[["task", "#482 Pay Northwind"], ["approved", "Maya · 07:04"], ["evidence", "2 files"], ["done by", "finance agent"], ["status", "signed ✓"]].map(([key, value]) => (
            <div key={key} style={{ display: "flex", justifyContent: "space-between", borderBottom: "1px dashed rgba(27,26,24,.18)" }}><span style={{ color: MUTED }}>{key}</span><span>{value}</span></div>
          ))}
        </div>
      </div>
      <Sfx at={tap} src="chime" volume={0.35} />
    </>
  );
}

const LOG = [
  ["09:12:04", "inbox agent", "email received from Northwind", "who"],
  ["09:13:40", "finance agent", "matched invoice 2291 to PO-2291", "who"],
  ["11:40:12", "finance agent", "evidence attached · 2 files", "did"],
  ["14:14:40", "Maya", "approved · invoice matches the PO", "why"],
] as const;
function Replay({ t, index }: P) {
  const recorded = wordAt(index, "recorded");
  const run = clamp01((t - recorded) / 60);
  const seconds = Math.round(9 * 3600 + 12 * 60 + 4 + run * (5 * 3600 + 2 * 60 + 36));
  const clock = [Math.floor(seconds / 3600), Math.floor(seconds / 60) % 60, seconds % 60].map((v) => String(v).padStart(2, "0")).join(":");
  const why = wordAt(index, "why");
  return (
    <>
      <Dark glow={0.35} y="30%" />
      <div style={{ position: "absolute", left: 110, top: 110, fontFamily: GMONO, fontSize: 64, color: IVORY, letterSpacing: "0.02em" }}>{clock}</div>
      <div style={{ position: "absolute", left: 110, top: 200, width: 1700, height: 3, background: "rgba(244,241,234,.15)" }}>
        <div style={{ width: `${run * 100}%`, height: "100%", background: CLAY }} />
      </div>
      <div style={{ position: "absolute", left: 110, top: 270, width: 1700, fontFamily: GMONO, fontSize: 26, color: "rgba(244,241,234,.85)" }}>
        {LOG.map(([time, who, what], i) => {
          const on = k(t, recorded + i * 14, 10);
          const highlight = i === 3 && t >= why - 4;
          return (
            <div key={time} style={{ display: "flex", gap: 40, height: 64, alignItems: "center", borderBottom: "1px solid rgba(244,241,234,.08)", opacity: on, transform: `translateX(${(1 - on) * -16}px)` }}>
              <span style={{ width: 170, color: "rgba(244,241,234,.5)" }}>{time}</span>
              <span style={{ width: 260 }}>{who}</span>
              <span style={{ position: "relative" }}>
                {highlight ? <span style={{ position: "absolute", left: -8, right: -8, top: 4, bottom: 4, background: "rgba(201,111,74,.45)", borderRadius: 5, transformOrigin: "0 50%", transform: `scaleX(${k(t, why - 4, 12)})` }} /> : null}
                <span style={{ position: "relative" }}>{what}</span>
              </span>
            </div>
          );
        })}
      </div>
    </>
  );
}

const FOLDERS = [["#d9c7a5", "Finance"], ["#b7c2ad", "Suppliers"], ["#c96f4a", "Northwind"], ["#aab6c2", "Customers"]] as const;
function Memory({ t, index }: P) {
  const file = ease(k(t, wordAt(index, "remembers") - 8, 26));
  return (
    <>
      <Light />
      {FOLDERS.map(([color, name], i) => {
        const p = out(k(t, 2 + i * 5, 16));
        return (
          <div key={name} style={{ position: "absolute", left: 560 + i * 44, top: 330 + i * 70 + (1 - p) * 80, width: 800, height: 380, opacity: p }}>
            <div style={{ position: "absolute", left: 60 + i * 150, top: -38, width: 190, height: 44, borderRadius: "12px 12px 0 0", background: color, fontFamily: SANS, fontSize: 18, fontWeight: 600, color: INK, padding: "10px 18px" }}>{name}</div>
            <div style={{ position: "absolute", inset: 0, borderRadius: "4px 14px 14px 14px", background: color, boxShadow: "0 -6px 20px rgba(60,40,20,.08)" }} />
          </div>
        );
      })}
      <div style={{ ...card, position: "absolute", left: 700 + file * 170, top: 150 + file * 260, width: 560, padding: "20px 24px", transform: `rotate(${-3 + file * 3}deg) scale(${1 - file * 0.12})`, opacity: 1 - clamp01((file - 0.85) / 0.15) * 0.4 }}>
        <div style={label}>REMEMBERED</div>
        <div style={{ marginTop: 6, fontSize: 24, lineHeight: 1.3 }}>Match Northwind invoices to a purchase order before anyone approves.</div>
        <div style={{ marginTop: 8, fontSize: 16, color: MUTED }}>learned from task #482 · reviewed by Lena K.</div>
      </div>
    </>
  );
}

const NODES = [
  ["Email", Mail, -380, -150, "email"],
  ["Calendar", Calendar, 380, -150, "calendar"],
  ["Files", FolderOpen, -380, 170, "files"],
  ["CRM", Users, 380, 170, "crm"],
] as const;
function Connect({ t, index }: P) {
  return (
    <>
      <Dark glow={0.9} y="46%" />
      <svg width="1920" height="1080" style={{ position: "absolute", inset: 0 }}>
        {NODES.map(([name, , dx, dy, word]) => {
          const p = out(k(t, wordAt(index, word) - 6, 16));
          return <line key={name} x1={960} y1={470} x2={960 + dx * p} y2={470 + dy * p} stroke="rgba(244,241,234,.45)" strokeWidth={1.5} strokeDasharray="4 6" />;
        })}
        <IsoTile x={0} y={0} s={80} cx={960} cy={440} z={Math.sin(t / 20) * 6} top={HERO.top} left={HERO.left} right={HERO.right} h={48} />
      </svg>
      {NODES.map(([name, Icon, dx, dy, word]) => {
        const p = out(k(t, wordAt(index, word) - 4, 14));
        return (
          <div key={name} style={{ position: "absolute", left: 960 + dx - 90, top: 470 + dy - 36, width: 180, display: "flex", alignItems: "center", justifyContent: "center", gap: 10, padding: "14px 0", borderRadius: 16, background: "rgba(244,241,234,.1)", border: "1px solid rgba(244,241,234,.22)", color: IVORY, fontFamily: SANS, fontSize: 22, opacity: p, transform: `scale(${0.9 + 0.1 * p})` }}>
            <Icon size={22} /> {name}
          </div>
        );
      })}
    </>
  );
}

const PHRASES = ["AI that works for your company.", "knows who owns what.", "waits for your yes.", "remembers every step."];
function End({ t, index }: P) {
  const [, tagline] = wordsFor(index);
  const first = tagline[0].at - 4;
  const p = out(k(t, 2, 20));
  const slot = t < first ? -1 : Math.min(PHRASES.length - 1, Math.floor((t - first) / 36));
  const local = t - first - slot * 36;
  const settle = t > first + 36 * PHRASES.length + 6;
  const phrase = settle ? PHRASES[0] : slot >= 0 ? PHRASES[slot] : null;
  const pin = settle ? 1 : out(clamp01(local / 8)) * (1 - clamp01((local - 30) / 6));
  return (
    <>
      <AbsoluteFill style={{ background: "#fbfaf7" }} />
      <div style={{ position: "absolute", left: 0, right: 0, top: 470, display: "flex", justifyContent: "center", alignItems: "center", gap: 28 }}>
        <span style={{ display: "inline-flex", alignItems: "center", gap: 22, opacity: p, transform: `translateY(${(1 - p) * 14}px)` }}>
          <span style={{ width: 58, height: 58, borderRadius: 16, background: CLAY, transform: "rotate(-8deg)" }} />
          <span style={{ fontFamily: SERIF, fontSize: 118, lineHeight: 1, color: INK }}>Company OS</span>
        </span>
        <span style={{ width: 470, display: "flex" }}>{phrase ? (
          <span style={{ padding: "10px 16px", borderRadius: 6, background: "#fff", boxShadow: "0 8px 24px rgba(60,40,20,.12)", fontFamily: SANS, fontSize: 26, color: INK, opacity: pin, transform: `translateY(${(1 - pin) * 10}px)` }}>{phrase}</span>
        ) : null}</span>
      </div>
    </>
  );
}

/* ------------------------------ the film ------------------------------ */

const SCENES: Record<V16SceneId, React.FC<P>> = {
  this: This, system: System, requests: Requests, owned: Owned, agents: Agents, fence: Fence,
  waits: Waits, approve: Approve, replay: Replay, memory: Memory, connect: Connect, end: End,
};
const X = 8; // crossfade frames between scenes of the same tone; tone changes are hard cuts
const leadOf = (index: number) => (index > 0 && V16_SCENES[index - 1].dark === V16_SCENES[index].dark ? X : 0);
const tailOf = (index: number) => (index + 1 < V16_SCENES.length ? leadOf(index + 1) : 0);

const Shell: React.FC<{ index: number }> = ({ index }) => {
  const local = useCurrentFrame();
  const scene = V16_SCENES[index];
  const lead = leadOf(index);
  const dur = V16_SCENE_FRAMES[index];
  const t = local - lead;
  const vis = lead ? clamp01(local / lead) : 1;
  const Scene = SCENES[scene.id];
  return (
    <AbsoluteFill style={{ opacity: vis }}>
      <Scene t={t} dur={dur} index={index} />
      {scene.id !== "end" ? <Caption words={wordsFor(index).flat()} t={t} dark={scene.dark} keys={scene.keys} /> : null}
    </AbsoluteFill>
  );
};

export const CompanyOSV16: React.FC = () => {
  const frame = useCurrentFrame();
  return (
    <AbsoluteFill style={{ background: NIGHT }}>
      <Audio src={staticFile("company-os-v16/voiceover.wav")} />
      <Audio src={staticFile("company-os-v16/music.wav")} volume={0.55} />
      {V16_SCENES.map((scene, index) => {
        const lead = leadOf(index);
        const next = tailOf(index);
        return (
          <Sequence key={scene.id} from={V16_SCENE_STARTS[index] - lead} durationInFrames={V16_SCENE_FRAMES[index] + lead + next}>
            <Shell index={index} />
          </Sequence>
        );
      })}
      <AbsoluteFill style={{ background: "#fbfaf7", opacity: clamp01((frame - (V16_DURATION_FRAMES - 12)) / 12), pointerEvents: "none" }} />
    </AbsoluteFill>
  );
};
