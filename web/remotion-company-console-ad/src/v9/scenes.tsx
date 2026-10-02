import React from "react";
import {
  Bot,
  Calendar,
  Check,
  FileSpreadsheet,
  FolderOpen,
  Inbox,
  Lock,
  Mail,
  MessageCircle,
  Phone,
  Receipt,
  ShieldCheck,
  Users,
} from "lucide-react";
import { Person } from "../v3/kit";
import { NamedCursor } from "../v6/kit";
import { FUTURE, GMONO, INK7, L, NIGHT, SANS, SERIF, Sfx, Spoken, Sweep, Typed, WARM, w, wordAt, wordsFor } from "../v7/kit";
import { Display, ProductScreen, SCREEN } from "../v7/scenes";

/**
 * V9: V7's script, voice, and timing, re-shot with more craft. Every shot
 * has a slow camera, depth, and a visual that carries the sentence.
 */

export type P = { t: number; dur: number; index: number };

const rnd = (seed: number) => {
  const x = Math.sin(seed * 12.9898 + 78.233) * 43758.5453;
  return x - Math.floor(x);
};

const WarmBg: React.FC<{ t: number }> = ({ t }) => (
  <div style={{ position: "absolute", inset: 0, background: `radial-gradient(80% 70% at ${50 + Math.sin(t / 90) * 4}% 38%, #fcfbf8 0%, ${WARM} 62%, #ebe7df 100%)` }} />
);

const Push: React.FC<{ t: number; from?: number; to?: number; len?: number; ox?: number; oy?: number; children: React.ReactNode }> = ({ t, from = 1, to = 1.05, len = 200, ox = 960, oy = 540, children }) => (
  <div style={{ position: "absolute", inset: 0, transformOrigin: `${ox}px ${oy}px`, transform: `scale(${from + (to - from) * Math.min(1, Math.max(0, t / len))})` }}>{children}</div>
);

/* ============================== COLD OPEN ============================== */

export function Signals({ t, index }: P) {
  const dots: React.ReactNode[] = [];
  const cols = 96;
  const rows = 34;
  for (let r = 0; r < rows; r += 1) {
    for (let c = 0; c < cols; c += 1) {
      const u = c / (cols - 1);
      const d = r / (rows - 1);
      const wave = Math.sin(u * 8 + t / 16 + d * 3.2) * 46 + Math.cos(u * 3.4 - t / 26 + d) * 30;
      const persp = 0.3 + d * 1.1;
      const x = 960 + (u - 0.5) * 2600 * persp;
      const y = 330 + d * 600 + wave * persp * 0.85;
      const crest = Math.max(0, Math.sin(u * 8 + t / 16 + d * 3.2));
      dots.push(<circle key={`${r}-${c}`} cx={x} cy={y} r={0.6 + d * 1.7} fill="#eef3ff" opacity={(0.08 + 0.55 * d * (0.35 + 0.65 * crest)) * w(t, 0, 24)} />);
    }
  }
  const counters = [
    ["EMAILS", 8237],
    ["MESSAGES", 112376],
    ["TASKS", 32981],
    ["APPROVALS", 1293],
  ] as const;
  const events = ["email.received", "chat.message", "invoice.attached", "call.ended", "task.mentioned", "file.shared", "approval.asked", "meeting.notes"];
  return (
    <>
      <div style={{ position: "absolute", inset: 0, background: `radial-gradient(70% 60% at 50% 70%, #0d1320, ${NIGHT} 70%)` }} />
      <svg width="1920" height="1080" style={{ position: "absolute", inset: 0 }}>{dots}</svg>
      <div style={{ position: "absolute", left: 140, top: 150, width: 380 }}>
        {counters.map(([label, value], i) => (
          <div key={label} style={{ padding: "16px 0", borderTop: "1px solid rgba(255,255,255,.12)", opacity: w(t, 10 + i * 6, 10) }}>
            <div style={{ fontFamily: GMONO, fontSize: 13, letterSpacing: "0.2em", color: "rgba(255,255,255,.45)" }}>{label}</div>
            <div style={{ marginTop: 6, fontFamily: GMONO, fontSize: 52, color: "#fff", fontVariantNumeric: "tabular-nums", letterSpacing: "-0.02em" }}>
              {Math.round(value * (0.8 + 0.2 * w(t, 10, 116))).toLocaleString("en-US")}
            </div>
          </div>
        ))}
      </div>
      <div style={{ position: "absolute", left: 0, right: 0, top: 1018, height: 26, overflow: "hidden", whiteSpace: "nowrap", fontFamily: GMONO, fontSize: 14, color: "rgba(255,255,255,.4)", opacity: w(t, 20, 12) }}>
        <div style={{ transform: `translateX(${-t * 7}px)` }}>
          {Array.from({ length: 40 }, (_, i) => `09:${String(14 + Math.floor(i / 6)).padStart(2, "0")}:${String((i * 7) % 60).padStart(2, "0")}  ${events[i % events.length]}`).join("      ·      ")}
        </div>
      </div>
      <div style={{ position: "absolute", left: 620, right: 140, top: 180 }}>
        <Spoken words={wordsFor(index)[0]} t={t} dark size={64} align="left" weight={600} lineHeight={1.08} />
      </div>
    </>
  );
}

