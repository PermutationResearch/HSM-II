import React from "react";
import { Bot, Brain, Calendar, Check, FileSpreadsheet, FileText, Mail, MessageCircle, Sparkles, UserCheck } from "lucide-react";
import { Card, Chip, Glyph, IconTile, Person, Pointer, Status, typedText } from "../v3/kit";
import { BEAT, D, DarkBg, Horizon, L, LightBg, Line, SANS, SERIF, TEXTURES, Texture, HorizonWord, blurIn, k } from "./kit";

type Shot = { t: number };

/* ---------------- Act one: texture montage ---------------- */

export const ACT_ONE_WORDS = ["Every", "company", "runs on", "work.", "Most", "of it", "gets", "lost."];

export const TextureCut: React.FC<Shot & { index: number }> = ({ t, index }) => {
  const spec = TEXTURES[index % TEXTURES.length];
  const lost = index === ACT_ONE_WORDS.length - 1;
  return (
    <>
      <Texture spec={spec} id={`cut${index}`} t={t} />
      <div style={{ position: "absolute", inset: 0, opacity: lost ? 1 - k(t, 16, 14) : 1, filter: lost && t > 16 ? `blur(${k(t, 16, 14) * 14}px)` : undefined }}>
        <HorizonWord text={ACT_ONE_WORDS[index]} t={t} color={spec.ink} />
      </div>
    </>
  );
};

export const TitleCard: React.FC<Shot> = ({ t }) => (
  <>
    <Horizon t={t} />
    <div style={{ position: "absolute", left: 0, right: 0, top: 440, textAlign: "center", fontFamily: SERIF, fontSize: 104, color: D.paper, ...blurIn(t, 14, 18, 10) }}>
      Company OS
    </div>
  </>
);

/* ---------------- Act two: the product ---------------- */

const INBOUND = [
  { icon: Mail, text: "Invoice #2291 · Northwind", from: [-400, 620], to: [330, 640] },
  { icon: MessageCircle, text: "“can someone check this?”", from: [2300, 560], to: [1270, 600] },
  { icon: Calendar, text: "Vendor call · Tuesday", from: [600, 1300], to: [620, 780] },
  { icon: FileSpreadsheet, text: "Q3_budget_FINAL.xlsx", from: [1500, 1300], to: [1180, 790] },
  { icon: FileText, text: "New customer request", from: [-500, 900], to: [150, 860] },
];

export const Everywhere: React.FC<Shot> = ({ t }) => (
  <>
    <LightBg t={t} />
    <Line text="Work comes in from everywhere." t={t} size={76} top={300} />
    {INBOUND.map((item, index) => {
      const v = k(t, 8 + index * 4, 22);
      const x = item.from[0] + (item.to[0] - item.from[0]) * v;
      const y = item.from[1] + (item.to[1] - item.from[1]) * v;
      return (
        <div key={item.text} style={{ position: "absolute", left: x, top: y, transform: `rotate(${(index % 2 ? 1 : -1) * 3}deg)` }}>
          <Chip icon={item.icon} style={{ fontSize: 22, padding: "14px 20px", background: L.surface, boxShadow: "0 14px 36px rgba(17,16,13,.1)" }}>{item.text}</Chip>
        </div>
      );
    })}
  </>
);

export const Problem: React.FC<Shot> = ({ t }) => (
  <>
    <LightBg t={t} />
    <Line text="But there's a problem" t={t} size={72} top={470} />
    <div style={{ position: "absolute", left: 1318, top: 520, display: "flex", gap: 10 }}>
      {[0, 1, 2].map((dot) => (
        <span key={dot} style={{ width: 11, height: 11, borderRadius: "50%", background: L.ink, opacity: t > 10 + dot * 5 ? 1 : 0 }} />
      ))}
    </div>
  </>
);

