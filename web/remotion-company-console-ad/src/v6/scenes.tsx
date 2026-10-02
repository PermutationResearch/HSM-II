import React from "react";
import {
  Bot,
  Calendar,
  Check,
  CircleDot,
  FileSpreadsheet,
  FileText,
  FolderOpen,
  Inbox,
  Lock,
  Mail,
  MessageCircle,
  Paperclip,
  Receipt,
  Send,
  ShieldCheck,
  Sparkles,
  UserCheck,
  Users,
} from "lucide-react";
import { Person, Status, typedText } from "../v3/kit";
import { Glass, L, Mesh, NamedCursor, SANS, SERIF, Sfx, Statement, TrailPill, rand, settle, v } from "./kit";

export type SceneProps = { t: number; fps: number; dur: number; beats: readonly number[] };

const LENA = "#e07a5f";
const AGENT = "#4f7cf0";

/* ---------------- The request swarm (hook → problem → reveal) ---------------- */

const REQUESTS: [typeof Mail, string][] = [
  [Mail, "Pay Northwind invoice"], [MessageCircle, "can you check this?"], [Calendar, "Vendor call · Tue"], [FileText, "New customer request"],
  [Receipt, "Refund #88"], [Mail, "Renew insurance"], [MessageCircle, "who has the PO?"], [FileSpreadsheet, "Q3 budget update"],
  [Calendar, "Board prep"], [Mail, "Contract review"], [MessageCircle, "payroll question"], [FileText, "Price list v4"],
];
const SWARM = 64;

type SwarmMode = "drift" | "fall" | "order";

const Swarm: React.FC<{ t: number; mode: SwarmMode; orderAt?: number; fallAt?: number; highlightFall?: boolean }> = ({ t, mode, orderAt = 0, fallAt = 0, highlightFall }) => (
  <div style={{ position: "absolute", inset: 0, perspective: 1300 }}>
    {Array.from({ length: SWARM }, (_, i) => {
      const [icon, label] = REQUESTS[i % REQUESTS.length];
      const Glyph = icon;
      const cx = -80 + rand(i + 1) * 2080;
      const cy = -40 + rand(i + 101) * 1160;
      const cz = -900 + rand(i + 201) * 1000;
      const rot = (rand(i + 301) - 0.5) * 30;
      const driftX = Math.sin((t + i * 17) / 55) * 30;
      const driftY = Math.cos((t + i * 11) / 65) * 22 - t * 0.4;
      let x = cx + driftX;
      let y = cy + driftY;
      let z = cz;
      let r = rot + Math.sin((t + i) / 40) * 4;
      let opacity = 0.92;
      if (mode === "fall") {
        const drop = v(t, fallAt + rand(i + 401) * 50, 60);
        const falls = rand(i + 501) > 0.72 || (highlightFall && i === 0);
        if (falls) {
          y += drop * drop * 900;
          r += drop * 40;
          opacity *= 1 - drop * 0.6;
        }
      }
      if (mode === "order") {
        const k = v(t, orderAt + (i % 16) * 1.5, 30);
        const col = i % 5;
        const row = Math.floor(i / 5);
        const gx = 190 + col * 316;
        const gy = 250 + row * 84;
        x = x + (gx - x) * k;
        y = y + (gy - y) * k;
        z = z * (1 - k);
        r = r * (1 - k);
        opacity = row < 8 ? 0.92 + 0.08 * k : 0.92 * (1 - k);
      }
      const blur = Math.min(8, Math.abs(z) / 120);
      const isKey = i === 0 && (mode !== "drift" || highlightFall);
      return (
        <div
          key={i}
          style={{
            position: "absolute",
            left: x,
            top: y,
            transform: `translateZ(${z}px) rotate(${r}deg)`,
            opacity,
            filter: blur > 0.4 ? `blur(${blur}px)` : undefined,
            display: "flex",
            alignItems: "center",
            gap: 10,
            width: 290,
            height: 64,
            padding: "0 16px",
            borderRadius: 16,
            background: isKey ? "rgba(255,255,255,.95)" : "rgba(255,255,255,.72)",
            border: `1px solid ${isKey ? L.borderStrong : "rgba(255,255,255,.9)"}`,
            boxShadow: "0 14px 34px rgba(40,40,90,.12)",
            fontFamily: SANS,
          }}
        >
          <Glyph size={20} color={L.ink} strokeWidth={1.8} />
          <span style={{ fontSize: 18, fontWeight: 500, color: L.ink, whiteSpace: "nowrap", overflow: "hidden", textOverflow: "ellipsis" }}>{label}</span>
        </div>
      );
    })}
  </div>
);