const MAIL = [
  ["Northwind Supply", "Invoice #2291 attached", "09:12"],
  ["Omar D.", "RE: payroll question", "09:10"],
  ["Riverline", "Updated delivery schedule", "09:04"],
  ["Lena K.", "Fwd: vendor call notes", "08:58"],
  ["Atlas Print", "Contract renewal — action needed", "08:51"],
  ["Harbor Freight", "Your shipment is delayed", "08:47"],
  ["Crane & Sons", "New customer request", "08:40"],
  ["Sam R.", "Can you check this?", "08:32"],
  ["Meridian", "Quote for Q4", "08:25"],
];
const LOG = [
  ["09:14:58", "M. Ortiz", "Can you send the updated invoice?"],
  ["09:15:02", "L. Kim", "On it."],
  ["09:15:09", "M. Ortiz", "Who is approving the Northwind payment?"],
  ["09:15:15", "L. Kim", "Checking the PO with finance."],
  ["09:15:18", "O. Diaz", "Is this the same as last month?"],
  ["09:15:22", "S. Reyes", "I thought Lena had it."],
  ["09:15:28", "M. Ortiz", "Sounds good."],
  ["09:15:31", "L. Kim", "Wait — which version?"],
];

export function Channels({ t, index }: P) {
  const words = wordsFor(index)[0];
  let shot = 0;
  for (let i = 0; i < words.length; i += 1) if (t >= words[i].at - 3) shot = i;
  const local = t - (shot === 0 ? 0 : words[shot].at - 3);
  return (
    <>
      <div style={{ position: "absolute", inset: 0, background: NIGHT }} />
      {shot === 0 ? (
        <div style={{ position: "absolute", left: 560, top: 170, width: 1100, borderRadius: 16, border: "1px solid rgba(255,255,255,.12)", background: "#0e1116", overflow: "hidden", transform: `scale(${1 + local * 0.002})` }}>
          <div style={{ height: 50, display: "flex", alignItems: "center", gap: 12, padding: "0 22px", borderBottom: "1px solid rgba(255,255,255,.1)", fontFamily: SANS, fontSize: 17, color: "#fff" }}>
            <Inbox size={18} color="#fff" /> Inbox <span style={{ marginLeft: 8, padding: "2px 10px", borderRadius: 999, background: "#2f6fdb", fontSize: 13 }}>{38 + Math.round(local * 7)}</span>
          </div>
          {MAIL.map(([from, subject, time], i) => (
            <div key={from} style={{ display: "grid", gridTemplateColumns: "20px 220px 1fr 70px", alignItems: "center", height: 62, padding: "0 22px", borderBottom: "1px solid rgba(255,255,255,.06)", fontFamily: SANS, fontSize: 18, color: "#e9edf2", opacity: w(local, i * 1.2, 4), transform: `translateY(${(1 - w(local, i * 1.2, 5)) * -20}px)` }}>
              <span style={{ width: 8, height: 8, borderRadius: "50%", background: "#5b9bf6" }} />
              <b style={{ fontWeight: 600 }}>{from}</b>
              <span style={{ color: "rgba(233,237,242,.7)" }}>{subject}</span>
              <span style={{ fontFamily: GMONO, fontSize: 14, color: "rgba(233,237,242,.45)", textAlign: "right" }}>{time}</span>
            </div>
          ))}
        </div>
      ) : null}
      {shot === 1 ? (
        <div style={{ position: "absolute", left: 360, top: 120, width: 1300, height: 900, perspective: 900 }}>
          <div style={{ position: "absolute", inset: 0, transformOrigin: "50% 100%", transform: "rotateX(48deg)", fontFamily: GMONO, fontSize: 30, color: "#e9edf2" }}>
            <div style={{ transform: `translateY(${300 - local * 9}px)` }}>
              {[...LOG, ...LOG].map((line, i) => (
                <div key={i} style={{ display: "grid", gridTemplateColumns: "200px 220px 1fr", height: 76, borderBottom: "1px solid rgba(255,255,255,.08)", alignItems: "center" }}>
                  <span style={{ color: "rgba(255,255,255,.45)" }}>{line[0]}</span><span>{line[1]}</span><span>{line[2]}</span>
                </div>
              ))}
            </div>
          </div>
          <div style={{ position: "absolute", inset: 0, background: `linear-gradient(180deg, ${NIGHT} 0%, transparent 35%)` }} />
        </div>
      ) : null}
      {shot === 2 ? (
        <div style={{ position: "absolute", inset: 0, perspective: 1400 }}>
          {Array.from({ length: 9 }, (_, i) => {
            const k = w(local, i * 1.6, 8);
            const x = 520 + (i % 5) * 230 + rnd(i) * 40;
            const y = 260 + Math.floor(i / 5) * 280 + rnd(i + 9) * 30;
            return (
              <div key={i} style={{ position: "absolute", left: x, top: y - (1 - k) * 300, width: 190, height: 250, borderRadius: 10, background: "#f3f1ec", padding: 16, transform: `rotate(${(rnd(i + 3) - 0.5) * 18}deg) rotateX(${(1 - k) * 50}deg)`, opacity: k, boxShadow: "0 20px 40px rgba(0,0,0,.5)", fontFamily: GMONO, color: INK7 }}>
                <div style={{ fontSize: 13, fontWeight: 600 }}>INVOICE</div>
                <div style={{ marginTop: 4, fontSize: 12, color: "#777" }}>{`INV-${2240 + i * 7}`}</div>
                {[80, 60, 70, 50].map((wd, j) => <div key={j} style={{ marginTop: 10, height: 5, width: `${wd}%`, borderRadius: 3, background: "#d8d3c8" }} />)}
                <div style={{ position: "absolute", left: 16, bottom: 16, fontSize: 20, fontWeight: 600 }}>{`$${((i * 1379) % 9000 + 420).toLocaleString("en-US")}`}</div>
              </div>
            );
          })}
        </div>
      ) : null}
      {shot === 3 ? (
        <svg width="1920" height="1080" style={{ position: "absolute", inset: 0 }}>
          {Array.from({ length: 96 }, (_, i) => {
            const a = (i / 96) * Math.PI * 2;
            const len = 30 + Math.abs(Math.sin(i * 0.9 + local / 2.5)) * 90 * (0.5 + 0.5 * Math.abs(Math.sin(i / 7)));
            return <line key={i} x1={1110 + Math.cos(a) * 170} y1={540 + Math.sin(a) * 170} x2={1110 + Math.cos(a) * (170 + len)} y2={540 + Math.sin(a) * (170 + len)} stroke="#e8f0ff" strokeWidth={4} strokeLinecap="round" opacity={0.7} />;
          })}
          <circle cx={1110} cy={540} r={150} fill="#141a24" stroke="rgba(255,255,255,.2)" />
          <text x={1110} y={530} textAnchor="middle" fill="#fff" fontFamily="sans-serif" fontSize="30" fontWeight="600">Northwind</text>
          <text x={1110} y={570} textAnchor="middle" fill="rgba(255,255,255,.55)" fontFamily="monospace" fontSize="22">{`00:27:${String(31 + Math.floor(local / 3)).padStart(2, "0")}`}</text>
        </svg>
      ) : null}
      <div style={{ position: "absolute", left: 140, top: 130, fontFamily: SANS, fontSize: 96, fontWeight: 600, letterSpacing: "-0.05em", color: "#fff" }}>{words[shot].text}</div>
      {words.map((word) => <Sfx key={word.at} at={word.at - 3} src="click" volume={0.28} />)}
    </>
  );
}

