import React from "react";
import { Bot, Check, FileSpreadsheet, FileText, Inbox, Mail, MessageCircle, Receipt, Sparkles, Users } from "lucide-react";
import { Person } from "../v3/kit";
import { Bend, EndCard, HorizonGlow, MacroCut } from "../v5/acts";
import { EdgeWord, Grain, MATERIALS, Relief, Vignette } from "../v5/kit";
import { GMONO, INK7, L, SANS, SERIF, Sfx, Spoken, w, type Word } from "../v7/kit";
import { V8_SCENES } from "./story";
import { V8_SENTENCE_ENDS, V8_SENTENCE_STARTS } from "./timeline";

export type P = { t: number; dur: number; index: number; g: number };

const SAGE = "#e7eadf";
const BEIGE = "#eeebe4";

/** Estimated word starts (scene-relative) between measured sentence bounds. */
export function words8(sceneIndex: number): Word[][] {
  return V8_SCENES[sceneIndex].sentences.map((sentence, s) => {
    const start = V8_SENTENCE_STARTS[sceneIndex][s];
    const end = V8_SENTENCE_ENDS[sceneIndex][s];
    const parts = sentence.split(" ");
    const weights = parts.map((word) => word.replace(/[^\w']/g, "").length + 2.2 + (/[,.;?]$/.test(word) ? 3.2 : 0));
    const total = weights.reduce((a, b) => a + b, 0);
    let used = 0;
    return parts.map((text, i) => {
      const at = Math.round(start + ((end - start) * used) / total);
      used += weights[i];
      return { text, at };
    });
  });
}

function at8(sceneIndex: number, match: string): number {
  for (const sentence of words8(sceneIndex)) {
    const hit = sentence.find((word) => word.text.toLowerCase().startsWith(match.toLowerCase()));
    if (hit) return hit.at;
  }
  return 0;
}

/* ---------------- Claude-style horizon montage: one word per cut ---------------- */

/** Group a sentence's words into phrases; each phrase gets its own cut. */
export function phrases8(index: number, groups: readonly number[]): Word[] {
  const words = words8(index)[0];
  const out: Word[] = [];
  let i = 0;
  for (const size of groups) {
    const chunk = words.slice(i, i + size);
    out.push({ text: chunk.map((word) => word.text).join(" "), at: chunk[0].at });
    i += size;
  }
  return out;
}

export function Montage({ t, index, g, offset, groups }: P & { offset: number; groups: readonly number[] }) {
  const cuts = phrases8(index, groups);
  let k = 0;
  for (let i = 0; i < cuts.length; i += 1) if (t >= cuts[i].at - 3) k = i;
  const m = MATERIALS[(k * 5 + offset) % MATERIALS.length];
  const cutAt = k === 0 ? 0 : cuts[k].at - 3;
  return (
    <>
      <Relief m={m} id={`v8-${index}-${k}`} push={1 + g * 0.0011} />
      <EdgeWord text={cuts[k].text} t={t - cutAt} color={m.ink} />
      <Grain frame={g} />
      <Vignette strength={0.35} />
      {cuts.slice(1).map((cut) => <Sfx key={cut.at} at={cut.at - 3} src="click" volume={0.12} />)}
    </>
  );
}

/* ---------------- The middleman (sage world) ---------------- */

const Keycap: React.FC<{ label: string; t: number; at: number; x: number; y: number }> = ({ label, t, at, x, y }) => {
  const k = w(t, at - 4, 8);
  const press = t >= at && t < at + 5;
  return (
    <div style={{ position: "absolute", left: x, top: y, opacity: k, transform: `scale(${0.8 + 0.2 * k}) translateY(${press ? 4 : 0}px)`, zIndex: 20 }}>
      <div style={{ display: "flex", alignItems: "center", gap: 6, padding: "14px 22px", borderRadius: 16, background: "#fff", border: "1px solid #d9d6cc", boxShadow: press ? "0 2px 0 #c8c4b8" : "0 7px 0 #c8c4b8, 0 18px 30px rgba(0,0,0,.08)", fontFamily: SANS, fontSize: 44, fontWeight: 600, color: INK7 }}>{label}</div>
    </div>
  );
};

const AppWindow: React.FC<{ x: number; y: number; icon: typeof Mail; title: string; children: React.ReactNode; opacity?: number }> = ({ x, y, icon: Icon, title, children, opacity = 1 }) => (
  <div style={{ position: "absolute", left: x, top: y, width: 560, height: 380, borderRadius: 18, background: "#fff", border: "1px solid #dcd9d0", boxShadow: "0 30px 70px rgba(30,30,20,.08)", overflow: "hidden", opacity, fontFamily: SANS }}>
    <div style={{ height: 48, display: "flex", alignItems: "center", gap: 10, padding: "0 18px", borderBottom: "1px solid #ebe8e0" }}>
      <Icon size={18} color={INK7} strokeWidth={1.8} />
      <span style={{ fontSize: 16, fontWeight: 600, color: INK7 }}>{title}</span>
    </div>
    <div style={{ padding: "16px 20px" }}>{children}</div>
  </div>
);

export function Middleman({ t, index }: P) {
  const [s1, s2] = words8(index);
  const copyAt = at8(index, "copying");
  const pasteAt = at8(index, "pasting");
  const fly = w(t, copyAt + 8, pasteAt - copyAt - 4);
  const middle = at8(index, "middleman");
  return (
    <>
      <div style={{ position: "absolute", inset: 0, background: `radial-gradient(70% 60% at 50% 30%, #f2f4ec, ${SAGE} 75%)` }} />
      <div style={{ position: "absolute", left: 120, top: 110, width: 1000 }}>
        <Spoken words={s1} t={t} size={70} align="left" weight={600} />
        <div style={{ height: 14 }} />
        <Spoken words={s2} t={t} size={40} align="left" />
      </div>
      <AppWindow x={300} y={500} icon={Mail} title="Email · Northwind Supply">
        {["Invoice #2291 attached", "Amount due: $4,200", "Due: October 30"].map((line, i) => (
          <div key={line} style={{ height: 50, display: "flex", alignItems: "center", borderBottom: "1px solid #f0ede6", fontSize: 19, color: INK7, background: i === 1 && t >= copyAt ? "rgba(79,124,240,.12)" : "transparent" }}>{line}</div>
        ))}
      </AppWindow>
      <AppWindow x={1060} y={500} icon={FileSpreadsheet} title="Payments.xlsx">
        {["INV-2288 · $1,180", "INV-2285 · $640", fly >= 1 ? "INV-2291 · $4,200" : ""].map((line, i) => (
          <div key={i} style={{ height: 50, display: "flex", alignItems: "center", borderBottom: "1px solid #f0ede6", fontFamily: GMONO, fontSize: 18, color: INK7 }}>{line}</div>
        ))}
      </AppWindow>
      {fly > 0 && fly < 1 ? (
        <div style={{ position: "absolute", left: 420 + fly * 760, top: 650 - Math.sin(Math.PI * fly) * 180 + fly * 40, padding: "10px 16px", borderRadius: 12, background: "#fff", border: "1px solid #cfd8f5", boxShadow: "0 16px 30px rgba(0,0,0,.1)", fontFamily: GMONO, fontSize: 18, color: INK7 }}>$4,200</div>
      ) : null}
      <Keycap label="⌘ C" t={t} at={copyAt} x={470} y={410} />
      <Keycap label="⌘ V" t={t} at={pasteAt} x={1230} y={410} />
      <div style={{ position: "absolute", right: 110, top: 150, opacity: w(t, middle - 2, 10) * (1 - w(t, s2[0].at, 12)), fontFamily: SANS }}>
        <div style={{ fontSize: 13, color: L.tertiary, marginBottom: 6 }}>AI assistant</div>
        <div style={{ padding: "14px 18px", borderRadius: 14, background: "#fff", border: "1px solid #dcd9d0", fontSize: 19, color: INK7, maxWidth: 380 }}>Sorry, I couldn't complete that request.</div>
      </div>
      <Sfx at={copyAt} src="click" volume={0.45} />
      <Sfx at={pasteAt} src="click" volume={0.45} />
    </>
  );
}

export function More({ t, index }: P) {
  const words = words8(index)[0];
  const add = at8(index, "add");
  const todo = at8(index, "do.");
  const tools = [Mail, MessageCircle, FileSpreadsheet, Users, FileText, Inbox, Sparkles, Bot];
  const names = ["Email", "Chat", "Sheets", "CRM", "Docs", "Tickets", "AI tools", "Bots"];
  return (
    <>
      <div style={{ position: "absolute", inset: 0, background: BEIGE }} />
      <div style={{ position: "absolute", left: 120, top: 330, width: 820 }}>
        <Spoken words={words} t={t} size={76} align="left" weight={600} lineHeight={1.08} />
      </div>
      <div style={{ position: "absolute", left: 1120, top: 170, display: "flex", flexDirection: "column", gap: 12 }}>
        {tools.map((Icon, i) => {
          const k = w(t, add - 10 + i * 4, 8);
          return (
            <div key={names[i]} style={{ display: "flex", alignItems: "center", gap: 14, opacity: k, transform: `translateX(${(1 - k) * 60}px)` }}>
              <span style={{ fontFamily: SANS, fontSize: 30, color: L.tertiary }}>+</span>
              <div style={{ display: "flex", alignItems: "center", gap: 10, padding: "10px 18px", borderRadius: 12, background: "#fff", border: "1px solid #dcd9d0", fontFamily: SANS, fontSize: 21, color: INK7 }}>
                <Icon size={20} color={INK7} strokeWidth={1.8} /> {names[i]}
              </div>
            </div>
          );
        })}
      </div>
      <div style={{ position: "absolute", left: 1500, top: 700, textAlign: "right", opacity: w(t, todo - 20, 10) }}>
        <div style={{ fontFamily: GMONO, fontSize: 14, letterSpacing: "0.14em", color: L.tertiary }}>OPEN TO-DOS</div>
        <div style={{ fontFamily: GMONO, fontSize: 84, color: INK7, fontVariantNumeric: "tabular-nums" }}>{Math.round(12 + 136 * w(t, todo - 20, 40))}</div>
      </div>
    </>
  );
}

/* ---------------- The turn and the reveal ---------------- */

export function Turn({ t, index }: P) {
  return (
    <>
      <Bend t={t} />
      <div style={{ position: "absolute", left: 0, right: 0, top: 330 }}>
        <Spoken words={words8(index)[0]} t={t} dark size={84} serif />
      </div>
    </>
  );
}

export function Reveal({ t, index }: P) {
  const at = words8(index)[0][0].at;
  const k = w(t, at - 4, 14);
  return (
    <>
      <HorizonGlow rise={140 + t * 0.6} strength={1} />
      <Grain frame={t} opacity={0.05} />
      <div style={{ position: "absolute", left: 0, right: 0, top: 420, textAlign: "center", opacity: k, filter: k < 0.97 ? `blur(${(1 - k) * 14}px)` : undefined, transform: `scale(${0.96 + 0.04 * k})` }}>
        <div style={{ display: "inline-flex", alignItems: "center", gap: 28 }}>
          <div style={{ width: 76, height: 76, borderRadius: 20, background: "#f3f0e8", transform: "rotate(-8deg)" }} />
          <span style={{ fontFamily: SERIF, fontSize: 180, lineHeight: 1, color: "#f3f0e8" }}>Company OS</span>
        </div>
      </div>
      <Sfx at={at - 2} src="chime" volume={0.45} />
    </>
  );
}

/* ---------------- The company as an isometric diorama ---------------- */

type Pt = { x: number; y: number };

const DESK_RADIUS = 430;
const DESKS = Array.from({ length: 8 }, (_, i) => {
  const a = (i / 8) * Math.PI * 2 + Math.PI / 8;
  return {
    u: Math.cos(a) * DESK_RADIUS,
    v: Math.sin(a) * DESK_RADIUS,
    agent: i % 3 === 1,
    name: ["LK", "OD", "SR", "MK", "AP", "JT", "RB", "CN"][i],
  };
});
const CHIPS = [
  { icon: Mail, label: "#482 · invoice" },
  { icon: FileText, label: "PO-2291" },
  { icon: Check, label: "Approved" },
  { icon: Receipt, label: "Receipt" },
  { icon: FileSpreadsheet, label: "#476 · payroll" },
  { icon: Sparkles, label: "Memory · net-30" },
  { icon: MessageCircle, label: "Reply draft" },
  { icon: Users, label: "Vendor call" },
];

export function Diorama({ t, index }: P) {
  const S = 0.8 + 0.1 * w(t, 0, 160);
  const CX = 960;
  const CY = 600 + 20 * (1 - w(t, 0, 40));
  const iso = (u: number, v: number, z = 0): Pt => ({ x: CX + (u - v) * 0.866 * S, y: CY + (u + v) * 0.5 * S - z * S });
  const poly = (pts: Pt[]) => pts.map((p) => `${p.x.toFixed(1)},${p.y.toFixed(1)}`).join(" ");
  const F = 640;
  const floor = [iso(-F, -F), iso(F, -F), iso(F, F), iso(-F, F)];
  const order = DESKS.map((desk, i) => ({ desk, i })).sort((a, b) => a.desk.u + a.desk.v - (b.desk.u + b.desk.v));
  const box = (u: number, v: number, a: number, b: number, h: number, top: string, right: string, left: string, key: string) => (
    <g key={key}>
      <polygon points={poly([iso(u + a, v - b, 0), iso(u + a, v + b, 0), iso(u + a, v + b, h), iso(u + a, v - b, h)])} fill={right} />
      <polygon points={poly([iso(u - a, v + b, 0), iso(u + a, v + b, 0), iso(u + a, v + b, h), iso(u - a, v + b, h)])} fill={left} />
      <polygon points={poly([iso(u - a, v - b, h), iso(u + a, v - b, h), iso(u + a, v + b, h), iso(u - a, v + b, h)])} fill={top} />
    </g>
  );
  const hub = { a: 130, h: 46 };
  const markS = 46;
  const blobs = [
    { c: "rgba(152,221,193,.45)", x: 18 + Math.sin(t / 40) * 6, y: 35 },
    { c: "rgba(183,170,235,.4)", x: 82 + Math.cos(t / 50) * 5, y: 30 },
    { c: "rgba(240,176,196,.35)", x: 62, y: 86 + Math.sin(t / 45) * 5 },
  ];
  return (
    <>
      <div style={{ position: "absolute", inset: 0, background: "radial-gradient(90% 80% at 50% 40%, #fbfbf8, #eef0ea 80%)" }} />
      {blobs.map((blob, i) => (
        <div key={i} style={{ position: "absolute", left: `${blob.x}%`, top: `${blob.y}%`, width: 760, height: 520, marginLeft: -380, marginTop: -260, borderRadius: "50%", background: `radial-gradient(closest-side, ${blob.c}, transparent)`, filter: "blur(30px)" }} />
      ))}
      <svg width="1920" height="1080" style={{ position: "absolute", inset: 0 }}>
        <defs>
          <radialGradient id="hub-glow" cx="50%" cy="50%" r="50%">
            <stop offset="0" stopColor="rgba(152,221,193,.55)" />
            <stop offset="1" stopColor="rgba(152,221,193,0)" />
          </radialGradient>
        </defs>
        <polygon points={poly(floor)} fill="#ffffff" stroke="#e3e1d9" strokeWidth={1.5} opacity={w(t, 0, 16)} />
        {Array.from({ length: 17 }, (_, i) => {
          const g = -F + i * 80;
          return (
            <g key={i} opacity={0.5 * w(t, 0, 16)}>
              <line x1={iso(g, -F).x} y1={iso(g, -F).y} x2={iso(g, F).x} y2={iso(g, F).y} stroke="#ecebe5" strokeWidth={1} />
              <line x1={iso(-F, g).x} y1={iso(-F, g).y} x2={iso(F, g).x} y2={iso(F, g).y} stroke="#ecebe5" strokeWidth={1} />
            </g>
          );
        })}
        <ellipse cx={iso(0, 0).x} cy={iso(0, 0).y} rx={360 * S} ry={200 * S} fill="url(#hub-glow)" opacity={w(t, 10, 20)} />
        {DESKS.map((desk, i) => {
          const a = iso(desk.u * 0.34, desk.v * 0.34);
          const b = iso(desk.u * 0.82, desk.v * 0.82);
          return <line key={`path${i}`} x1={a.x} y1={a.y} x2={b.x} y2={b.y} stroke={INK7} strokeOpacity={0.28 * w(t, 18 + i * 3, 12)} strokeWidth={2} strokeDasharray="6 8" />;
        })}
        {order.filter(({ desk }) => desk.u + desk.v < 0).map(({ desk, i }) => (
          <g key={`d${i}`} opacity={w(t, 6 + i * 3, 12)}>
            {box(desk.u, desk.v, 92, 60, 34, "#ffffff", "#e4e2da", "#efede7", `desk${i}`)}
            {box(desk.u, desk.v - 30, 16, 8, 34 + 16, "#cfccc4", "#bdbab2", "#c9c6be", `foot${i}`)}
            <polygon points={poly([iso(desk.u - 44, desk.v - 36, 50), iso(desk.u + 44, desk.v - 36, 50), iso(desk.u + 44, desk.v - 36, 104), iso(desk.u - 44, desk.v - 36, 104)])} fill="#1b1b1c" />
            <polygon points={poly([iso(desk.u - 39, desk.v - 35, 55), iso(desk.u + 39, desk.v - 35, 55), iso(desk.u + 39, desk.v - 35, 99), iso(desk.u - 39, desk.v - 35, 99)])} fill={desk.agent ? "#dfe7ff" : "#f3f1ea"} />
            <polygon points={poly([iso(desk.u - 20, desk.v + 18, 34), iso(desk.u + 20, desk.v + 18, 34), iso(desk.u + 20, desk.v + 34, 34), iso(desk.u - 20, desk.v + 34, 34)])} fill="#e9e7e1" />
          </g>
        ))}
        <g opacity={w(t, 4, 14)}>
          {box(0, 0, hub.a, hub.a, hub.h, INK7, "#0c0c0a", "#242320", "hub")}
          <polygon points={poly([iso(-markS, -markS, hub.h), iso(markS, -markS, hub.h), iso(markS, markS, hub.h), iso(-markS, markS, hub.h)])} fill="#f3f0e8" />
        </g>
        {order.filter(({ desk }) => desk.u + desk.v >= 0).map(({ desk, i }) => (
          <g key={`d${i}`} opacity={w(t, 6 + i * 3, 12)}>
            {box(desk.u, desk.v, 92, 60, 34, "#ffffff", "#e4e2da", "#efede7", `desk${i}`)}
            {box(desk.u, desk.v - 30, 16, 8, 34 + 16, "#cfccc4", "#bdbab2", "#c9c6be", `foot${i}`)}
            <polygon points={poly([iso(desk.u - 44, desk.v - 36, 50), iso(desk.u + 44, desk.v - 36, 50), iso(desk.u + 44, desk.v - 36, 104), iso(desk.u - 44, desk.v - 36, 104)])} fill="#1b1b1c" />
            <polygon points={poly([iso(desk.u - 39, desk.v - 35, 55), iso(desk.u + 39, desk.v - 35, 55), iso(desk.u + 39, desk.v - 35, 99), iso(desk.u - 39, desk.v - 35, 99)])} fill={desk.agent ? "#dfe7ff" : "#f3f1ea"} />
            <polygon points={poly([iso(desk.u - 20, desk.v + 18, 34), iso(desk.u + 20, desk.v + 18, 34), iso(desk.u + 20, desk.v + 34, 34), iso(desk.u - 20, desk.v + 34, 34)])} fill="#e9e7e1" />
          </g>
        ))}
      </svg>
      {order.map(({ desk, i }) => {
        const p = iso(desk.u, desk.v + 96, 0);
        const k = w(t, 12 + i * 3, 12);
        return (
          <div key={`a${i}`} style={{ position: "absolute", left: p.x - 26, top: p.y - 58, opacity: k, transform: `translateY(${(1 - k) * 12}px)` }}>
            <div style={{ position: "absolute", left: 6, top: 50, width: 40, height: 10, borderRadius: "50%", background: "rgba(0,0,0,.12)", filter: "blur(2px)" }} />
            {desk.agent ? (
              <div style={{ width: 52, height: 52, borderRadius: "50%", background: "#4f7cf0", display: "grid", placeItems: "center", boxShadow: "0 8px 18px rgba(79,124,240,.35)", border: "2px solid #fff" }}><Bot size={24} color="#fff" /></div>
            ) : (
              <div style={{ borderRadius: "50%", border: "2px solid #fff", boxShadow: "0 8px 18px rgba(0,0,0,.12)" }}><Person initials={desk.name} size={48} /></div>
            )}
          </div>
        );
      })}
      {DESKS.map((desk, i) => {
        const inbound = i % 2 === 0;
        const u = ((t * 0.011 + i * 0.29) % 1);
        const f = inbound ? 0.82 - 0.48 * u : 0.34 + 0.48 * u;
        const p = iso(desk.u * f, desk.v * f, 0);
        const chip = CHIPS[i];
        const Icon = chip.icon;
        const fade = Math.min(1, u * 6, (1 - u) * 6) * w(t, 36 + i * 4, 12);
        return (
          <div key={`c${i}`} style={{ position: "absolute", left: p.x, top: p.y - 30, transform: "translate(-50%, -50%)", opacity: fade, display: "flex", alignItems: "center", gap: 7, padding: "7px 12px", borderRadius: 999, background: "#fff", border: "1px solid #dcd9d0", boxShadow: "0 8px 20px rgba(0,0,0,.08)", fontFamily: GMONO, fontSize: 13, color: INK7, whiteSpace: "nowrap" }}>
            <Icon size={13} color={desk.agent ? "#4f7cf0" : INK7} strokeWidth={2} />
            {chip.label}
          </div>
        );
      })}
      <div style={{ position: "absolute", left: 240, right: 240, top: 64 }}>
        <Spoken words={words8(index)[0]} t={t} size={44} />
      </div>
    </>
  );
}

/* ---------------- Closing shot: the work moving along the horizon ---------------- */

const RIM_CHIPS = [
  { icon: Mail, label: "#482 · invoice" },
  { icon: FileText, label: "PO-2291" },
  { icon: Check, label: "Approved · Lena K." },
  { icon: FileSpreadsheet, label: "#476 · payroll" },
  { icon: MessageCircle, label: "Reply sent" },
  { icon: Receipt, label: "Receipt issued" },
  { icon: Users, label: "Vendor call booked" },
];

function horizonRim(x: number, rise: number): { y: number; angle: number } {
  const u = (x - 960) / 1560;
  const root = Math.sqrt(Math.max(0.0001, 1 - u * u));
  const y = 1552 - rise - 640 * root;
  const slope = (640 * u) / (1560 * root);
  return { y, angle: (Math.atan(slope) * 180) / Math.PI };
}

export function CloseShot({ t, index }: P) {
  const words = words8(index)[0];
  const moving = at8(index, "moving");
  const rise = 40 + 80 * w(t, 0, 80);
  const speed = 5 + 22 * w(t, moving - 8, 18);
  const travelled = t * 5 + Math.max(0, t - (moving - 8)) * (speed - 5) * 0.6;
  const span = 2400;
  const rimLine: string[] = [];
  for (let x = -60; x <= 1980; x += 30) rimLine.push(`${x},${horizonRim(x, rise).y.toFixed(1)}`);
  return (
    <>
      <HorizonGlow rise={rise} strength={0.6 + 0.4 * w(t, 0, 40)} />
      <svg width="1920" height="1080" style={{ position: "absolute", inset: 0 }}>
        <polyline points={rimLine.join(" ")} stroke="rgba(255,255,255,.45)" strokeWidth={1.4} fill="none" />
      </svg>
      {RIM_CHIPS.map((chip, i) => {
        const x = ((i * (span / RIM_CHIPS.length) + travelled) % span) - 240;
        const rim = horizonRim(x, rise);
        const edge = Math.min(1, (x + 240) / 260, (2160 - x) / 260);
        const appear = w(t, 4 + i * 3, 12);
        const blur = Math.min(4, (speed - 5) / 6);
        const Icon = chip.icon;
        return (
          <div
            key={chip.label}
            style={{
              position: "absolute",
              left: x,
              top: rim.y - 50,
              transform: `translate(-50%, 0) rotate(${rim.angle}deg)`,
              transformOrigin: "50% 100%",
              opacity: Math.max(0, edge) * appear,
              filter: blur > 0.3 ? `blur(${blur}px)` : undefined,
              display: "flex",
              alignItems: "center",
              gap: 10,
              padding: "10px 18px",
              borderRadius: 999,
              background: "rgba(255,255,255,.08)",
              border: "1px solid rgba(255,255,255,.28)",
              boxShadow: "0 0 24px rgba(242,180,122,.18)",
              fontFamily: GMONO,
              fontSize: 19,
              color: "#f3f0e8",
              whiteSpace: "nowrap",
            }}
          >
            <Icon size={19} color="#f3f0e8" strokeWidth={1.8} />
            {chip.label}
          </div>
        );
      })}
      <Grain frame={t} opacity={0.05} />
      <div style={{ position: "absolute", left: 0, right: 0, top: 330 }}>
        <Spoken words={words} t={t} dark size={104} serif />
      </div>
      <Sfx at={moving - 6} src="whoosh" volume={0.35} />
    </>
  );
}

/* ---------------- Features (V5 macros, one per sentence) ---------------- */

const KINDS = ["owned", "assisted", "approved", "recorded"] as const;

export function Features({ t, index }: P) {
  const starts = V8_SENTENCE_STARTS[index];
  let k = 0;
  for (let i = 0; i < starts.length; i += 1) if (t >= starts[i] - 6) k = i;
  const cutAt = k === 0 ? 0 : starts[k] - 6;
  return (
    <>
      <MacroCut t={Math.min(36, (t - cutAt) * 0.8)} kind={KINDS[k]} />
      {starts.slice(1).map((s) => <Sfx key={s} at={s - 6} src="whoosh" volume={0.25} />)}
    </>
  );
}

export function End({ t }: P) {
  return (
    <>
      <EndCard t={t} />
      <Sfx at={2} src="chime" volume={0.35} />
    </>
  );
}