/* ============================== 1 · HOOK ============================== */

export function Hook({ t }: SceneProps) {
  return (
    <>
      <Mesh t={t} palette="mint" />
      <Swarm t={t} mode="drift" />
      <div style={{ position: "absolute", inset: 0, background: "radial-gradient(40% 35% at 50% 50%, rgba(238,248,243,.85), transparent 75%)" }} />
      <Statement text="Hundreds of small requests." t={t} x={260} y={460} width={1400} size={104} align="center" />
      <Sfx at={2} src="swarm" volume={0.35} />
    </>
  );
}

/* ============================== 2 · PROBLEM ============================== */

export function Problem({ t, beats }: SceneProps) {
  const [s1, s2] = beats;
  const sources = [
    { icon: Mail, label: "Email", at: s1 + 8 },
    { icon: MessageCircle, label: "Chat", at: s1 + 34 },
    { icon: Users, label: "Meetings", at: s1 + 58 },
  ];
  return (
    <>
      <Mesh t={t + 126} palette="lavender" />
      <div style={{ position: "absolute", inset: 0, opacity: 0.85 }}>
        <Swarm t={t + 126} mode="fall" fallAt={s2 + 6} highlightFall />
      </div>
      <div style={{ position: "absolute", inset: 0, background: "linear-gradient(90deg, rgba(241,238,248,.95) 0%, rgba(241,238,248,.7) 40%, transparent 70%)" }} />
      {sources.map((source, index) => (
        <React.Fragment key={source.label}>
          <TrailPill t={t} at={source.at} x={120} y={300 + index * 96} icon={source.icon} label={source.label} />
          <Sfx at={source.at} src="whoosh" volume={0.25} />
        </React.Fragment>
      ))}
      {t > s2 - 4 ? <Statement text="Some slip through the cracks." t={t - s2 + 4} x={120} y={640} width={760} size={72} /> : null}
      <Sfx at={s2 + 20} src="whoosh" volume={0.4} />
    </>
  );
}

/* ============================== 3 · REVEAL ============================== */

export function Reveal({ t, beats }: SceneProps) {
  const [s1, s2] = beats;
  const zoom = v(t, s2 - 6, 26);
  return (
    <>
      <Mesh t={t} palette="sky" />
      <div style={{ position: "absolute", inset: 0, opacity: 1 - zoom, transform: `scale(${1 + zoom * 0.4})`, transformOrigin: "345px 282px", filter: zoom > 0.05 ? `blur(${zoom * 10}px)` : undefined }}>
        <Swarm t={t + 316} mode="order" orderAt={s1 - 8} />
      </div>
      <div style={{ position: "absolute", left: 0, right: 0, top: 110, textAlign: "center", fontFamily: SERIF, fontSize: 84, color: L.ink, ...settle(t, s1 + 10, 16, 16), opacity: Number(settle(t, s1 + 10, 16, 16).opacity) * (1 - zoom) }}>
        Company OS
      </div>
      <Sfx at={s1} src="swarm" volume={0.3} />
      <Glass strong style={{ left: 560, top: 250, width: 800, padding: "34px 40px", ...settle(t, s2, 16, 30) }}>
        <div style={{ fontSize: 15, fontWeight: 600, letterSpacing: "0.08em", color: L.tertiary }}>TASK #482</div>
        <div style={{ marginTop: 8, fontSize: 44, fontWeight: 600, letterSpacing: "-0.035em" }}>Pay Northwind invoice</div>
        <div style={{ marginTop: 26, display: "flex", gap: 14 }}>
          <div style={{ display: "flex", alignItems: "center", gap: 12, padding: "12px 18px", borderRadius: 16, background: "rgba(255,255,255,.8)", border: `1px solid ${L.border}`, ...settle(t, s2 + 14, 12, 14) }}>
            <Person initials="LK" size={40} />
            <div><div style={{ fontSize: 13, color: L.tertiary, fontWeight: 600, letterSpacing: "0.06em" }}>OWNER</div><div style={{ fontSize: 20, fontWeight: 500 }}>Lena K.</div></div>
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: 12, padding: "12px 18px", borderRadius: 16, background: "rgba(255,255,255,.8)", border: `1px solid ${L.border}`, ...settle(t, s2 + 30, 12, 14) }}>
            <UserCheck size={24} color={L.ink} strokeWidth={1.8} />
            <div><div style={{ fontSize: 13, color: L.tertiary, fontWeight: 600, letterSpacing: "0.06em" }}>NEXT STEP</div><div style={{ fontSize: 20, fontWeight: 500 }}>Approve payment</div></div>
          </div>
        </div>
      </Glass>
      <Sfx at={s2 + 14} src="pop" volume={0.45} />
      <Sfx at={s2 + 30} src="pop" volume={0.45} />
    </>
  );
}