export const WhoOwns: React.FC<Shot> = ({ t }) => {
  const cursor = k(t, 18, 20);
  const wobble = t > 38 ? Math.sin((t - 38) / 2) * 3 * (1 - k(t, 38, 16)) : 0;
  return (
    <>
      <LightBg t={t} />
      <div style={{ position: "absolute", left: 0, right: 0, top: 440, display: "flex", justifyContent: "center", ...blurIn(t, 0, 10, 20) }}>
        <div style={{ padding: "26px 56px", borderRadius: 26, background: L.ink, color: D.paper, fontFamily: SANS, fontSize: 76, fontWeight: 500, letterSpacing: "-0.035em", transform: `rotate(${wobble}deg)` }}>
          Who owns this?
        </div>
      </div>
      <Pointer t={t} x={1500 - 330 * cursor} y={860 - 250 * cursor} show={k(t, 14, 6)} />
    </>
  );
};

export const Meet: React.FC<Shot> = ({ t }) => (
  <>
    <DarkBg t={t} />
    <div style={{ position: "absolute", left: 0, right: 0, top: 370, textAlign: "center", color: D.paper }}>
      <div style={{ fontFamily: SANS, fontSize: 52, fontWeight: 500, letterSpacing: "-0.03em", ...blurIn(t, 0, 8, 16) }}>Meet</div>
      <div style={{ display: "inline-flex", alignItems: "center", gap: 26, marginTop: 6, ...blurIn(t, 5, 12, 30) }}>
        <div style={{ width: 74, height: 74, borderRadius: 20, background: D.paper, transform: "rotate(-8deg)" }} />
        <span style={{ fontFamily: SERIF, fontSize: 176, lineHeight: 1 }}>Company OS</span>
      </div>
    </div>
  </>
);

const TASKS = [
  { id: "#482", name: "Pay Northwind invoice", owner: "", status: L.wait },
  { id: "#479", name: "Renew insurance certificate", owner: "OD", status: L.info },
  { id: "#476", name: "October payroll", owner: "SR", status: L.info },
  { id: "#471", name: "Q3 close checklist", owner: "LK", status: L.ok },
];

const Window: React.FC<{ children: React.ReactNode; title: string; style?: React.CSSProperties }> = ({ children, title, style }) => (
  <div style={{ position: "absolute", borderRadius: 18, background: L.surface, border: `1px solid ${L.border}`, boxShadow: "0 40px 90px rgba(17,16,13,.16)", overflow: "hidden", ...style }}>
    <div style={{ height: 46, display: "flex", alignItems: "center", gap: 8, padding: "0 18px", borderBottom: `1px solid ${L.border}`, background: L.paper }}>
      {[0, 1, 2].map((dot) => <span key={dot} style={{ width: 11, height: 11, borderRadius: "50%", background: L.borderStrong }} />)}
      <span style={{ marginLeft: 12, fontFamily: SANS, fontSize: 15, color: L.secondary }}>{title}</span>
    </div>
    {children}
  </div>
);

const TaskRows: React.FC<{ t: number; assignedAt?: number }> = ({ t, assignedAt = Infinity }) => (
  <div style={{ padding: "10px 22px" }}>
    {TASKS.map((task, index) => {
      const assigned = index === 0 && t >= assignedAt;
      const selected = index === 0 && t >= assignedAt - 6;
      return (
        <div key={task.id} style={{ display: "flex", alignItems: "center", gap: 14, height: 76, borderTop: index ? `1px solid ${L.border}` : "none", background: selected ? "rgba(17,16,13,.035)" : "transparent", margin: "0 -22px", padding: "0 22px" }}>
          <span style={{ fontFamily: SANS, fontSize: 16, color: L.tertiary, width: 46 }}>{task.id}</span>
          <span style={{ fontFamily: SANS, fontSize: 21, fontWeight: 500, color: L.ink }}>{task.name}</span>
          <div style={{ marginLeft: "auto", display: "flex", alignItems: "center", gap: 12 }}>
            {task.owner || assigned ? <Person initials={task.owner || "LK"} size={34} /> : <span style={{ fontFamily: SANS, fontSize: 15, color: L.tertiary, padding: "6px 12px", border: `1px dashed ${L.borderStrong}`, borderRadius: 999 }}>No owner</span>}
            <span style={{ width: 9, height: 9, borderRadius: "50%", background: assigned ? L.info : task.status }} />
          </div>
        </div>
      );
    })}
  </div>
);

