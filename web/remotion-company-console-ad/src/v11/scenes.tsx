import React from "react";
import {
  Bot,
  Brain,
  Calendar,
  Check,
  CircleDot,
  FileSpreadsheet,
  FolderOpen,
  Inbox,
  Lock,
  Mail,
  MessageCircle,
  Phone,
  Plus,
  Paperclip,
  Receipt,
  Search,
  ShieldCheck,
  Target,
  UserCheck,
  Users,
  type LucideIcon,
} from "lucide-react";
import { Person, Status } from "../v3/kit";
import { GMONO, INK7, L, NIGHT, ParticleField, SANS, SERIF, Settle, Sfx, Spoken, Typed, WARM, w, wordAt, wordsFor } from "./kit";

export type P = { t: number; dur: number; index: number };

const Warm: React.FC = () => <div style={{ position: "absolute", inset: 0, background: `radial-gradient(70% 60% at 50% 45%, #faf9f6 0%, ${WARM} 70%)` }} />;
const Night: React.FC = () => <div style={{ position: "absolute", inset: 0, background: NIGHT }} />;

/* ============================== COLD OPEN ============================== */

export function Signals({ t, index }: P) {
  const counters = [
    ["EMAILS", 8237],
    ["MESSAGES", 112376],
    ["TASKS", 32981],
    ["APPROVALS", 1293],
  ] as const;
  return (
    <>
      <Night />
      <ParticleField t={t} intensity={w(t, 0, 30)} />
      <div style={{ position: "absolute", right: 150, top: 300, display: "flex", flexDirection: "column", gap: 26 }}>
        {counters.map(([label, value], i) => (
          <div key={label} style={{ opacity: w(t, 14 + i * 8, 10) }}>
            <div style={{ fontFamily: GMONO, fontSize: 13, letterSpacing: "0.18em", color: "rgba(255,255,255,.45)" }}>{label}</div>
            <div style={{ fontFamily: GMONO, fontSize: 34, color: "#fff", fontVariantNumeric: "tabular-nums" }}>{Math.round(value * (0.82 + 0.18 * w(t, 14, 110))).toLocaleString("en-US")}</div>
          </div>
        ))}
      </div>
      <div style={{ position: "absolute", left: 140, bottom: 150, width: 1100 }}>
        <Spoken words={wordsFor(index)[0]} t={t} dark size={46} align="left" />
      </div>
    </>
  );
}

const LOG = [
  ["09:14:58", "M. Ortiz", "Can you send the updated invoice?"],
  ["09:15:02", "L. Kim", "On it."],
  ["09:15:09", "M. Ortiz", "Who is approving the Northwind payment?"],
  ["09:15:15", "L. Kim", "Checking the PO with the finance team."],
  ["09:15:18", "O. Diaz", "Is this the same as last month?"],
  ["09:15:28", "M. Ortiz", "Sounds good."],
];

export function Channels({ t, index }: P) {
  const words = wordsFor(index)[0];
  const shot = words.reduce((found, word, i) => (t >= word.at - 2 ? i : found), 0);
  return (
    <>
      <Night />
      {shot === 0 ? (
        <div style={{ position: "absolute", left: 360, top: 220, width: 1200, fontFamily: GMONO, fontSize: 22, color: "rgba(255,255,255,.8)" }}>
          {["Inbox (38)", "RE: Invoice #2291 — Northwind Supply", "Fwd: Vendor call notes", "RE: RE: payroll question", "Contract renewal — action needed", "New customer request"].map((line, i) => (
            <div key={line} style={{ height: 58, borderBottom: "1px solid rgba(255,255,255,.08)", display: "flex", alignItems: "center", gap: 20, opacity: w(t, i * 2, 6) }}>
              <Mail size={18} color="rgba(255,255,255,.5)" /> {line}
            </div>
          ))}
        </div>
      ) : null}
      {shot === 1 ? (
        <div style={{ position: "absolute", left: 300, top: 200, width: 1320, padding: "30px 40px", border: "1px solid rgba(255,255,255,.15)", fontFamily: GMONO, fontSize: 21, color: "#e9edf2" }}>
          <div style={{ display: "grid", gridTemplateColumns: "150px 170px 1fr", color: "rgba(255,255,255,.4)", fontSize: 14, letterSpacing: "0.14em", marginBottom: 14 }}><span>TIME</span><span>PARTICIPANT</span><span>MESSAGE</span></div>
          {LOG.map((line, i) => (
            <div key={line[0]} style={{ display: "grid", gridTemplateColumns: "150px 170px 1fr", height: 50, opacity: w(t - words[1].at, i * 2, 5) }}>
              <span style={{ color: "rgba(255,255,255,.5)" }}>{line[0]}</span><span>{line[1]}</span><span>{line[2]}</span>
            </div>
          ))}
        </div>
      ) : null}
      {shot === 2 ? (
        <div style={{ position: "absolute", left: 280, top: 200, width: 1360, display: "grid", gridTemplateColumns: "repeat(6, 1fr)", gap: 10, fontFamily: GMONO, fontSize: 19, color: "#e9edf2" }}>
          {Array.from({ length: 48 }, (_, i) => (
            <div key={i} style={{ padding: "12px 10px", border: "1px solid rgba(255,255,255,.1)", color: i % 7 === 3 ? "#fff" : "rgba(255,255,255,.65)", opacity: w(t - words[2].at, (i % 12), 4) }}>
              {i % 6 === 0 ? `INV-${2240 + i}` : `$${((i * 379) % 9000 + 120).toLocaleString("en-US")}`}
            </div>
          ))}
        </div>
      ) : null}
      {shot === 3 ? (
        <svg width="1920" height="1080" style={{ position: "absolute", inset: 0 }}>
          {Array.from({ length: 120 }, (_, i) => {
            const h = 20 + Math.abs(Math.sin(i * 0.7 + t / 3)) * 220 * (0.4 + 0.6 * Math.abs(Math.sin(i / 9)));
            return <rect key={i} x={360 + i * 10} y={540 - h / 2} width={5} height={h} rx={2} fill="#e8f0ff" opacity={0.75} />;
          })}
          <text x="360" y="820" fill="rgba(255,255,255,.55)" fontFamily="monospace" fontSize="22">00:27:31 · call recording</text>
        </svg>
      ) : null}
      <div style={{ position: "absolute", left: 140, top: 110, fontFamily: SANS, fontSize: 64, fontWeight: 600, letterSpacing: "-0.04em", color: "#fff" }}>{words[shot].text}</div>
      {words.map((word) => <Sfx key={word.at} at={word.at - 2} src="click" volume={0.3} />)}
    </>
  );
}