export function Sense({ t, index }: P) {
  const [first, second] = wordsFor(index);
  const wallIn = w(t, second[0].at - 12, 24);
  const layer = (size: number, speed: number, blur: number, opacity: number, key: string) => (
    <div key={key} style={{ position: "absolute", inset: -80, overflow: "hidden", filter: `blur(${blur}px)`, opacity: opacity * wallIn }}>
      {Array.from({ length: Math.ceil(1240 / (size * 1.2)) }, (_, row) => (
        <div key={row} style={{ whiteSpace: "nowrap", fontFamily: SANS, fontSize: size, lineHeight: `${size * 1.2}px`, color: "#fff", transform: `translateX(${(row % 2 ? -1 : 1) * t * speed - 300}px)` }}>
          {Array.from({ length: 10 }, () => "making sense of all of it").join("   ·   ")}
        </div>
      ))}
    </div>
  );
  return (
    <>
      <div style={{ position: "absolute", inset: 0, background: NIGHT }} />
      <Push t={t} to={1.06} len={142}>
        {layer(64, 0.4, 5, 0.05, "far")}
        {layer(34, 0.8, 1.5, 0.08, "mid")}
        {layer(22, 1.4, 0, 0.09, "near")}
        <div style={{ position: "absolute", inset: 0, background: "radial-gradient(42% 30% at 50% 52%, rgba(7,8,10,.96), rgba(7,8,10,.2) 85%)" }} />
        <div style={{ position: "absolute", left: 0, right: 0, top: 360, opacity: 1 - w(t, second[0].at - 6, 12) * 0.55 }}>
          <Spoken words={first} t={t} dark size={46} />
        </div>
        <div style={{ position: "absolute", left: 0, right: 0, top: 460 }}>
          <Spoken words={second} t={t} dark size={120} weight={700} lineHeight={1.02} />
        </div>
      </Push>
    </>
  );
}

/* ============================== LIGHT WORLD ============================== */

const Floater: React.FC<{ t: number; at: number; x: number; y: number; depth: number; children: React.ReactNode }> = ({ t, at, x, y, depth, children }) => {
  const k = w(t, at - 4, 14);
  const scale = 1 - depth * 0.28;
  return (
    <div style={{ position: "absolute", left: x, top: y + Math.sin((t + x) / 45) * 10, transform: `scale(${scale * (0.9 + 0.1 * k)})`, opacity: k * (1 - depth * 0.25), filter: depth > 0.2 || k < 0.97 ? `blur(${depth * 3 + (1 - k) * 8}px)` : undefined, zIndex: Math.round(10 - depth * 10) }}>
      {children}
    </div>
  );
};

const cardStyle: React.CSSProperties = { borderRadius: 16, background: "#fff", border: `1px solid ${L.border}`, boxShadow: "0 24px 50px rgba(20,20,30,.1)", fontFamily: SANS, color: INK7 };