export const BecomesTask: React.FC<Shot> = ({ t }) => {
  const settle = k(t, 0, 50);
  const clickAt = 58;
  const cursor = k(t, 26, 28);
  return (
    <>
      <LightBg t={t} />
      <div style={{ position: "absolute", left: 120, top: 400, width: 620, fontFamily: SANS, fontSize: 64, fontWeight: 500, letterSpacing: "-0.035em", lineHeight: 1.08, color: L.ink }}>
        {["Every request", "becomes a task."].map((line, index) => <div key={line} style={blurIn(t, index * 5, 10, 20)}>{line}</div>)}
      </div>
      <div style={{ position: "absolute", left: 800, top: 230, width: 1000, height: 480, perspective: 1800 }}>
        <div style={{ position: "absolute", inset: 0, transformStyle: "preserve-3d", transform: `rotateY(${-22 + settle * 10}deg) rotateX(${8 - settle * 3}deg) translateZ(${-120 + settle * 120}px)` }}>
          <Window title="Company OS · Tasks" style={{ inset: 0 }}>
            <TaskRows t={t} assignedAt={clickAt + 4} />
          </Window>
        </div>
      </div>
      <div style={{ position: "absolute", left: 1210, top: 740, ...blurIn(t, clickAt + 8, 10, 14) }}>
        <Status color={L.info}>Owner: Lena K. · In progress</Status>
      </div>
      <Pointer t={t} x={1600 - 460 * cursor} y={900 - 560 * cursor} show={k(t, 22, 6)} clickAt={clickAt} />
    </>
  );
};

export const Legwork: React.FC<Shot> = ({ t }) => {
  const steps = ["Read the email from Northwind", "Found purchase order PO-2291", "Checked the invoice matches"];
  return (
    <>
      <LightBg t={t} />
      <div style={{ position: "absolute", left: 0, right: 0, top: 170, textAlign: "center", fontFamily: SANS, fontSize: 60, fontWeight: 500, letterSpacing: "-0.035em", color: L.ink, ...blurIn(t, 0, 10, 16) }}>
        Agents do the legwork.
      </div>
      <Card style={{ left: 460, top: 330, width: 1000, padding: "30px 40px", transform: `scale(${1.02 + t * 0.0012})` }}>
        <div style={{ display: "flex", alignItems: "center", gap: 14 }}>
          <IconTile icon={Bot} size={50} />
          <span style={{ fontFamily: SANS, fontSize: 26, fontWeight: 600, color: L.ink }}>Finance agent</span>
          <span style={{ fontFamily: SANS, fontSize: 20, color: L.secondary }}>on task #482</span>
        </div>
        {steps.map((step, index) => {
          const on = t >= 8 + index * BEAT;
          return (
            <div key={step} style={{ display: "flex", alignItems: "center", gap: 18, height: 84, borderTop: `1px solid ${L.border}`, marginTop: index ? 0 : 18, opacity: on ? 1 : 0.35 }}>
              <span style={{ width: 34, height: 34, borderRadius: "50%", display: "grid", placeItems: "center", background: on ? L.ink : "transparent", border: `1.5px solid ${on ? L.ink : L.border}`, transform: `scale(${on ? 1 + 0.18 * Math.sin(Math.PI * k(t, 8 + index * BEAT, 8)) : 1})` }}>
                {on ? <Glyph icon={Check} size={20} color={D.paper} /> : null}
              </span>
              <span style={{ fontFamily: SANS, fontSize: 30, color: L.ink }}>{step}</span>
            </div>
          );
        })}
      </Card>
    </>
  );
};