/* ============================== LIGHT WORLD ============================== */

// Version X: the one scene that changes. V7 whipped each phrase across the frame
// in about a second; here each phrase lands, rests where it can be read, and is
// held: "dozens of tools" through the spliced pause after the comma, then
// "hundreds of / conversations" through the 2.5 s hold after the line.
const TOOLS: [LucideIcon, string][] = [
  [Mail, "Email"], [MessageCircle, "Chat"], [FileSpreadsheet, "Sheets"], [Calendar, "Calendar"], [Phone, "Calls"], [FolderOpen, "Files"],
  [Receipt, "Invoices"], [Inbox, "Shared inbox"], [Users, "CRM"], [Paperclip, "Attachments"], [Search, "Search"], [Target, "Goals"],
];
const COUNTERPARTIES = ["Northwind Supply", "Riverline", "Atlas Print", "Harbor Freight", "Crane & Sons", "Meridian Kitchens", "Bluepeak Legal", "Oakridge Dental", "Summit Roofing", "Lumen Studio", "Cedar & Pine", "Fieldhouse Co."];

export function Tools({ t, dur, index }: P) {
  const dozens = wordAt(index, "dozens");
  const exit = dur - 14; // leaves with the smear; the hard cut lands on "and hundreds"
  return (
    <>
      <Warm />
      <div style={{ position: "absolute", inset: 0, opacity: 1 - w(t, exit, 10) }}>
        {TOOLS.map(([Icon, label], i) => {
          // Two gentle arcs, six above and six below the phrase, never across it.
          const above = i % 2 === 0, slot = Math.floor(i / 2), u = (slot - 2.5) / 2.5;
          const x = 960 + u * 760 - 115;
          const y = above ? 190 - (1 - u * u) * 70 : 700 + (1 - u * u) * 70;
          const k = w(t, 1 + i * 3, 12); // the tools gather while "spread across" is spoken, so the frame is never empty
          return (
            <div key={label} style={{ position: "absolute", left: x, top: y + Math.sin((t + i * 23) / 36) * 6, opacity: k, transform: `scale(${0.82 + 0.18 * k})`, filter: k < 0.98 ? `blur(${(1 - k) * 8}px)` : undefined }}>
              <div style={{ width: 230, display: "flex", alignItems: "center", gap: 14, padding: "16px 20px", borderRadius: 18, background: "#fff", border: `1px solid ${L.border}`, boxShadow: "0 18px 44px rgba(20,20,30,.09)", fontFamily: SANS, fontSize: 24, color: INK7, whiteSpace: "nowrap" }}>
                <Icon size={28} strokeWidth={1.7} /> {label}
              </div>
            </div>
          );
        })}
      </div>
      <Settle text="dozens of tools" t={t} enter={dozens - 6} exit={exit} size={200} y={352} />
      <Sfx at={dozens - 4} src="click" volume={0.22} />
    </>
  );
}