export function Sifting({ t, index }: P) {
  const inbox = wordAt(index, "inboxes");
  const threads = wordAt(index, "threads");
  const sheets = wordAt(index, "spreadsheets");
  const owns = wordAt(index, "owns");
  return (
    <>
      <WarmBg t={t} />
      <Push t={t} to={1.05} len={207}>
        <Floater t={t} at={inbox} x={150} y={150} depth={0.1}>
          <div style={{ ...cardStyle, width: 380, padding: "16px 18px" }}>
            <div style={{ display: "flex", alignItems: "center", gap: 10 }}><Mail size={18} /><b style={{ fontSize: 17 }}>Northwind Supply</b><span style={{ marginLeft: "auto", fontFamily: GMONO, fontSize: 12, color: L.tertiary }}>09:12</span></div>
            <div style={{ marginTop: 6, fontSize: 16, color: L.secondary }}>RE: RE: Invoice #2291 attached</div>
          </div>
        </Floater>
        <Floater t={t} at={inbox + 6} x={120} y={720} depth={0.5}>
          <div style={{ ...cardStyle, padding: "14px 18px", display: "flex", alignItems: "center", gap: 10, fontSize: 17 }}><Inbox size={18} /> Inbox · 38 unread</div>
        </Floater>
        <Floater t={t} at={threads} x={1420} y={140} depth={0.05}>
          <div style={{ ...cardStyle, padding: "12px 16px", borderRadius: "18px 18px 18px 4px", fontSize: 18, display: "flex", gap: 10, alignItems: "center" }}><Person initials="OD" size={28} /> who has the PO?</div>
        </Floater>
        <Floater t={t} at={threads + 5} x={1480} y={290} depth={0.35}>
          <div style={{ ...cardStyle, padding: "12px 16px", borderRadius: "18px 18px 4px 18px", fontSize: 18, display: "flex", gap: 10, alignItems: "center" }}><Person initials="SR" size={28} /> I thought Lena had it</div>
        </Floater>
        <Floater t={t} at={sheets} x={1340} y={700} depth={0.15}>
          <div style={{ ...cardStyle, width: 380, overflow: "hidden" }}>
            <div style={{ padding: "10px 14px", display: "flex", alignItems: "center", gap: 8, fontSize: 15, borderBottom: `1px solid ${L.border}` }}><FileSpreadsheet size={16} /> payments_v3_FINAL.xlsx</div>
            {Array.from({ length: 4 }, (_, r) => (
              <div key={r} style={{ display: "grid", gridTemplateColumns: "1fr 1fr 1fr", borderBottom: `1px solid ${L.border}` }}>
                {Array.from({ length: 3 }, (_, c) => <div key={c} style={{ height: 26, borderRight: `1px solid ${L.border}`, padding: "5px 8px" }}><div style={{ height: 6, width: `${40 + ((r * 3 + c) * 17) % 50}%`, background: "#e3dfd6", borderRadius: 3 }} /></div>)}
              </div>
            ))}
          </div>
        </Floater>
        <Floater t={t} at={sheets + 6} x={640} y={790} depth={0.45}>
          <div style={{ ...cardStyle, padding: "14px 18px", display: "flex", alignItems: "center", gap: 10, fontSize: 17 }}><Calendar size={18} /> Vendor call · Tue 10:00</div>
        </Floater>
        <Floater t={t} at={owns} x={760} y={150} depth={0.2}>
          <div style={{ ...cardStyle, padding: "14px 18px", display: "flex", alignItems: "center", gap: 12, fontSize: 18 }}>
            <div style={{ width: 34, height: 34, borderRadius: "50%", border: `2px dashed ${L.borderStrong}` }} /> Owner: <b style={{ color: L.tertiary }}>?</b>
          </div>
        </Floater>
        <div style={{ position: "absolute", left: 380, right: 380, top: 400 }}>
          <Spoken words={wordsFor(index)[0]} t={t} size={60} />
        </div>
      </Push>
    </>
  );
}

const COUNTERPARTIES = ["Northwind Supply", "Riverline", "Atlas Print", "Harbor Freight", "Crane & Sons", "Meridian", "Oakline Legal", "Bright Payroll", "Kestrel IT", "Summit Insurance", "Delta Couriers", "Pine & Co."];

export function Hundreds({ t, index }: P) {
  const at = wordAt(index, "hundreds");
  return (
    <>
      <WarmBg t={t} />
      <div style={{ position: "absolute", inset: 0, opacity: w(t, at + 20, 20) }}>
        {Array.from({ length: 48 }, (_, i) => {
          const col = i % 8;
          const row = Math.floor(i / 8);
          const depth = rnd(i + 3);
          const k = w(t, at + 18 + (i % 13) * 1.5, 10);
          return (
            <div key={i} style={{ position: "absolute", left: 60 + col * 232 + (row % 2) * 110, top: 90 + row * 160, opacity: k * (0.35 + 0.4 * (1 - depth)), filter: `blur(${depth * 3}px)`, transform: `scale(${0.8 + 0.2 * (1 - depth)})` }}>
              <div style={{ display: "flex", alignItems: "center", gap: 10, padding: "10px 14px", borderRadius: 14, background: "#fff", border: `1px solid ${L.border}`, fontFamily: SANS, fontSize: 16, color: L.secondary, whiteSpace: "nowrap" }}>
                <Person initials={COUNTERPARTIES[i % 12].split(" ").map((p) => p[0]).join("").slice(0, 2)} size={28} />
                {COUNTERPARTIES[i % 12]}
              </div>
            </div>
          );
        })}
      </div>
      <Sweep text="dozens of tools" t={t} start={wordAt(index, "dozens") - 6} length={34} color={FUTURE} size={220} y={180} />
      <Sweep text="hundreds of conversations" t={t} start={at - 8} length={46} size={290} y={420} />
      <div style={{ position: "absolute", left: 300, right: 300, top: 470, opacity: w(t, at + 32, 12), padding: "18px 0", background: "radial-gradient(closest-side, rgba(244,242,238,.96), rgba(244,242,238,0))" }}>
        <Spoken words={wordsFor(index)[0]} t={t} size={60} />
      </div>
    </>
  );
}