/* ============================== 4 · AGENTS ============================== */

const LEDGER = [
  ["INV-2291", "Northwind Supply", "$4,200", "PO-2291"],
  ["INV-2288", "Riverline", "$1,180", "PO-2270"],
  ["INV-2285", "Atlas Print", "$640", "PO-2264"],
  ["INV-2279", "Harbor Freight Co.", "$2,950", "PO-2251"],
];

export function Agents({ t }: SceneProps) {
  const rowY = (i: number) => 404 + i * 66;
  const agentPath = [
    { f: 10, x: 1500, y: 860 },
    { f: 34, x: 1370, y: rowY(0) + 20 },
    { f: 58, x: 1370, y: rowY(1) + 20 },
    { f: 82, x: 1370, y: rowY(2) + 20 },
    { f: 106, x: 1370, y: rowY(3) + 20 },
  ];
  const at = (path: typeof agentPath) => {
    const i = Math.max(0, path.findIndex((p) => p.f > t) - 1);
    const a = path[Math.min(i, path.length - 1)];
    const b = path[Math.min(i + 1, path.length - 1)];
    const k = v(t, a.f, Math.max(1, b.f - a.f));
    return t >= path[path.length - 1].f ? path[path.length - 1] : { x: a.x + (b.x - a.x) * k, y: a.y + (b.y - a.y) * k };
  };
  const agent = at(agentPath);
  const checked = (i: number) => t >= agentPath[i + 1].f + 4;
  const tools = [
    { icon: Mail, label: "Email", z: 0 },
    { icon: Calendar, label: "Calendar", z: -200 },
    { icon: FolderOpen, label: "Files", z: -60 },
    { icon: FileSpreadsheet, label: "Sheets", z: -320 },
    { icon: MessageCircle, label: "Chat", z: -120 },
    { icon: Inbox, label: "CRM", z: -260 },
  ];
  return (
    <>
      <Mesh t={t} palette="mint" />
      <Statement text="Agents inside the tools you already use." t={t} x={120} y={330} width={640} size={70} />
      <div style={{ position: "absolute", left: 840, top: 250, width: 980, height: 500, perspective: 1800 }}>
        <div style={{ position: "absolute", inset: 0, transform: `rotateY(${-14 + v(t, 0, 50) * 6}deg) rotateX(6deg)`, transformStyle: "preserve-3d" }}>
          <Glass strong style={{ inset: 0, overflow: "hidden" }}>
            <div style={{ height: 52, display: "flex", alignItems: "center", gap: 10, padding: "0 22px", borderBottom: `1px solid ${L.border}` }}>
              <FileSpreadsheet size={18} color={L.ink} strokeWidth={1.8} />
              <span style={{ fontSize: 17, fontWeight: 600 }}>Invoices · October</span>
              <span style={{ marginLeft: "auto", fontSize: 14, color: L.secondary }}>Sheets</span>
            </div>
            <div style={{ display: "grid", gridTemplateColumns: "140px 1fr 120px 130px 60px", padding: "12px 22px 6px", fontSize: 13, fontWeight: 600, letterSpacing: "0.06em", color: L.tertiary }}>
              <span>INVOICE</span><span>VENDOR</span><span>AMOUNT</span><span>PO</span><span />
            </div>
            {LEDGER.map((row, i) => (
              <div key={row[0]} style={{ display: "grid", gridTemplateColumns: "140px 1fr 120px 130px 60px", alignItems: "center", height: 66, padding: "0 22px", borderTop: `1px solid ${L.border}`, background: t >= agentPath[i + 1].f - 8 && t < agentPath[i + 1].f + 16 ? "rgba(79,124,240,.09)" : "transparent", fontSize: 18 }}>
                <span>{row[0]}</span><span>{row[1]}</span><span>{row[2]}</span><span>{row[3]}</span>
                <span>{checked(i) ? <Check size={20} color={L.ink} strokeWidth={2.2} /> : null}</span>
              </div>
            ))}
          </Glass>
        </div>
      </div>
      <NamedCursor x={agent.x} y={agent.y} name="Finance agent" color={AGENT} bot show={v(t, 6, 6)} />
      <NamedCursor x={1600 + Math.sin(t / 25) * 14} y={300 + Math.cos(t / 30) * 10} name="Lena K." color={LENA} show={v(t, 20, 8)} />
      {agentPath.slice(1).map((p) => <Sfx key={p.f} at={p.f + 4} src="click" volume={0.35} />)}
      <div style={{ position: "absolute", left: 0, right: 0, top: 820, perspective: 1000, display: "flex", justifyContent: "center", gap: 18 }}>
        {tools.map((tool, i) => (
          <div key={tool.label} style={{ transform: `translateZ(${tool.z}px) translateY(${Math.sin((t + i * 20) / 30) * 6}px)`, filter: `blur(${Math.abs(tool.z) / 90}px)`, ...settle(t, 30 + i * 5, 14, 20) }}>
            <div style={{ display: "flex", alignItems: "center", gap: 10, padding: "12px 20px", borderRadius: 999, background: "rgba(255,255,255,.75)", border: "1px solid rgba(255,255,255,.9)", boxShadow: "0 12px 30px rgba(40,40,90,.1)", fontFamily: SANS, fontSize: 19, fontWeight: 500, color: L.ink }}>
              <tool.icon size={20} color={L.ink} strokeWidth={1.8} /> {tool.label}
            </div>
          </div>
        ))}
      </div>
    </>
  );
}