export function Conversations({ t, index }: P) {
  const hundreds = wordAt(index, "hundreds");
  const conversations = wordAt(index, "conversations");
  const push = 1 + 0.035 * w(t, hundreds, 90);
  return (
    <>
      <Warm />
      <div style={{ position: "absolute", inset: 0, transform: `scale(${push})` }}>
        {Array.from({ length: 30 }, (_, i) => {
          const col = i % 6, row = Math.floor(i / 6);
          const x = 40 + col * 318 + (row % 2) * 110;
          const y = 60 + row * 205;
          const k = w(t, conversations - 6 + ((i * 7) % 30) * 1.4, 12);
          return (
            <div key={i} style={{ position: "absolute", left: x, top: y + Math.sin((t + i * 17) / 40) * 5, opacity: k * 0.9, filter: k < 0.98 ? `blur(${(1 - k) * 6}px)` : undefined }}>
              <div style={{ display: "flex", alignItems: "center", gap: 10, padding: "10px 14px", borderRadius: 12, background: "#fff", border: `1px solid ${L.border}`, boxShadow: "0 10px 28px rgba(20,20,30,.06)", fontFamily: SANS, fontSize: 18, color: L.secondary, whiteSpace: "nowrap" }}>
                <Person initials={COUNTERPARTIES[i % COUNTERPARTIES.length].split(" ").map((part) => part[0]).join("").slice(0, 2).toUpperCase()} size={28} />
                {COUNTERPARTIES[i % COUNTERPARTIES.length]}
                <span style={{ fontFamily: GMONO, fontSize: 14, color: "#8f8a80" }}>{3 + ((i * 11) % 27)} msgs</span>
              </div>
            </div>
          );
        })}
        <div style={{ position: "absolute", left: 0, right: 0, top: 250, height: 560, background: `radial-gradient(50% 50% at 50% 50%, ${WARM} 55%, rgba(244,242,238,0) 100%)` }} />
        <Settle text="hundreds of" t={t} enter={Math.max(0, hundreds - 10)} enterLength={14} size={220} y={300} />
        <Settle text="conversations" t={t} enter={conversations - 8} size={220} y={540} />
      </div>
    </>
  );
}

export function Changes({ t }: P) {
  return (
    <>
      <Warm />
      <div style={{ position: "absolute", left: 0, right: 0, top: 480, textAlign: "center" }}>
        <Typed text="Company OS brings it together" t={t} start={6} cps={0.6} size={72} />
      </div>
      <Sfx at={6} src="click" volume={0.2} />
    </>
  );
}


/** Understand the company: goals, people and definitions in one profile. */
export function Understand({ t, index }: P) {
  const goals = wordAt(index, "goals");
  const people = wordAt(index, "people");
  const measure = wordAt(index, "measure");
  const section = (at: number) => ({ opacity: w(t, at - 4, 12), transform: `translateY(${(1 - w(t, at - 4, 12)) * 14}px)` });
  const label = { fontFamily: GMONO, fontSize: 12, letterSpacing: "0.14em", color: L.tertiary, marginBottom: 12 } as const;
  const row = { display: "flex", alignItems: "center", gap: 12, height: 46, borderTop: `1px solid ${L.border}`, fontSize: 18, color: INK7 } as const;
  return (
    <>
      <Warm />
      <div style={{ position: "absolute", left: 140, top: 380, width: 720 }}>
        <Spoken words={wordsFor(index)[0]} t={t} size={56} align="left" />
      </div>
      <div style={{ position: "absolute", left: 1000, top: 150, width: 760, padding: "28px 32px", borderRadius: 22, background: "#fff", border: `1px solid ${L.border}`, boxShadow: "0 30px 80px rgba(20,20,30,.1)", fontFamily: SANS, opacity: w(t, goals - 12, 12), transform: `translateY(${(1 - w(t, goals - 12, 12)) * 20}px)` }}>
        <div style={{ display: "flex", alignItems: "center", gap: 10, fontSize: 18, fontWeight: 600, color: INK7, marginBottom: 20 }}>
          <div style={{ width: 16, height: 16, borderRadius: 5, background: INK7, transform: "rotate(-8deg)" }} /> Harlow & Co. · company profile
        </div>
        <div style={section(goals)}>
          <div style={label}>GOALS</div>
          {[["Close Q3 books by Oct 31", L.ok], ["Grow repeat orders 15% this year", L.wait]].map(([text, dot]) => (
            <div key={text} style={row}><Target size={18} strokeWidth={1.7} />{text}<span style={{ marginLeft: "auto", width: 8, height: 8, borderRadius: "50%", background: dot }} /></div>
          ))}
        </div>
        <div style={{ ...section(people), marginTop: 22 }}>
          <div style={label}>PEOPLE AND AGENTS</div>
          {[["LK", "Lena K.", "Finance lead · approves payments"], ["OD", "Omar D.", "Operations · owns suppliers"]].map(([initials, name, role]) => (
            <div key={name} style={row}><Person initials={initials} size={28} /><b style={{ fontWeight: 600 }}>{name}</b><span style={{ color: L.secondary }}>{role}</span></div>
          ))}
          <div style={row}><div style={{ width: 28, height: 28, borderRadius: "50%", background: INK7, display: "grid", placeItems: "center" }}><Bot size={15} color="#fff" /></div><b style={{ fontWeight: 600 }}>Finance agent</b><span style={{ color: L.secondary }}>matches invoices · drafts replies</span></div>
        </div>
        <div style={{ ...section(measure), marginTop: 22 }}>
          <div style={label}>HOW YOU MEASURE SUCCESS</div>
          {[["On-time delivery", "shipped by the promised date"], ["Repeat customer", "a second order within 90 days"]].map(([name, meaning]) => (
            <div key={name} style={row}><b style={{ fontWeight: 600 }}>{name}</b><span style={{ fontFamily: GMONO, fontSize: 14, color: L.secondary }}>= {meaning}</span></div>
          ))}
        </div>
      </div>
    </>
  );
}