export function Fragments({ t, index }: P) {
  const over = wordAt(index, "quickly");
  const burst = w(t, over - 4, 30);
  const kinds = ["EMAIL", "CHAT", "POLICY", "INVOICE", "CALL NOTE", "SHEET", "TASK", "APPROVAL", "CONTRACT", "PO", "RECEIPT", "MEMO"];
  return (
    <>
      <WarmBg t={t} />
      <div style={{ position: "absolute", left: 130, top: 330, width: 720 }}>
        <Spoken words={wordsFor(index)[0]} t={t} size={56} align="left" />
      </div>
      <div style={{ position: "absolute", left: 1000, top: 150, width: 800, height: 780, perspective: 1600 }}>
        {kinds.map((kind, i) => {
          const k = w(t, 6 + i * 6, 20);
          const dx = (rnd(i + 11) - 0.3) * 900 * burst;
          const dy = (rnd(i + 21) - 0.5) * 700 * burst;
          const rot = (rnd(i + 31) - 0.5) * 120 * burst;
          return (
            <div key={kind} style={{ position: "absolute", left: 160 + i * 10, top: 90 + i * 40, width: 440, padding: "16px 20px", ...cardStyle, opacity: k * (1 - burst * 0.35), transform: `rotateX(34deg) rotateZ(-18deg) translate(${dx}px, ${(1 - k) * 90 + dy}px) rotate(${rot}deg)`, boxShadow: "0 18px 40px rgba(20,20,30,.1)" }}>
              <div style={{ display: "flex", alignItems: "center" }}>
                <span style={{ fontFamily: GMONO, fontSize: 12, letterSpacing: "0.12em", color: L.tertiary }}>{kind}</span>
                {burst > 0.2 && i % 3 === 0 ? <span style={{ marginLeft: "auto", width: 18, height: 18, borderRadius: "50%", background: "#d71921", color: "#fff", fontSize: 12, display: "grid", placeItems: "center", fontFamily: SANS, fontWeight: 700 }}>!</span> : null}
              </div>
              <div style={{ marginTop: 8, height: 8, width: `${60 + (i * 13) % 35}%`, borderRadius: 4, background: "#e7e3da" }} />
              <div style={{ marginTop: 7, height: 8, width: `${40 + (i * 17) % 45}%`, borderRadius: 4, background: "#efebe3" }} />
            </div>
          );
        })}
      </div>
      <Sfx at={over - 2} src="whoosh" volume={0.4} />
    </>
  );
}

export function Changes({ t }: P) {
  const pull = w(t, 0, 26);
  return (
    <>
      <WarmBg t={t} />
      {Array.from({ length: 14 }, (_, i) => {
        const sx = 200 + rnd(i + 41) * 1520;
        const sy = 150 + rnd(i + 51) * 780;
        const x = sx + (1280 - sx) * pull;
        const y = sy + (540 - sy) * pull;
        return <div key={i} style={{ position: "absolute", left: x, top: y, width: 150 * (1 - pull) + 6, height: 40 * (1 - pull) + 6, borderRadius: 10, background: "#fff", border: `1px solid ${L.border}`, opacity: 1 - pull, boxShadow: "0 10px 20px rgba(0,0,0,.06)" }} />;
      })}
      <div style={{ position: "absolute", left: 0, right: 0, top: 486, textAlign: "center" }}>
        <Typed text="Company OS changes that" t={t} start={8} cps={0.62} size={96} />
      </div>
      <Sfx at={8} src="click" volume={0.22} />
    </>
  );
}