export const Approve: React.FC<Shot> = ({ t }) => {
  const clickAt = 34;
  const cursor = k(t, 10, 22);
  const done = t >= clickAt + 3;
  const pulse = 0.5 + 0.5 * Math.sin(t / 5);
  return (
    <>
      <LightBg t={t} />
      <div style={{ position: "absolute", left: 0, right: 0, top: 250, textAlign: "center", fontFamily: SANS, fontSize: 60, fontWeight: 500, letterSpacing: "-0.035em", color: L.ink, ...blurIn(t, 0, 10, 16) }}>
        You make the call.
      </div>
      <div style={{ position: "absolute", left: 0, right: 0, top: 470, display: "flex", justifyContent: "center" }}>
        <div
          style={{
            display: "flex",
            alignItems: "center",
            gap: 18,
            padding: "30px 64px",
            borderRadius: 999,
            background: L.ink,
            color: D.paper,
            fontFamily: SANS,
            fontSize: 58,
            fontWeight: 500,
            letterSpacing: "-0.03em",
            boxShadow: `0 0 ${done ? 90 : 50 + pulse * 30}px rgba(111,214,168,${done ? 0.75 : 0.45})`,
            transform: `scale(${t >= clickAt && t < clickAt + 5 ? 0.95 : 1})`,
          }}
        >
          <Glyph icon={done ? Check : UserCheck} size={50} color={D.paper} />
          {done ? "Approved" : "Approve $4,200"}
        </div>
      </div>
      <div style={{ position: "absolute", left: 0, right: 0, top: 660, textAlign: "center", fontFamily: SANS, fontSize: 24, color: L.secondary, opacity: done ? k(t, clickAt + 4, 8) : k(t, 6, 8) }}>
        {done ? "Recorded with a receipt · Lena K." : "Payments over $1,000 wait for a person."}
      </div>
      <Pointer t={t} x={1480 - 380 * cursor} y={860 - 300 * cursor} show={k(t, 8, 6)} clickAt={clickAt} />
    </>
  );
};

export const WordRoll: React.FC<Shot> = ({ t }) => {
  const words = ["by task.", "by owner.", "by decision.", "by receipt."];
  const step = Math.min(words.length - 1, Math.floor(t / BEAT));
  const within = k(t - step * BEAT, 0, 7);
  return (
    <>
      <DarkBg t={t} glow={0.7} />
      <div style={{ position: "absolute", left: 0, right: 0, top: 440, display: "flex", justifyContent: "center", alignItems: "center", gap: 28, fontFamily: SANS, fontSize: 96, lineHeight: "120px", fontWeight: 500, letterSpacing: "-0.04em", color: D.paper }}>
        <span style={{ display: "inline-block", height: 120, ...blurIn(t, 0, 8, 12) }}>Tracked</span>
        <span style={{ position: "relative", display: "inline-block", width: 600, height: 120, overflow: "hidden" }}>
          {step > 0 ? (
            <span style={{ position: "absolute", left: 0, top: 0, transform: `translateY(${-within * 100}%)`, opacity: 1 - within, filter: `blur(${within * 8}px)` }}>{words[step - 1]}</span>
          ) : null}
          <span style={{ position: "absolute", left: 0, top: 0, transform: `translateY(${(1 - within) * 100}%)`, opacity: within, filter: within < 0.98 ? `blur(${(1 - within) * 8}px)` : undefined }}>{words[step]}</span>
        </span>
      </div>
    </>
  );
};

const GRID_TASKS = ["Pay Northwind invoice", "October payroll", "Renew insurance", "Onboard Riverline", "Q3 close checklist", "Customer refund #88", "Hire: ops lead", "Update price list", "Board deck draft", "Renew domain", "Vendor contract", "Sales follow-ups"];