/* ============================== 5 · CONTROL ============================== */

export function Control({ t }: SceneProps) {
  const clickAt = 92;
  const k = v(t, 40, 44);
  const cursor = { x: 1500 - (1500 - 975) * k, y: 900 - (900 - 548) * k };
  const approved = t >= clickAt + 2;
  return (
    <>
      <Mesh t={t} palette="rose" />
      <Statement text="People approve what matters." t={t} x={120} y={380} width={620} size={76} />
      <Glass strong style={{ left: 860, top: 260, width: 860, padding: "34px 40px", ...settle(t, 4, 18, 30) }}>
        <div style={{ display: "flex", alignItems: "center", gap: 12 }}>
          <div style={{ width: 40, height: 40, borderRadius: 12, display: "grid", placeItems: "center", background: "rgba(255,255,255,.9)", border: `1px solid ${L.border}` }}><Bot size={20} color={L.ink} strokeWidth={1.8} /></div>
          <span style={{ fontSize: 19, fontWeight: 600 }}>Finance agent</span>
          <span style={{ fontSize: 18, color: L.secondary }}>is asking to</span>
        </div>
        <div style={{ marginTop: 18, fontSize: 46, fontWeight: 600, letterSpacing: "-0.035em" }}>Pay $4,200 to Northwind</div>
        <div style={{ marginTop: 12, fontSize: 19, color: L.secondary }}>Invoice matches PO-2291 · due October 30</div>
        <div style={{ marginTop: 20, display: "inline-flex", alignItems: "center", gap: 10, padding: "10px 16px", borderRadius: 12, background: "rgba(255,255,255,.8)", border: `1px solid ${L.border}`, fontSize: 18 }}>
          <Lock size={18} color={L.ink} strokeWidth={1.8} /> Payments over $1,000 need a person
        </div>
        <div style={{ marginTop: 26, height: 56, display: "flex", alignItems: "center", gap: 12 }}>
          {approved ? (
            <div style={{ display: "flex", alignItems: "center", gap: 12, ...settle(t, clickAt + 2, 10, 10) }}>
              <Person initials="LK" size={40} />
              <span style={{ fontSize: 22, fontWeight: 600 }}>Approved by Lena K.</span>
              <Status color={L.ok}>Receipt issued</Status>
            </div>
          ) : (
            <>
              <div style={{ height: 56, padding: "0 28px", borderRadius: 14, background: L.ink, color: "#fff", display: "flex", alignItems: "center", gap: 10, fontSize: 20, fontWeight: 600, transform: `scale(${t >= clickAt - 2 ? 0.95 : 1})` }}>
                <ShieldCheck size={20} color="#fff" strokeWidth={1.8} /> Approve
              </div>
              <div style={{ height: 56, padding: "0 24px", borderRadius: 14, border: `1px solid ${L.borderStrong}`, background: "rgba(255,255,255,.8)", display: "flex", alignItems: "center", fontSize: 20, fontWeight: 600 }}>Decline</div>
            </>
          )}
        </div>
      </Glass>
      <NamedCursor x={cursor.x} y={cursor.y} name="Lena K." color={LENA} show={v(t, 36, 8)} pressed={t >= clickAt - 2 && t < clickAt + 3} />
      <Sfx at={clickAt} src="click" volume={0.5} />
      <Sfx at={clickAt + 3} src="chime" volume={0.45} />
    </>
  );
}