export function Platform({ t, index }: P) {
  const agentsAt = wordAt(index, "agents");
  const peopleAt = wordAt(index, "people");
  const recordAt = wordAt(index, "record");
  const cx = 960;
  const cy = 690;
  const nodes = [
    ...[0, 1, 2].map((i) => ({ kind: "agent" as const, a: -Math.PI / 2 - 0.9 + i * 0.9, at: agentsAt + i * 4, name: ["Finance", "Ops", "Sales"][i] })),
    ...[0, 1, 2].map((i) => ({ kind: "person" as const, a: Math.PI / 2 - 0.9 + i * 0.9, at: peopleAt + i * 4, name: ["LK", "OD", "SR"][i] })),
  ];
  const spin = t * 0.0015;
  return (
    <>
      <WarmBg t={t} />
      <div style={{ position: "absolute", left: 260, right: 260, top: 110 }}>
        <Spoken words={wordsFor(index)[0]} t={t} size={58} />
      </div>
      <svg width="1920" height="1080" style={{ position: "absolute", inset: 0 }}>
        <ellipse cx={cx} cy={cy} rx={580} ry={270} fill="none" stroke="#d8d3c8" strokeDasharray="4 10" opacity={w(t, 10, 20)} />
        {nodes.map((node, i) => {
          const x = cx + Math.cos(node.a + spin) * 580;
          const y = cy + Math.sin(node.a + spin) * 270;
          const k = w(t, node.at, 14);
          const u = ((t * 0.02 + i * 0.3) % 1);
          return (
            <g key={i} opacity={k}>
              <line x1={x} y1={y} x2={cx} y2={cy} stroke={INK7} strokeOpacity={0.2} strokeWidth={2} />
              <circle cx={x + (cx - x) * u} cy={y + (cy - y) * u} r={5} fill={node.kind === "agent" ? "#4f7cf0" : INK7} opacity={w(t, recordAt, 10)} />
            </g>
          );
        })}
      </svg>
      {nodes.map((node, i) => {
        const x = cx + Math.cos(node.a + spin) * 580;
        const y = cy + Math.sin(node.a + spin) * 270;
        const k = w(t, node.at, 14);
        return (
          <div key={i} style={{ position: "absolute", left: x - 70, top: y - 34, width: 140, display: "flex", flexDirection: "column", alignItems: "center", gap: 8, opacity: k, transform: `scale(${0.8 + 0.2 * k})` }}>
            {node.kind === "agent" ? (
              <div style={{ width: 60, height: 60, borderRadius: "50%", background: "#4f7cf0", display: "grid", placeItems: "center", boxShadow: "0 10px 26px rgba(79,124,240,.35)", border: "3px solid #fff" }}><Bot size={28} color="#fff" /></div>
            ) : (
              <div style={{ borderRadius: "50%", border: "3px solid #fff", boxShadow: "0 10px 26px rgba(0,0,0,.12)" }}><Person initials={node.name} size={56} /></div>
            )}
            <span style={{ fontFamily: SANS, fontSize: 15, color: L.secondary }}>{node.kind === "agent" ? `${node.name} agent` : ["Lena K.", "Omar D.", "Sam R."][i - 3]}</span>
          </div>
        );
      })}
      <div style={{ position: "absolute", left: cx - 210, top: cy - 105, width: 420, ...cardStyle, padding: "22px 26px", opacity: w(t, recordAt - 4, 14), transform: `scale(${0.92 + 0.08 * w(t, recordAt - 4, 14)})` }}>
        <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
          <div style={{ width: 16, height: 16, borderRadius: 5, background: INK7, transform: "rotate(-8deg)" }} />
          <span style={{ fontSize: 13, fontWeight: 600, letterSpacing: "0.1em", color: L.tertiary }}>SHARED RECORD · ACME STUDIO</span>
        </div>
        {["Task #482 · Pay Northwind invoice", "Run 7f3a · finance agent", "Approval · Lena K."].map((line, i) => (
          <div key={line} style={{ marginTop: 12, display: "flex", alignItems: "center", gap: 10, fontSize: 17, opacity: w(t, recordAt + 6 + i * 6, 10) }}>
            <Check size={16} /> {line}
          </div>
        ))}
      </div>
    </>
  );
}

/* ---------------- Product demo on the display (monitor → approve) ---------------- */

const DisplayShot: React.FC<{ t: number; scale: number; ox: number; oy: number; dx?: number; dy?: number; children?: React.ReactNode; screen: React.ReactNode }> = ({ t, scale, ox, oy, dx = 0, dy = 0, children, screen }) => (
  <>
    <div style={{ position: "absolute", inset: 0, background: "radial-gradient(90% 70% at 50% 0%, #fbfaf7 0%, #efece5 60%, #e6e2d9 100%)" }} />
    <div style={{ position: "absolute", left: 0, right: 0, top: 1000, bottom: 0, background: "linear-gradient(180deg, #e4e0d6, #ddd8cd)" }} />
    <div style={{ position: "absolute", inset: 0, transformOrigin: `${ox}px ${oy}px`, transform: `translate(${dx}px, ${dy}px) scale(${scale})` }}>
      <Display t={t}>{screen}</Display>
      {children}
    </div>
  </>
);

export function Monitor({ t, index }: P) {
  const ownerAt = wordAt(index, "owner");
  const historyAt = wordAt(index, "history");
  const evidenceAt = wordAt(index, "evidence");
  const intro = w(t, 0, 30);
  const push = w(t, evidenceAt - 12, 50);
  return (
    <>
      <DisplayShot t={t} scale={0.94 + 0.06 * intro + 0.2 * push} ox={1330} oy={560} dy={24 * (1 - intro) + 30 * push} screen={<ProductScreen t={t} ownerAt={ownerAt} historyAt={historyAt} evidenceAt={evidenceAt} />} />
      <div style={{ position: "absolute", left: 200, right: 200, top: 58 }}>
        <Spoken words={wordsFor(index)[0]} t={t} size={42} />
      </div>
    </>
  );
}