export const Scale: React.FC<Shot> = ({ t }) => {
  const zoom = 2.3 - 1.45 * k(t, 6, 56);
  const cols = 7;
  const rows = 5;
  const cw = 330;
  const ch = 150;
  const gap = 24;
  const gridW = cols * cw + (cols - 1) * gap;
  const gridH = rows * ch + (rows - 1) * gap;
  return (
    <>
      <LightBg t={t} />
      <div style={{ position: "absolute", left: 960, top: 540, width: 0, height: 0, transform: `scale(${zoom})` }}>
        {Array.from({ length: cols * rows }, (_, index) => {
          const col = index % cols;
          const row = Math.floor(index / cols);
          const center = col === 3 && row === 2;
          const status = [L.ok, L.info, L.wait, L.ok, L.info][(index * 7) % 5];
          return (
            <div key={index} style={{ position: "absolute", left: -gridW / 2 + col * (cw + gap), top: -gridH / 2 + row * (ch + gap), width: cw, height: ch, borderRadius: 16, background: L.surface, border: `1px solid ${center ? L.borderStrong : L.border}`, boxShadow: "0 10px 26px rgba(17,16,13,.07)", padding: "18px 20px", opacity: center ? 1 : k(t, 10 + ((index * 5) % 13), 12) }}>
              <div style={{ fontFamily: SANS, fontSize: 13, color: L.tertiary }}>{`#${400 + ((index * 37) % 120)}`}</div>
              <div style={{ marginTop: 6, fontFamily: SANS, fontSize: 19, fontWeight: 600, color: L.ink, whiteSpace: "nowrap", overflow: "hidden", textOverflow: "ellipsis" }}>{GRID_TASKS[index % GRID_TASKS.length]}</div>
              <div style={{ marginTop: 16, display: "flex", alignItems: "center", gap: 10 }}>
                <Person initials={["LK", "OD", "SR", "AI"][index % 4]} size={28} />
                <span style={{ marginLeft: "auto", width: 9, height: 9, borderRadius: "50%", background: status }} />
              </div>
            </div>
          );
        })}
      </div>
      <div style={{ position: "absolute", left: 0, right: 0, top: 470, display: "flex", justifyContent: "center", ...blurIn(t, 50, 12, 16) }}>
        <div style={{ padding: "22px 44px", borderRadius: 22, background: "rgba(17,16,13,.92)", color: D.paper, fontFamily: SANS, fontSize: 64, fontWeight: 500, letterSpacing: "-0.035em" }}>
          Every team. Every task.
        </div>
      </div>
    </>
  );
};