/* ============================== 6 · RECORD ============================== */

export function Record({ t }: SceneProps) {
  const pills = [
    { icon: Mail, label: "Invoice received", detail: "09:12 · invoice.pdf" },
    { icon: Bot, label: "Matched to PO-2291", detail: "why: amounts agree" },
    { icon: UserCheck, label: "Approved by Lena K.", detail: "14:14 · approval" },
    { icon: Receipt, label: "Receipt issued", detail: "14:15 · sha256 9c1e…" },
  ];
  return (
    <>
      <Mesh t={t} palette="pearl" />
      <Statement text="Every step, with its reason." t={t} x={120} y={380} width={620} size={76} />
      <div style={{ position: "absolute", left: 950, top: 250, width: 2, height: 440, background: "rgba(17,16,13,.12)" }} />
      {pills.map((pill, i) => (
        <React.Fragment key={pill.label}>
          <TrailPill t={t} at={10 + i * 16} x={990} y={250 + i * 112} icon={pill.icon} label={pill.label} detail={pill.detail} />
          <div style={{ position: "absolute", left: 943, top: 278 + i * 112, width: 16, height: 16, borderRadius: "50%", background: L.ink, opacity: v(t, 22 + i * 16, 6) }} />
          <Sfx at={10 + i * 16} src="whoosh" volume={0.2} />
        </React.Fragment>
      ))}
      <div style={{ position: "absolute", left: 990, top: 720, display: "flex", gap: 10, ...settle(t, 84, 12, 14) }}>
        <Status color={L.ok}>Evidence attached</Status>
        <span style={{ display: "inline-flex", alignItems: "center", gap: 8, padding: "5px 12px", borderRadius: 999, border: `1px solid ${L.border}`, background: "rgba(255,255,255,.7)", fontFamily: SANS, fontSize: 14, color: L.ink }}><Paperclip size={14} color={L.secondary} />3 files</span>
      </div>
    </>
  );
}

/* ============================== 7 · ASK ============================== */