export function Approve({ t, index }: P) {
  const [legwork, matters] = wordsFor(index);
  const approveAt = wordAt(index, "approve") + 4;
  const zoom = w(t, 0, 40);
  const nextStep = { x: SCREEN.x + 190 + 24 + 18 + 253, y: SCREEN.y + 590 };
  const button = { x: SCREEN.x + 190 + 24 + 18 + 452, y: SCREEN.y + 592 };
  const cursorK = w(t, matters[0].at, 34);
  const from = { x: button.x + 260, y: button.y + 180 };
  return (
    <>
      <DisplayShot
        t={t + 174}
        scale={1.14 + 0.36 * zoom}
        ox={nextStep.x}
        oy={nextStep.y}
        dx={(960 - nextStep.x) * zoom}
        dy={(780 - nextStep.y) * zoom}
        screen={<ProductScreen t={t + 174} ownerAt={-100} historyAt={-100} evidenceAt={-100} approvedAt={approveAt + 174} />}
      >
        <NamedCursor x={from.x + (button.x - from.x) * cursorK} y={from.y + (button.y - from.y) * cursorK} name="Lena K." color="#e07a5f" show={w(t, matters[0].at - 4, 8)} pressed={t >= approveAt - 4 && t < approveAt + 2} />
      </DisplayShot>
      <div style={{ position: "absolute", left: 0, right: 0, top: 0, height: 250, background: "linear-gradient(180deg, rgba(244,242,238,.97) 55%, rgba(244,242,238,0))" }} />
      <div style={{ position: "absolute", left: 200, right: 200, top: 50 }}>
        <Spoken words={legwork} t={t} size={42} />
        <div style={{ height: 6 }} />
        <Spoken words={matters} t={t} size={42} />
      </div>
      <Sfx at={approveAt - 3} src="click" volume={0.45} />
      <Sfx at={approveAt} src="chime" volume={0.4} />
    </>
  );
}

export function Connectors({ t, index }: P) {
  const tiles = [
    [Mail, "Email", "email"], [Calendar, "Calendar", "calendars"], [FolderOpen, "Files", "files"], [Users, "CRM", "CRM"],
    [MessageCircle, "Chat", "tools"], [FileSpreadsheet, "Sheets", "tools"], [Phone, "Calls", "tools"], [Receipt, "Billing", "tools"],
  ] as const;
  const hub = { x: 1380, y: 560 };
  return (
    <>
      <WarmBg t={t} />
      <div style={{ position: "absolute", left: 130, top: 360, width: 700 }}>
        <Spoken words={wordsFor(index)[0]} t={t} size={54} align="left" />
      </div>
      <svg width="1920" height="1080" style={{ position: "absolute", inset: 0 }}>
        {tiles.map(([, , cue], i) => {
          const a = (i / tiles.length) * Math.PI * 2 - Math.PI / 2;
          const x = hub.x + Math.cos(a) * 330;
          const y = hub.y + Math.sin(a) * 330;
          const at = wordAt(index, cue) - 6 + (cue === "tools" ? i * 3 : 0);
          const k = w(t, at, 14);
          const u = ((t - at) * 0.025) % 1;
          return (
            <g key={i} opacity={k}>
              <line x1={x} y1={y} x2={hub.x} y2={hub.y} stroke={INK7} strokeOpacity={0.18} strokeWidth={2} />
              {t > at + 10 ? <circle cx={x + (hub.x - x) * u} cy={y + (hub.y - y) * u} r={5} fill={INK7} opacity={0.55} /> : null}
            </g>
          );
        })}
      </svg>
      {tiles.map(([Icon, label, cue], i) => {
        const a = (i / tiles.length) * Math.PI * 2 - Math.PI / 2;
        const x = hub.x + Math.cos(a) * 330;
        const y = hub.y + Math.sin(a) * 330;
        const at = wordAt(index, cue) - 6 + (cue === "tools" ? i * 3 : 0);
        const k = w(t, at, 14);
        return (
          <div key={label} style={{ position: "absolute", left: x - 70, top: y - 70, width: 140, height: 140, ...cardStyle, borderRadius: 30, display: "flex", flexDirection: "column", alignItems: "center", justifyContent: "center", gap: 10, opacity: k, transform: `scale(${0.8 + 0.2 * k})` }}>
            <Icon size={38} color={INK7} strokeWidth={1.6} />
            <span style={{ fontSize: 16, color: L.secondary }}>{label}</span>
          </div>
        );
      })}
      <div style={{ position: "absolute", left: hub.x - 80, top: hub.y - 80, width: 160, height: 160, borderRadius: 42, background: INK7, display: "grid", placeItems: "center", boxShadow: "0 30px 60px rgba(0,0,0,.2)", opacity: w(t, 4, 14) }}>
        <div style={{ width: 58, height: 58, borderRadius: 16, background: "#f3f0e8", transform: "rotate(-8deg)" }} />
      </div>
    </>
  );
}