export const Remembers: React.FC<Shot> = ({ t }) => {
  const fly = k(t, 18, 20);
  return (
    <>
      <LightBg t={t} />
      <div style={{ position: "absolute", left: 0, right: 0, top: 170, textAlign: "center", fontFamily: SANS, fontSize: 60, fontWeight: 500, letterSpacing: "-0.035em", color: L.ink, ...blurIn(t, 0, 10, 16) }}>
        It remembers.
      </div>
      <Card style={{ left: 510, top: 420, width: 900, padding: "30px 36px" }}>
        <div style={{ fontFamily: SANS, fontSize: 16, fontWeight: 600, letterSpacing: "0.08em", color: L.tertiary }}>TASK #519 · NEXT MONTH</div>
        <div style={{ marginTop: 10, fontFamily: SANS, fontSize: 38, fontWeight: 600, letterSpacing: "-0.03em", color: L.ink }}>Pay Northwind · November invoice</div>
        <div style={{ marginTop: 22, height: 50 }}>
          {fly >= 1 ? <Chip icon={Brain} style={{ fontSize: 21, padding: "10px 16px", background: L.surface, borderColor: L.borderStrong }}>Context: net-30 terms · learned from #482</Chip> : null}
        </div>
      </Card>
      {fly > 0 && fly < 1 ? (
        <div style={{ position: "absolute", left: 1500 - (1500 - 546) * fly, top: 300 + (560 - 300) * fly - Math.sin(Math.PI * fly) * 80 }}>
          <Chip icon={Brain} style={{ fontSize: 21, padding: "10px 16px", background: L.surface, borderColor: L.borderStrong, boxShadow: "0 14px 30px rgba(17,16,13,.14)" }}>Context: net-30 terms · learned from #482</Chip>
        </div>
      ) : null}
    </>
  );
};

export const JustAsk: React.FC<Shot> = ({ t }) => {
  const q = "What's holding up the October payroll?";
  const a = "Omar still needs to confirm two new hires.";
  return (
    <>
      <LightBg t={t} />
      <div style={{ position: "absolute", left: 0, right: 0, top: 170, textAlign: "center", fontFamily: SANS, fontSize: 60, fontWeight: 500, letterSpacing: "-0.035em", color: L.ink, ...blurIn(t, 0, 10, 16) }}>
        Just ask.
      </div>
      <div style={{ position: "absolute", left: 460, right: 460, top: 380, display: "flex", flexDirection: "column", gap: 26 }}>
        <div style={{ alignSelf: "flex-end", padding: "18px 26px", borderRadius: "22px 22px 6px 22px", background: L.ink, color: D.paper, fontFamily: SANS, fontSize: 30, minHeight: 36 }}>{typedText(q, t, 4, 2.4)}</div>
        <div style={{ display: "flex", gap: 16, opacity: k(t, 22, 6) }}>
          <IconTile icon={Sparkles} size={50} />
          <div>
            <div style={{ fontFamily: SANS, fontSize: 32, color: L.ink }}>{typedText(a, t, 24, 2.6)}</div>
            <div style={{ marginTop: 14, display: "flex", gap: 10, opacity: k(t, 42, 8) }}>
              <Chip icon={FileText}>payroll-oct.xlsx</Chip>
              <Chip icon={MessageCircle}>Message from Omar D.</Chip>
            </div>
          </div>
        </div>
      </div>
    </>
  );
};

export const Anytime: React.FC<Shot> = ({ t }) => (
  <>
    <DarkBg t={t} />
    {t < 30 ? (
      <div style={{ position: "absolute", left: 0, right: 0, top: 450, textAlign: "center", fontFamily: SANS, fontSize: 96, fontWeight: 500, letterSpacing: "-0.04em", color: D.paper, ...blurIn(t, 0, 8, 16) }}>
        Nothing gets lost.
      </div>
    ) : (
      <div style={{ position: "absolute", left: 0, right: 0, top: 450, textAlign: "center", fontFamily: SANS, fontSize: 96, fontWeight: 500, letterSpacing: "-0.04em", color: D.paper, ...blurIn(t - 30, 0, 8, 16) }}>
        Anytime.
      </div>
    )}
  </>
);

/* ---------------- Act three: rapid features ---------------- */

export const FEATURES = ["Tasks.", "Agents.", "Approvals.", "Memory.", "Receipts.", "Recovery."];

export const FeatureHit: React.FC<Shot & { index: number }> = ({ t, index }) => {
  const spec = TEXTURES[(index * 3 + 1) % TEXTURES.length];
  return (
    <>
      <div style={{ position: "absolute", inset: 0, transform: `scale(${1.08 + t * 0.003})`, filter: "blur(3px) saturate(.9)" }}>
        <Texture spec={spec} id={`feat${index}`} t={t} />
      </div>
      <div style={{ position: "absolute", inset: 0, background: "rgba(8,12,10,.58)" }} />
      <div style={{ position: "absolute", left: 0, right: 0, top: 440, textAlign: "center", fontFamily: SANS, fontSize: 124, fontWeight: 600, letterSpacing: "-0.045em", color: D.paper, ...blurIn(t, 0, 6, 22) }}>
        {FEATURES[index]}
      </div>
    </>
  );
};

export const EndCard: React.FC<Shot> = ({ t }) => (
  <>
    <Horizon t={t} strength={0.9} />
    <div style={{ position: "absolute", left: 0, right: 0, top: 360, textAlign: "center", color: D.paper }}>
      <div style={{ display: "inline-flex", alignItems: "center", gap: 26, ...blurIn(t, 4, 16, 20) }}>
        <div style={{ width: 70, height: 70, borderRadius: 19, background: D.paper, transform: "rotate(-8deg)" }} />
        <span style={{ fontFamily: SERIF, fontSize: 160, lineHeight: 1 }}>Company OS</span>
      </div>
      <div style={{ marginTop: 30, fontFamily: SANS, fontSize: 34, fontWeight: 400, letterSpacing: "-0.02em", ...blurIn(t, 22, 14, 14) }}>
        Your company's work, in one place. With people in charge.
      </div>
    </div>
  </>
);
