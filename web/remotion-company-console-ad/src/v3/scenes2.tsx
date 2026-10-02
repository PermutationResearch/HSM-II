import React from "react";
import { Bot, Brain, Check, CheckCheck, CircleDot, FileText, Inbox, Mail, MessageCircle, Paperclip, Plug, Receipt, ShieldCheck, Sparkles, UserCheck } from "lucide-react";
import {
  Button,
  Card,
  Chip,
  Glyph,
  IconTile,
  L,
  Label,
  Person,
  Pointer,
  SANS,
  SERIF,
  Status,
  e,
  lift,
  typedText,
  type V3SceneProps,
} from "./kit";

const Title: React.FC<{ children: React.ReactNode; size?: number; style?: React.CSSProperties }> = ({ children, size = 24, style }) => (
  <div style={{ fontFamily: SANS, fontSize: size, fontWeight: 600, letterSpacing: "-0.02em", color: L.ink, ...style }}>{children}</div>
);
const Muted: React.FC<{ children: React.ReactNode; size?: number; style?: React.CSSProperties }> = ({ children, size = 16, style }) => (
  <div style={{ fontFamily: SANS, fontSize: size, color: L.secondary, ...style }}>{children}</div>
);
const Row: React.FC<{ children: React.ReactNode; gap?: number; style?: React.CSSProperties }> = ({ children, gap = 12, style }) => (
  <div style={{ display: "flex", alignItems: "center", gap, ...style }}>{children}</div>
);

/* ============================== 6 · RECORD ============================== */

export function V3Record({ t, fps, beats }: V3SceneProps) {
  const [, s2, s3] = beats;
  const entries = [
    { time: "09:12", who: <IconTile icon={Mail} size={34} />, what: "Invoice received from Northwind Supply", why: "", attach: "invoice-2291.pdf" },
    { time: "09:13", who: <IconTile icon={Bot} size={34} />, what: "Finance agent matched it to PO-2291", why: "Why: amount and order number agree", attach: "" },
    { time: "09:13", who: <IconTile icon={Bot} size={34} />, what: "Approval requested from Lena K.", why: "Why: payments over $1,000 need a person", attach: "" },
    { time: "14:14", who: <Person initials="LK" size={34} />, what: "Lena K. approved the payment", why: "", attach: "approval receipt" },
    { time: "14:15", who: <IconTile icon={CheckCheck} size={34} />, what: "Payment scheduled · task closed", why: "", attach: "" },
  ];
  const tags = [
    { text: "When", x: 1046, at: s2 + 6 },
    { text: "Who", x: 1128, at: s2 + 30 },
    { text: "What, and why", x: 1196, at: s2 + 58 },
  ];
  return (
    <>
      {tags.map((tag) => (
        <div key={tag.text} style={{ position: "absolute", left: tag.x, top: 176, ...lift(t, fps, tag.at, 10) }}>
          <div style={{ fontFamily: SERIF, fontStyle: "italic", fontSize: 30, color: L.ink }}>{tag.text}</div>
          <div style={{ marginTop: 4, width: 1, height: 26, background: L.ink, marginLeft: 8 }} />
        </div>
      ))}
      <Card style={{ left: 1020, top: 250, width: 760, padding: "10px 26px", ...lift(t, fps, 8, 30) }}>
        {entries.map((entry, index) => (
          <div key={entry.what} style={{ display: "grid", gridTemplateColumns: "70px 50px 1fr", alignItems: "center", minHeight: 104, borderTop: index ? `1px solid ${L.border}` : "none", ...lift(t, fps, 14 + index * 9, 14) }}>
            <span style={{ fontFamily: SANS, fontSize: 16, color: L.tertiary, fontVariantNumeric: "tabular-nums" }}>{entry.time}</span>
            <div>{entry.who}</div>
            <div>
              <div style={{ fontFamily: SANS, fontSize: 19, color: L.ink, fontWeight: 500 }}>{entry.what}</div>
              {entry.why ? <Muted size={15} style={{ marginTop: 4 }}>{entry.why}</Muted> : null}
              {entry.attach ? (
                <div style={{ marginTop: 8, transform: `scale(${1 + 0.04 * Math.sin(Math.PI * e(t, s2 + 110, 16))})`, transformOrigin: "left center" }}>
                  <Chip icon={Paperclip}>{entry.attach}</Chip>
                </div>
              ) : null}
            </div>
          </div>
        ))}
      </Card>
      <div style={{ position: "absolute", left: 1020, top: 860, ...lift(t, fps, s3, 14) }}>
        <Status color={L.ok}>The whole story, in one place</Status>
      </div>
    </>
  );
}