/* ---------------- The product on a studio display ---------------- */

export const SCREEN = { x: 396, y: 246, w: 1128, h: 658 };

const HISTORY = [
  { time: "09:12", icon: Mail, text: "Invoice received from Northwind Supply" },
  { time: "09:12", icon: Inbox, text: "Task created from the email" },
  { time: "09:13", icon: Bot, text: "Finance agent matched it to PO-2291" },
  { time: "09:13", icon: ShieldCheck, text: "Approval requested from Lena K." },
  { time: "now", icon: UserCheck, text: "Waiting for Lena K." },
];

const FileCard: React.FC<{ name: string; meta: string; t: number; at: number; lines?: number }> = ({ name, meta, t, at, lines = 4 }) => {
  const k = w(t, at, 12);
  return (
    <div style={{ display: "flex", gap: 12, alignItems: "center", padding: 10, borderRadius: 12, background: "#fff", border: `1px solid ${k > 0.5 ? INK7 : L.border}`, boxShadow: k > 0.5 ? "0 10px 24px rgba(20,20,30,.1)" : "none", opacity: 0.35 + 0.65 * k, transform: `translateY(${(1 - k) * 10}px)` }}>
      <div style={{ width: 46, height: 58, borderRadius: 6, background: "#f6f4ef", border: `1px solid ${L.border}`, padding: "8px 6px", display: "flex", flexDirection: "column", gap: 4 }}>
        {Array.from({ length: lines }, (_, i) => <div key={i} style={{ height: 3, width: `${90 - i * 14}%`, borderRadius: 2, background: "#d8d3c8" }} />)}
      </div>
      <div>
        <div style={{ fontSize: 15, fontWeight: 600, color: INK7 }}>{name}</div>
        <div style={{ marginTop: 3, fontFamily: GMONO, fontSize: 12, color: L.tertiary }}>{meta}</div>
      </div>
    </div>
  );
};