export function Ask({ t, beats }: SceneProps) {
  const [, s2] = beats;
  const question = "What's holding up the October payroll?";
  const sendAt = 12 + Math.ceil(question.length / 1.8) + 2;
  return (
    <>
      <Mesh t={t} palette="sky" />
      <div style={{ position: "absolute", left: 0, right: 0, top: 170, textAlign: "center", fontFamily: SERIF, fontSize: 80, color: L.ink, ...settle(t, 0, 14, 16) }}>How can I help?</div>
      <Glass strong style={{ left: 460, top: 330, width: 1000, padding: "24px 26px", ...settle(t, 4, 16, 24) }}>
        <div style={{ display: "flex", alignItems: "center", gap: 14, minHeight: 44 }}>
          <Sparkles size={22} color={L.ink} strokeWidth={1.8} />
          <span style={{ fontSize: 26, color: t < 12 ? L.tertiary : L.ink }}>{t < 12 ? "Ask anything about your company…" : typedText(question, t, 12, 1.8)}</span>
          <div style={{ marginLeft: "auto", width: 44, height: 44, borderRadius: 12, display: "grid", placeItems: "center", background: L.ink, transform: `scale(${t >= sendAt && t < sendAt + 4 ? 0.9 : 1})` }}><Send size={18} color="#fff" strokeWidth={2} /></div>
        </div>
      </Glass>
      <Sfx at={sendAt} src="click" volume={0.45} />
      <Glass strong style={{ left: 460, top: 470, width: 1000, padding: "26px 30px", ...settle(t, s2 - 10, 16, 24) }}>
        <div style={{ fontSize: 28, lineHeight: 1.4 }}>{typedText("Omar still needs to confirm two new hires. Everything else is ready.", t, s2 - 6, 2.6)}</div>
        <div style={{ marginTop: 18, display: "flex", gap: 10 }}>
          {[[CircleDot, "Task #476"], [FileText, "payroll-oct.xlsx"], [MessageCircle, "Message from Omar D."]].map(([Icon, label], i) => (
            <div key={label as string} style={{ display: "inline-flex", alignItems: "center", gap: 8, padding: "9px 14px", borderRadius: 12, background: "rgba(255,255,255,.85)", border: `1px solid ${L.border}`, fontSize: 17, ...settle(t, s2 + 24 + i * 6, 10, 10) }}>
              {React.createElement(Icon as typeof Mail, { size: 16, color: L.secondary, strokeWidth: 1.8 })}
              {label as string}
            </div>
          ))}
        </div>
      </Glass>
      <Sfx at={s2 + 24} src="pop" volume={0.35} />
    </>
  );
}

/* ============================== 8 · CLOSE ============================== */

export function Close({ t, beats }: SceneProps) {
  const [, s2] = beats;
  const icons = [Inbox, CircleDot, Bot, ShieldCheck, Receipt, Sparkles];
  return (
    <>
      <Mesh t={t} palette="pearl" />
      <div style={{ position: "absolute", left: 0, right: 0, top: 330, textAlign: "center" }}>
        <div style={{ display: "inline-flex", alignItems: "center", gap: 26, ...settle(t, 6, 20, 26) }}>
          <div style={{ width: 72, height: 72, borderRadius: 20, background: L.ink, transform: "rotate(-8deg)" }} />
          <span style={{ fontFamily: SERIF, fontSize: 176, lineHeight: 1, color: L.ink }}>Company OS</span>
        </div>
        <div style={{ marginTop: 28, fontFamily: SANS, fontSize: 34, color: L.secondary, ...settle(t, s2, 16, 14) }}>
          Your company's work, in one place, with <span style={{ fontFamily: SERIF, fontStyle: "italic", fontSize: 40, color: L.ink }}>people in charge.</span>
        </div>
      </div>
      <div style={{ position: "absolute", left: 0, right: 0, top: 690, display: "flex", justifyContent: "center", gap: 18 }}>
        {icons.map((Icon, i) => (
          <Glass key={i} strong style={{ position: "relative", width: 72, height: 72, display: "grid", placeItems: "center", borderRadius: 20, ...settle(t, s2 + 30 + i * 4, 12, 16) }}>
            <Icon size={28} color={L.ink} strokeWidth={1.7} />
          </Glass>
        ))}
      </div>
      <Sfx at={8} src="chime" volume={0.4} />
    </>
  );
}