/* ============================== 7 · MEMORY ============================== */

export function V3Memory({ t, fps, beats }: V3SceneProps) {
  const [, s2, s3] = beats;
  const fly = e(t, s2 + 60, 44);
  const from = { x: 1120, y: 360 };
  const to = { x: 1080, y: 700 };
  const cx = from.x + (to.x - from.x) * fly;
  const cy = from.y + (to.y - from.y) * fly - Math.sin(Math.PI * fly) * 90;
  const landed = fly >= 1;
  return (
    <>
      <Card style={{ left: 1020, top: 200, width: 760, padding: "24px 28px", ...lift(t, fps, 10, 30) }}>
        <Row gap={12}>
          <IconTile icon={Brain} size={40} />
          <div>
            <Label>Memory</Label>
            <Title size={24} style={{ marginTop: 4 }}>Northwind Supply pays on net-30 terms</Title>
          </div>
        </Row>
        <Muted size={16} style={{ marginTop: 12, marginLeft: 52 }}>Learned from task #482 · confirmed by Lena K.</Muted>
      </Card>
      <Card focus={e(t, s3, 12)} style={{ left: 1020, top: 520, width: 760, padding: "24px 28px", ...lift(t, fps, s2 + 20, 30) }}>
        <Row gap={10}>
          <Label>Task #519 · next month</Label>
          <div style={{ marginLeft: "auto" }}><Status color={L.info}>New</Status></div>
        </Row>
        <Title size={28} style={{ marginTop: 10 }}>Pay Northwind · November invoice</Title>
        <Row gap={10} style={{ marginTop: 16, minHeight: 40 }}>
          {landed ? <Chip icon={Brain} style={{ background: L.surface, borderColor: L.borderStrong }}>Context: net-30 terms</Chip> : null}
          {t > s3 + 8 ? <Chip icon={FileText} style={lift(t, fps, s3 + 8, 10)}>Last invoice #2291</Chip> : null}
          {t > s3 + 20 ? <Chip icon={UserCheck} style={lift(t, fps, s3 + 20, 10)}>Approver: Lena K.</Chip> : null}
        </Row>
        <Row gap={10} style={{ marginTop: 18, ...lift(t, fps, s3 + 34, 10) }}>
          <Glyph icon={Check} size={18} />
          <span style={{ fontFamily: SANS, fontSize: 18, color: L.text }}>Starts with what we already know.</span>
        </Row>
      </Card>
      {!landed && fly > 0 ? (
        <div style={{ position: "absolute", left: cx, top: cy, transform: `scale(${1 + Math.sin(Math.PI * fly) * 0.08})`, zIndex: 10 }}>
          <Chip icon={Brain} style={{ background: L.surface, borderColor: L.borderStrong, boxShadow: "0 12px 30px rgba(17,16,13,.14)" }}>Context: net-30 terms</Chip>
        </div>
      ) : null}
    </>
  );
}

/* ============================== 8 · ASK ============================== */

export function V3Ask({ t, fps, beats }: V3SceneProps) {
  const [, s2, s3] = beats;
  const question = "What's holding up the October payroll?";
  const answer = "Omar still needs to confirm two new hires. Everything else is ready.";
  const answerDone = s3 + 6 + answer.length / 2.4;
  return (
    <Card style={{ left: 1020, top: 230, width: 760, height: 560, padding: "0", overflow: "hidden", ...lift(t, fps, 4, 30) }}>
      <Row gap={10} style={{ padding: "18px 24px", borderBottom: `1px solid ${L.border}` }}>
        <Glyph icon={MessageCircle} size={18} />
        <Title size={17}>Ask Company OS</Title>
        <Muted size={14} style={{ marginLeft: "auto" }}>Acme Studio</Muted>
      </Row>
      <div style={{ padding: "26px 28px", display: "flex", flexDirection: "column", gap: 22 }}>
        <div style={{ alignSelf: "flex-end", maxWidth: 560, padding: "16px 20px", borderRadius: "18px 18px 4px 18px", background: L.ink, color: L.paper, fontFamily: SANS, fontSize: 22, minHeight: 30, opacity: e(t, s2 - 6, 6) }}>
          {typedText(question, t, s2, 1.3)}
        </div>
        <div style={{ display: "flex", gap: 14, opacity: e(t, s3 - 4, 8) }}>
          <IconTile icon={Sparkles} size={38} />
          <div style={{ flex: 1 }}>
            <div style={{ fontFamily: SANS, fontSize: 22, lineHeight: 1.45, color: L.ink }}>{typedText(answer, t, s3 + 6, 2.4)}</div>
            <Label style={{ marginTop: 20, opacity: e(t, answerDone, 8) }}>Evidence</Label>
            <Row gap={8} style={{ marginTop: 10, flexWrap: "wrap" }}>
              {[
                { icon: CircleDot, text: "Task #476 · October payroll" },
                { icon: FileText, text: "payroll-oct.xlsx" },
                { icon: MessageCircle, text: "Message from Omar D." },
              ].map((chip, index) => (
                <div key={chip.text} style={lift(t, fps, answerDone + 4 + index * 7, 10)}>
                  <Chip icon={chip.icon}>{chip.text}</Chip>
                </div>
              ))}
            </Row>
          </div>
        </div>
      </div>
      <Row gap={10} style={{ position: "absolute", left: 24, right: 24, bottom: 22, height: 52, padding: "0 18px", borderRadius: 14, border: `1px solid ${L.border}`, background: L.paper }}>
        <Muted size={17}>Ask anything about your company…</Muted>
      </Row>
    </Card>
  );
}

/* ============================== 9 · CONTINUITY ============================== */

export function V3Continuity({ t, fps, beats }: V3SceneProps) {
  const [, s2, s3] = beats;
  const events = [
    { at: 18, icon: UserCheck, text: "Omar D. moved to a new role" },
    { at: 58, icon: MessageCircle, text: "The chat thread ended" },
    { at: 100, icon: Bot, text: "Finance agent finished its part" },
  ];
  const handover = e(t, s3 + 16, 20);
  const clickAt = s3 + 86;
  const cursorK = e(t, s3 + 44, 34);
  const btn = { x: 1140, y: 606 };
  return (
    <>
      <div style={{ position: "absolute", left: 1020, top: 176, display: "flex", gap: 10 }}>
        {events.map((event) => (
          <div key={event.text} style={{ ...lift(t, fps, event.at, 14), opacity: Number(lift(t, fps, event.at, 14).opacity) * (1 - e(t, s2, 20) * 0.5) }}>
            <Chip icon={event.icon} style={{ background: L.surface }}>{event.text}</Chip>
          </div>
        ))}
      </div>
      <Card focus={e(t, s2, 14)} style={{ left: 1020, top: 250, width: 760, padding: "26px 30px", ...lift(t, fps, 6, 30) }}>
        <Row gap={10}>
          <Label>Task #476</Label>
          <div style={{ marginLeft: "auto" }}><Status color={L.wait}>Waiting on one step</Status></div>
        </Row>
        <Title size={30} style={{ marginTop: 10 }}>October payroll</Title>
        <Row gap={14} style={{ marginTop: 18, height: 52, borderTop: `1px solid ${L.border}`, borderBottom: `1px solid ${L.border}` }}>
          <Label style={{ width: 70 }}>Owner</Label>
          <div style={{ position: "relative", height: 40, flex: 1 }}>
            <Row gap={10} style={{ position: "absolute", inset: 0, opacity: 1 - handover }}>
              <Person initials="OD" size={32} faded={e(t, 18, 20)} />
              <span style={{ fontFamily: SANS, fontSize: 18, color: L.secondary, textDecoration: t > 30 ? "line-through" : "none" }}>Omar D.</span>
            </Row>
            <Row gap={10} style={{ position: "absolute", inset: 0, opacity: handover }}>
              <Person initials="SR" size={32} />
              <span style={{ fontFamily: SANS, fontSize: 18, color: L.ink, fontWeight: 500 }}>Sam R. picked it up</span>
            </Row>
          </div>
        </Row>
        <div style={{ marginTop: 18, ...lift(t, fps, s2, 14) }}>
          <Label>Where things stand</Label>
          {["Payroll file prepared and checked", "Waiting on: confirming two new hires", "Every step so far is recorded"].map((line, index) => (
            <Row key={line} gap={10} style={{ marginTop: 10, ...lift(t, fps, s2 + 8 + index * 8, 8) }}>
              <Glyph icon={index === 1 ? CircleDot : Check} size={17} />
              <span style={{ fontFamily: SANS, fontSize: 19, color: L.text }}>{line}</span>
            </Row>
          ))}
        </div>
        <Row gap={12} style={{ marginTop: 26, ...lift(t, fps, s3 + 30, 12) }}>
          <Button primary pressed={t >= clickAt && t < clickAt + 6 ? 1 : 0}>Confirm new hires</Button>
          <Button>Reassign</Button>
          {t > clickAt + 6 ? <div style={{ marginLeft: "auto", ...lift(t, fps, clickAt + 6, 10) }}><Status color={L.ok}>Next step started</Status></div> : null}
        </Row>
      </Card>
      <Pointer t={t} x={1640 + (btn.x - 1640) * cursorK} y={940 + (btn.y - 940) * cursorK} show={e(t, s3 + 40, 8)} clickAt={clickAt} />
    </>
  );
}

/* ============================== 10 · CLOSE ============================== */

export function V3Close({ t, fps, beats }: V3SceneProps) {
  const [, s2] = beats;
  const caps = [
    [Inbox, "Requests"], [CircleDot, "Tasks"], [Bot, "Agents"], [ShieldCheck, "Approvals"],
    [Receipt, "Record"], [Brain, "Memory"], [MessageCircle, "Ask"], [Plug, "Tools"],
  ] as const;
  return (
    <>
      <div style={{ position: "absolute", left: 0, right: 0, top: 300, textAlign: "center" }}>
        <div style={{ display: "inline-flex", alignItems: "center", gap: 26, ...lift(t, fps, 4, 30) }}>
          <div style={{ width: 70, height: 70, borderRadius: 18, background: L.ink, transform: "rotate(-8deg)" }} />
          <span style={{ fontFamily: SERIF, fontSize: 170, lineHeight: 1, letterSpacing: "-0.03em", color: L.ink }}>Company OS</span>
        </div>
        <div style={{ marginTop: 26, fontFamily: SANS, fontSize: 32, color: L.secondary, ...lift(t, fps, s2, 20) }}>
          Your company's work, in one place, with <span style={{ fontFamily: SERIF, fontStyle: "italic", fontSize: 38, color: L.ink }}>people in charge.</span>
        </div>
      </div>
      <div style={{ position: "absolute", left: 0, right: 0, top: 660, display: "flex", justifyContent: "center", gap: 30 }}>
        {caps.map(([glyph, label], index) => (
          <div key={label} style={{ display: "flex", flexDirection: "column", alignItems: "center", gap: 10, ...lift(t, fps, s2 + 30 + index * 4, 16) }}>
            <IconTile icon={glyph} size={56} />
            <span style={{ fontFamily: SANS, fontSize: 16, color: L.secondary }}>{label}</span>
          </div>
        ))}
      </div>
    </>
  );
}