export const ProductScreen: React.FC<{ t: number; ownerAt: number; historyAt: number; evidenceAt: number; approvedAt?: number }> = ({ t, ownerAt, historyAt, evidenceAt, approvedAt = Infinity }) => {
  const approved = t >= approvedAt;
  const ownerPulse = w(t, ownerAt, 8) * (1 - w(t, ownerAt + 22, 16));
  return (
    <div style={{ position: "absolute", inset: 0, background: "#fbfaf7", fontFamily: SANS, display: "flex" }}>
      <div style={{ width: 190, borderRight: `1px solid ${L.border}`, background: "#f6f4ef", padding: "18px 14px", display: "flex", flexDirection: "column", gap: 4 }}>
        <div style={{ display: "flex", alignItems: "center", gap: 8, fontSize: 15, fontWeight: 600, color: INK7, margin: "0 6px 16px" }}>
          <div style={{ width: 13, height: 13, borderRadius: 4, background: INK7, transform: "rotate(-8deg)" }} />Company OS
        </div>
        {[[Inbox, "Inbox", "12"], [CircleDot, "Tasks", ""], [Bot, "Agents", ""], [ShieldCheck, "Approvals", "1"], [Brain, "Memory", ""], [Receipt, "Receipts", ""]].map(([Icon, label, badge]) => {
          const on = label === "Tasks";
          return (
            <div key={label as string} style={{ display: "flex", alignItems: "center", gap: 10, padding: "8px 10px", borderRadius: 9, background: on ? "#fff" : "transparent", boxShadow: on ? "0 1px 3px rgba(0,0,0,.06)" : "none", fontSize: 14, color: on ? INK7 : L.secondary, fontWeight: on ? 600 : 400 }}>
              {React.createElement(Icon as typeof Mail, { size: 15, color: on ? INK7 : L.secondary, strokeWidth: 1.8 })}
              {label as string}
              {badge ? <span style={{ marginLeft: "auto", fontSize: 11, padding: "1px 7px", borderRadius: 999, background: "#e8e4db", color: L.secondary }}>{badge as string}</span> : null}
            </div>
          );
        })}
      </div>
      <div style={{ flex: 1, display: "flex", flexDirection: "column" }}>
        <div style={{ height: 46, display: "flex", alignItems: "center", gap: 10, padding: "0 22px", borderBottom: `1px solid ${L.border}`, fontSize: 13, color: L.secondary }}>
          <span>Tasks</span><span style={{ color: L.tertiary }}>/</span><span style={{ color: INK7, fontWeight: 600 }}>#482</span>
          <div style={{ marginLeft: "auto", display: "flex", alignItems: "center", gap: 8, padding: "5px 12px", width: 190, borderRadius: 8, border: `1px solid ${L.border}`, color: L.tertiary }}><Search size={13} /> Search</div>
          <div style={{ display: "flex", marginLeft: 8 }}>
            {["LK", "OD"].map((n, i) => <div key={n} style={{ marginLeft: i ? -8 : 0 }}><Person initials={n} size={24} /></div>)}
            <div style={{ marginLeft: -8, width: 24, height: 24, borderRadius: "50%", background: "#4f7cf0", display: "grid", placeItems: "center", border: "2px solid #fbfaf7" }}><Bot size={12} color="#fff" /></div>
          </div>
        </div>
        <div style={{ padding: "18px 24px 0" }}>
          <div style={{ display: "flex", alignItems: "center" }}>
            <div>
              <div style={{ fontSize: 11, fontWeight: 600, letterSpacing: "0.1em", color: L.tertiary }}>TASK #482 · FINANCE</div>
              <div style={{ marginTop: 4, fontSize: 28, fontWeight: 600, letterSpacing: "-0.03em", color: INK7 }}>Pay Northwind invoice</div>
            </div>
            <div style={{ marginLeft: "auto" }}>{approved ? <Status color={L.ok}>Approved · payment scheduled</Status> : <Status color={L.wait}>Waiting for approval</Status>}</div>
          </div>
          <div style={{ marginTop: 14, display: "flex", gap: 8 }}>
            <div style={{ position: "relative", display: "flex", alignItems: "center", gap: 8, padding: "6px 12px 6px 6px", borderRadius: 999, border: `1px solid ${ownerPulse > 0.3 ? INK7 : L.border}`, background: "#fff", fontSize: 13, color: INK7, boxShadow: `0 0 0 ${ownerPulse * 6}px rgba(22,21,15,.08)` }}>
              <Person initials="LK" size={22} /> Owner · <b style={{ fontWeight: 600 }}>Lena K.</b>
            </div>
            {[[Target, "Goal · Close Q3 books"], [Calendar, "Due Oct 30"], [Bot, "Finance agent"]].map(([Icon, label]) => (
              <div key={label as string} style={{ display: "flex", alignItems: "center", gap: 7, padding: "6px 12px", borderRadius: 999, border: `1px solid ${L.border}`, background: "#fff", fontSize: 13, color: L.secondary }}>
                {React.createElement(Icon as typeof Mail, { size: 13, color: L.secondary, strokeWidth: 1.8 })}{label as string}
              </div>
            ))}
          </div>
        </div>
        <div style={{ flex: 1, display: "flex", gap: 18, padding: "18px 24px 20px" }}>
          <div style={{ flex: 1, borderRadius: 14, border: `1px solid ${L.border}`, background: "#fff", padding: "14px 18px", display: "flex", flexDirection: "column" }}>
            <div style={{ fontSize: 12, fontWeight: 600, letterSpacing: "0.08em", color: L.tertiary, marginBottom: 6 }}>HISTORY</div>
            {HISTORY.map((base, i) => {
              const row = approved && base.time === "now" ? { time: "14:14", icon: Check, text: "Lena K. approved the payment" } : base;
              const k = w(t, historyAt - 8 + i * 5, 10);
              const Icon = row.icon;
              return (
                <div key={i} style={{ display: "flex", alignItems: "center", gap: 12, height: 50, borderTop: i ? `1px solid ${L.border}` : "none", opacity: k, transform: `translateX(${(1 - k) * 16}px)` }}>
                  <span style={{ width: 44, fontFamily: GMONO, fontSize: 12, color: L.tertiary }}>{row.time}</span>
                  <div style={{ width: 28, height: 28, borderRadius: 8, display: "grid", placeItems: "center", background: "#f6f4ef" }}><Icon size={14} color={INK7} strokeWidth={1.8} /></div>
                  <span style={{ fontSize: 14, color: INK7 }}>{row.text}</span>
                  {row.time === "now" ? <span style={{ marginLeft: "auto", width: 7, height: 7, borderRadius: "50%", background: L.wait }} /> : null}
                </div>
              );
            })}
            <div style={{ marginTop: "auto", display: "flex", alignItems: "center", gap: 12, padding: "12px 14px", borderRadius: 12, background: "#f6f4ef", opacity: w(t, historyAt + 22, 12) }}>
              <div>
                <div style={{ fontSize: 11, fontWeight: 600, letterSpacing: "0.08em", color: L.tertiary }}>NEXT STEP</div>
                <div style={{ marginTop: 3, fontSize: 14, color: INK7 }}>{approved ? "Payment scheduled for Oct 30 · receipt issued" : "Lena K. approves the $4,200 payment"}</div>
              </div>
              {approved ? <div style={{ marginLeft: "auto" }}><Status color={L.ok}>Done</Status></div> : <div style={{ marginLeft: "auto", padding: "7px 14px", borderRadius: 9, background: INK7, color: "#fff", fontSize: 13, fontWeight: 600, transform: `scale(${t >= approvedAt - 4 && t < approvedAt ? 0.94 : 1})` }}>Approve</div>}
            </div>
          </div>
          <div style={{ width: 330, borderRadius: 14, border: `1px solid ${w(t, evidenceAt, 10) > 0.5 ? INK7 : L.border}`, background: "#faf9f5", padding: "14px 14px", display: "flex", flexDirection: "column", gap: 10 }}>
            <div style={{ display: "flex", alignItems: "center", fontSize: 12, fontWeight: 600, letterSpacing: "0.08em", color: L.tertiary }}>EVIDENCE <span style={{ marginLeft: "auto", display: "flex", alignItems: "center", gap: 5 }}><Paperclip size={12} /> 3</span></div>
            <FileCard name="invoice-2291.pdf" meta="PDF · 84 KB" t={t} at={evidenceAt} />
            <FileCard name="PO-2291.pdf" meta="Purchase order" t={t} at={evidenceAt + 6} lines={3} />
            <div style={{ padding: "10px 12px", borderRadius: 12, background: "#fff", border: `1px solid ${w(t, evidenceAt + 12, 10) > 0.5 ? INK7 : L.border}`, opacity: 0.35 + 0.65 * w(t, evidenceAt + 12, 10), display: "flex", alignItems: "center", gap: 10, fontSize: 14, color: INK7 }}>
              {approved ? <UserCheck size={15} /> : <Lock size={15} />} {approved ? "Approval receipt" : "Approval request"} <span style={{ marginLeft: "auto", fontFamily: GMONO, fontSize: 11, color: L.tertiary }}>{approved ? "signed" : "pending"}</span>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
};

/** A premium studio display: thin bezel, aluminium stand, contact shadow, glass glare. */
export const Display: React.FC<{ t: number; children: React.ReactNode }> = ({ t, children }) => {
  const sweep = ((t - 20) / 90) * 160 - 30;
  return (
    <>
      <div style={{ position: "absolute", left: 610, top: 1000, width: 700, height: 60, borderRadius: "50%", background: "radial-gradient(closest-side, rgba(40,35,25,.28), transparent)", filter: "blur(6px)" }} />
      <div style={{ position: "absolute", left: 885, top: 930, width: 150, height: 66, background: "linear-gradient(90deg, #b9b6b0, #e7e5e1 45%, #cfccc6 70%, #a9a6a0)", clipPath: "polygon(8% 0, 92% 0, 100% 100%, 0 100%)" }} />
      <div style={{ position: "absolute", left: 760, top: 992, width: 400, height: 14, borderRadius: 8, background: "linear-gradient(180deg, #e9e7e3, #b8b5ae)", boxShadow: "0 6px 14px rgba(0,0,0,.18)" }} />
      <div style={{ position: "absolute", left: SCREEN.x - 16, top: SCREEN.y - 16, width: SCREEN.w + 32, height: SCREEN.h + 32, borderRadius: 22, background: "linear-gradient(180deg, #2b2b2d, #161617)", boxShadow: "0 50px 110px rgba(40,35,25,.28), 0 12px 30px rgba(40,35,25,.18), inset 0 1px 0 rgba(255,255,255,.12)" }} />
      <div style={{ position: "absolute", left: SCREEN.x, top: SCREEN.y, width: SCREEN.w, height: SCREEN.h, borderRadius: 8, overflow: "hidden" }}>
        {children}
        <div style={{ position: "absolute", inset: 0, background: "linear-gradient(125deg, rgba(255,255,255,.10) 0%, rgba(255,255,255,0) 38%)", pointerEvents: "none" }} />
        <div style={{ position: "absolute", inset: 0, background: `linear-gradient(105deg, transparent ${sweep - 10}%, rgba(255,255,255,.18) ${sweep}%, transparent ${sweep + 10}%)`, pointerEvents: "none" }} />
      </div>
    </>
  );
};

export function Monitor({ t, index }: P) {
  const words = wordsFor(index)[0];
  const ownerAt = wordAt(index, "owner");
  const historyAt = wordAt(index, "history");
  const evidenceAt = wordAt(index, "evidence");
  const intro = w(t, 0, 26);
  const push = w(t, evidenceAt - 12, 50);
  const scale = 0.95 + 0.05 * intro + 0.2 * push;
  const dx = 0 * push;
  const dy = 20 * (1 - intro) + 30 * push;
  return (
    <>
      <div style={{ position: "absolute", inset: 0, background: "radial-gradient(90% 70% at 50% 0%, #fbfaf7 0%, #efece5 60%, #e6e2d9 100%)" }} />
      <div style={{ position: "absolute", left: 0, right: 0, top: 1000, bottom: 0, background: "linear-gradient(180deg, #e4e0d6, #ddd8cd)" }} />
      <div style={{ position: "absolute", inset: 0, transformOrigin: "1330px 560px", transform: `translate(${dx}px, ${dy}px) scale(${scale})` }}>
        <Display t={t}>
          <ProductScreen t={t} ownerAt={ownerAt} historyAt={historyAt} evidenceAt={evidenceAt} />
        </Display>
      </div>
      <div style={{ position: "absolute", left: 200, right: 200, top: 58 }}>
        <Spoken words={words} t={t} size={40} />
      </div>
    </>
  );
}

export function Agents({ t, index }: P) {
  const [legwork, matters] = wordsFor(index);
  const limitsAt = wordAt(index, "limits");
  const approveAt = wordAt(index, "approval") + 10;
  return (
    <>
      <Warm />
      <div style={{ position: "absolute", left: 140, top: 350, width: 720 }}>
        <Spoken words={legwork} t={t} size={60} align="left" />
        <div style={{ height: 20 }} />
        <Spoken words={matters} t={t} size={60} align="left" />
      </div>
      <div style={{ position: "absolute", left: 980, top: 150, width: 780, padding: "28px 32px", borderRadius: 20, background: "#fff", border: `1px solid ${L.border}`, boxShadow: "0 30px 80px rgba(20,20,30,.1)", fontFamily: SANS, opacity: w(t, 4, 14) }}>
        <div style={{ display: "flex", alignItems: "center", gap: 10 }}><Bot size={20} /><span style={{ fontSize: 18, fontWeight: 600 }}>Finance agent</span><span style={{ fontSize: 16, color: L.secondary }}>on task #482</span></div>
        {["Read the email from Northwind", "Found purchase order PO-2291", "Checked that the invoice matches"].map((step, i) => (
          <div key={step} style={{ display: "flex", alignItems: "center", gap: 12, height: 52, borderTop: `1px solid ${L.border}`, marginTop: i ? 0 : 12, opacity: w(t, 8 + i * 8, 8) }}>
            <Check size={18} /><span style={{ fontSize: 19, color: INK7 }}>{step}</span>
          </div>
        ))}
        <div style={{ marginTop: 12, display: "flex", flexWrap: "wrap", gap: 8, opacity: w(t, limitsAt - 4, 12) }}>
          <span style={{ fontFamily: GMONO, fontSize: 12, letterSpacing: "0.14em", color: L.tertiary, width: "100%" }}>LIMITS YOU SET</span>
          {[[Check, "Can read email"], [Check, "Can match invoices"], [Lock, "Cannot send payments"]].map(([Icon, text]) => (
            <span key={text as string} style={{ display: "inline-flex", alignItems: "center", gap: 7, padding: "7px 12px", borderRadius: 999, border: `1px solid ${L.border}`, background: WARM, fontSize: 15, color: INK7 }}>
              {React.createElement(Icon as typeof Mail, { size: 14, strokeWidth: 1.8 })}{text as string}
            </span>
          ))}
        </div>
        <div style={{ marginTop: 18, padding: "18px 20px", borderRadius: 14, background: WARM, border: `1px solid ${L.border}`, opacity: w(t, matters[0].at - 4, 12) }}>
          <div style={{ display: "flex", alignItems: "center", gap: 10, fontSize: 18 }}><Lock size={18} /> Pay $4,200 to Northwind · needs a person</div>
          <div style={{ marginTop: 14, display: "flex", alignItems: "center", gap: 12 }}>
            {t >= approveAt ? (
              <><Person initials="LK" size={32} /><span style={{ fontSize: 19, fontWeight: 600 }}>Approved by Lena K.</span><Status color={L.ok}>Recorded</Status></>
            ) : (
              <><span style={{ padding: "10px 20px", borderRadius: 12, background: INK7, color: "#fff", fontSize: 17, fontWeight: 600 }}>Approve</span><span style={{ padding: "10px 18px", borderRadius: 12, border: `1px solid ${L.borderStrong}`, fontSize: 17, fontWeight: 600 }}>Decline</span></>
            )}
          </div>
        </div>
      </div>
      <Sfx at={approveAt} src="chime" volume={0.35} />
    </>
  );
}

/** Return proof and help the company improve: a signed receipt and a reviewed memory. */
export function Proof({ t, index }: P) {
  const proofAt = wordAt(index, "proof");
  const resultAt = wordAt(index, "result");
  const remembers = wordAt(index, "remembers");
  const card = (at: number) => ({ opacity: w(t, at - 4, 12), transform: `translateY(${(1 - w(t, at - 4, 12)) * 16}px)` });
  const meta = { fontFamily: GMONO, fontSize: 14, color: L.secondary } as const;
  return (
    <>
      <Warm />
      <div style={{ position: "absolute", left: 140, top: 360, width: 740 }}>
        <Spoken words={wordsFor(index)[0]} t={t} size={54} align="left" />
      </div>
      <div style={{ position: "absolute", left: 1000, top: 170, width: 760, display: "flex", flexDirection: "column", gap: 24, fontFamily: SANS }}>
        <div style={{ ...card(resultAt), padding: "26px 30px", borderRadius: 20, background: "#fff", border: `1px solid ${L.border}`, boxShadow: "0 30px 80px rgba(20,20,30,.1)" }}>
          <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
            <Receipt size={20} strokeWidth={1.7} /><span style={{ fontSize: 19, fontWeight: 600, color: INK7 }}>Receipt R-4821</span>
            <span style={{ marginLeft: "auto" }}><Status color={L.ok}>Signed</Status></span>
          </div>
          <div style={{ marginTop: 16, fontSize: 22, fontWeight: 600, letterSpacing: "-0.02em", color: INK7 }}>Pay Northwind invoice · task #482</div>
          {[["Approved by", "Lena K. · 14:14"], ["Done by", "Finance agent"], ["Evidence", "invoice-2291.pdf · PO-2291.pdf"], ["Result", "payment scheduled for Oct 30"]].map(([key, value], i) => (
            <div key={key} style={{ display: "flex", alignItems: "center", height: 44, borderTop: `1px solid ${L.border}`, marginTop: i ? 0 : 14, opacity: w(t, proofAt + i * 4, 8) }}>
              <span style={{ width: 150, fontSize: 15, color: L.tertiary }}>{key}</span><span style={meta}>{value}</span>
            </div>
          ))}
        </div>
        <div style={{ ...card(remembers), padding: "22px 30px", borderRadius: 20, background: "#fff", border: `1px solid ${L.border}`, boxShadow: "0 24px 60px rgba(20,20,30,.08)" }}>
          <div style={{ display: "flex", alignItems: "center", gap: 10, fontSize: 17, fontWeight: 600, color: INK7 }}><Brain size={19} strokeWidth={1.7} /> Company memory</div>
          <div style={{ marginTop: 12, fontSize: 20, color: INK7, lineHeight: 1.35 }}>Northwind invoices are matched to a purchase order before anyone approves them.</div>
          <div style={{ marginTop: 10, ...meta }}>learned from task #482 · reviewed by Lena K.</div>
        </div>
      </div>
      <Sfx at={proofAt} src="pop" volume={0.28} />
    </>
  );
}

export function Connectors({ t, index }: P) {
  const tiles = [
    [Mail, "Email"], [Calendar, "Calendar"], [FolderOpen, "Files"], [Users, "CRM"],
    [MessageCircle, "Chat"], [FileSpreadsheet, "Sheets"], [Phone, "Calls"], [Receipt, "Billing"], [Plus, "More"],
  ] as const;
  const email = wordAt(index, "email");
  return (
    <>
      <Warm />
      <div style={{ position: "absolute", left: 140, top: 360, width: 760 }}>
        <Spoken words={wordsFor(index)[0]} t={t} size={54} align="left" />
      </div>
      <div style={{ position: "absolute", left: 1080, top: 250, display: "grid", gridTemplateColumns: "repeat(3, 160px)", gap: 22 }}>
        {tiles.map(([Icon, label], i) => {
          const k = w(t, email - 20 + i * 5, 12);
          return (
            <div key={label} style={{ height: 150, borderRadius: 24, background: "#fff", border: `1px solid ${L.border}`, boxShadow: "0 16px 40px rgba(20,20,30,.07)", display: "flex", flexDirection: "column", alignItems: "center", justifyContent: "center", gap: 12, opacity: k, transform: `scale(${0.8 + 0.2 * k})` }}>
              <Icon size={36} color={INK7} strokeWidth={1.6} />
              <span style={{ fontFamily: SANS, fontSize: 17, color: L.secondary }}>{label}</span>
            </div>
          );
        })}
      </div>
    </>
  );
}

export function End({ t, index }: P) {
  const [, tagline] = wordsFor(index);
  return (
    <>
      <Warm />
      <div style={{ position: "absolute", left: 0, right: 0, top: 400, textAlign: "center" }}>
        <div style={{ display: "inline-flex", alignItems: "center", gap: 24, opacity: w(t, 4, 14), filter: t < 14 ? `blur(${(1 - w(t, 4, 14)) * 10}px)` : undefined }}>
          <div style={{ width: 64, height: 64, borderRadius: 18, background: INK7, transform: "rotate(-8deg)" }} />
          <span style={{ fontFamily: SERIF, fontSize: 150, lineHeight: 1, color: INK7 }}>Company OS</span>
        </div>
        <div style={{ marginTop: 30 }}>
          <Spoken words={tagline} t={t} size={34} weight={400} />
        </div>
      </div>
      <Sfx at={4} src="chime" volume={0.35} />
    </>
  );
}