export function Steps({ t, index }: P) {
  const steps = [
    { label: "Connect", at: wordAt(index, "connect") },
    { label: "Configure", at: wordAt(index, "set") },
    { label: "Review", at: wordAt(index, "review") },
  ];
  return (
    <>
      <WarmBg t={t} />
      <div style={{ position: "absolute", left: 200, right: 200, top: 110 }}>
        <Spoken words={wordsFor(index)[0]} t={t} size={54} />
      </div>
      <div style={{ position: "absolute", left: 160, right: 160, top: 330, display: "grid", gridTemplateColumns: "1fr 1fr 1fr", gap: 30 }}>
        {steps.map((step, i) => {
          const on = w(t, step.at - 4, 12);
          return (
            <div key={step.label} style={{ ...cardStyle, height: 470, padding: "24px 26px", opacity: 0.45 + 0.55 * on, transform: `translateY(${(1 - on) * 18}px)`, border: `1px solid ${on > 0.5 ? INK7 : L.border}` }}>
              <div style={{ display: "flex", alignItems: "center", gap: 12 }}>
                <div style={{ width: 34, height: 34, borderRadius: "50%", display: "grid", placeItems: "center", background: on > 0.5 ? INK7 : "#fff", border: `1.5px solid ${on > 0.5 ? INK7 : L.borderStrong}`, color: on > 0.5 ? "#fff" : L.tertiary, fontSize: 15, fontWeight: 700 }}>{i + 1}</div>
                <span style={{ fontSize: 28, fontWeight: 600, letterSpacing: "-0.03em" }}>{step.label}</span>
              </div>
              <div style={{ marginTop: 26, display: "flex", flexDirection: "column", gap: 12 }}>
                {i === 0 ? [[Mail, "Email"], [Calendar, "Calendar"], [FolderOpen, "Files"], [Users, "CRM"]].map(([Icon, name], j) => (
                  <div key={name as string} style={{ display: "flex", alignItems: "center", gap: 12, fontSize: 18 }}>
                    {React.createElement(Icon as typeof Mail, { size: 20, color: INK7 })}{name as string}
                    <div style={{ marginLeft: "auto", width: 44, height: 26, borderRadius: 999, background: w(t, step.at + j * 5, 6) > 0.5 ? INK7 : "#e1ddd3", position: "relative" }}>
                      <div style={{ position: "absolute", top: 3, left: 3 + 18 * w(t, step.at + j * 5, 6), width: 20, height: 20, borderRadius: "50%", background: "#fff" }} />
                    </div>
                  </div>
                )) : null}
                {i === 1 ? (
                  <>
                    {[["Payments over $1,000", "need a person"], ["Emails to customers", "need review"], ["Contracts", "need an owner"]].map(([rule, effect], j) => (
                      <div key={rule} style={{ padding: "12px 14px", borderRadius: 12, background: "#f7f5f0", border: `1px solid ${L.border}`, fontSize: 16, opacity: w(t, step.at + j * 5, 8) }}>
                        <div style={{ display: "flex", alignItems: "center", gap: 8 }}><Lock size={15} /> <b style={{ fontWeight: 600 }}>{rule}</b></div>
                        <div style={{ marginTop: 3, color: L.secondary }}>{effect}</div>
                      </div>
                    ))}
                  </>
                ) : null}
                {i === 2 ? (
                  <>
                    {["#482 · Pay Northwind invoice", "#479 · Renew insurance", "#476 · October payroll", "#471 · Q3 close checklist"].map((task, j) => (
                      <div key={task} style={{ display: "flex", alignItems: "center", gap: 10, fontSize: 16, padding: "8px 0", borderBottom: `1px solid ${L.border}`, opacity: w(t, step.at + j * 4, 8) }}>
                        {t > step.at + 10 + j * 5 ? <Check size={16} /> : <ShieldCheck size={16} color={L.tertiary} />} {task}
                      </div>
                    ))}
                  </>
                ) : null}
              </div>
            </div>
          );
        })}
      </div>
      {steps.map((step) => <Sfx key={step.label} at={step.at - 4} src="pop" volume={0.3} />)}
    </>
  );
}

export function End({ t, index }: P) {
  const [, tagline] = wordsFor(index);
  const k = w(t, 2, 20);
  return (
    <>
      <div style={{ position: "absolute", inset: 0, background: `radial-gradient(60% 55% at 50% 45%, #fffdf9 0%, ${WARM} 60%, #e9e4da 100%)` }} />
      <div style={{ position: "absolute", left: "50%", top: "46%", width: 1200, height: 700, marginLeft: -600, marginTop: -350, borderRadius: "50%", background: "radial-gradient(closest-side, rgba(242,196,150,.35), transparent)", filter: "blur(20px)", opacity: k }} />
      <div style={{ position: "absolute", left: 0, right: 0, top: 380, textAlign: "center" }}>
        <div style={{ display: "inline-flex", alignItems: "center", gap: 30, opacity: k, filter: k < 0.97 ? `blur(${(1 - k) * 12}px)` : undefined, transform: `scale(${0.96 + 0.04 * k})` }}>
          <div style={{ width: 80, height: 80, borderRadius: 22, background: INK7, transform: "rotate(-8deg)" }} />
          <span style={{ fontFamily: SERIF, fontSize: 186, lineHeight: 1, color: INK7 }}>Company OS</span>
        </div>
        <div style={{ marginTop: 34 }}>
          <Spoken words={tagline} t={t} size={40} weight={400} />
        </div>
        <div style={{ marginTop: 40, fontFamily: GMONO, fontSize: 15, letterSpacing: "0.2em", color: L.tertiary, opacity: w(t, 90, 20) }}>TASKS · AGENTS · APPROVALS · MEMORY · RECEIPTS</div>
      </div>
      <Sfx at={4} src="chime" volume={0.35} />
    </>
  );
}
