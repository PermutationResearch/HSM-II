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
  StickyNote,
  UserRound,
} from "lucide-react";
import { ZoomCamera } from "../keynote/kit";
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
  Status,
  Step,
  e,
  lift,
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

/* ============================== 1 · WHAT IT IS ============================== */

export function V3Intro({ t, fps, beats }: V3SceneProps) {
  const [, s2, s3] = beats;
  const settle = e(t, s3, 40);
  const cards = [
    { key: "task", x: 1010, y: 250, r: -7, at: 14 },
    { key: "approval", x: 1150, y: 380, r: 2, at: 26 },
    { key: "record", x: 1060, y: 520, r: 7, at: 38 },
  ];
  const stacked = [
    { x: 1070, y: 250 },
    { x: 1070, y: 440 },
    { x: 1070, y: 630 },
  ];
  const words = [
    { icon: Inbox, text: "Requests come in", at: s2 + 4 },
    { icon: CircleDot, text: "Tasks get done", at: s2 + 36 },
    { icon: Check, text: "Decisions get made", at: s2 + 70 },
  ];
  return (
    <>
      <div style={{ position: "absolute", left: 1010, top: 196, width: 700, height: 690, borderRadius: 28, border: `1px solid ${L.borderStrong}`, background: "rgba(255,255,255,.55)", opacity: settle, transform: `scale(${0.96 + settle * 0.04})` }}>
        <Row gap={10} style={{ padding: "18px 24px", borderBottom: `1px solid ${L.border}` }}>
          <div style={{ width: 14, height: 14, borderRadius: 4, background: L.ink, transform: "rotate(-8deg)" }} />
          <Title size={17}>Company OS</Title>
          <Muted size={14} style={{ marginLeft: "auto" }}>Acme Studio</Muted>
        </Row>
      </div>
      {cards.map((card, index) => {
        const float = Math.sin((t + index * 30) / 38) * 6 * (1 - settle);
        const x = card.x + (stacked[index].x - card.x) * settle;
        const y = card.y + (stacked[index].y - card.y) * settle + 20 * settle;
        return (
          <Card key={card.key} style={{ left: x, top: y + float, width: 580, height: 170, padding: "22px 26px", transform: `rotate(${card.r * (1 - settle)}deg)`, ...lift(t, fps, card.at, 40) }}>
            {card.key === "task" ? (
              <>
                <Label>Task</Label>
                <Title style={{ marginTop: 8 }}>Pay Northwind invoice</Title>
                <Row style={{ marginTop: 16 }}><Person initials="LK" size={32} /><Muted>Lena K.</Muted><div style={{ marginLeft: "auto" }}><Status color={L.wait}>In progress</Status></div></Row>
              </>
            ) : null}
            {card.key === "approval" ? (
              <>
                <Label>Approval</Label>
                <Title style={{ marginTop: 8 }}>Pay $4,200 to Northwind Supply</Title>
                <Row style={{ marginTop: 16 }}><Button primary>Approve</Button><Button>Decline</Button></Row>
              </>
            ) : null}
            {card.key === "record" ? (
              <>
                <Label>Record</Label>
                {["Invoice received", "Matched to purchase order", "Approved by Lena K."].map((line) => (
                  <Row key={line} gap={10} style={{ marginTop: 10 }}><Glyph icon={Check} size={16} color={L.secondary} /><Muted size={17} style={{ color: L.text }}>{line}</Muted></Row>
                ))}
              </>
            ) : null}
          </Card>
        );
      })}
      <div style={{ position: "absolute", left: 140, top: 700, display: "flex", flexDirection: "column", gap: 14 }}>
        {words.map((word) => (
          <Row key={word.text} gap={14} style={lift(t, fps, word.at, 14)}>
            <IconTile icon={word.icon} size={40} />
            <span style={{ fontFamily: SANS, fontSize: 22, color: L.text }}>{word.text}</span>
          </Row>
        ))}
      </div>
    </>
  );
}

/* ============================== 2 · THE PROBLEM ============================== */

export function V3Problem({ t, fps, beats }: V3SceneProps) {
  const [, s2, s3] = beats;
  const scatter = e(t, s2, 160);
  const dim = e(t, s3, 20);
  const bits = [
    { at: s2, x: 1000, y: 230, dx: -30, dy: -40, r: -5, node: <EmailBit /> },
    { at: s2 + 40, x: 1420, y: 300, dx: 60, dy: -30, r: 4, node: <ChatBit text="did anyone pay Northwind?" /> },
    { at: s2 + 58, x: 1380, y: 400, dx: 70, dy: 10, r: 3, node: <ChatBit text="I think Lena has it?" /> },
    { at: s2 + 80, x: 1030, y: 520, dx: -50, dy: 30, r: -3, node: <Chip icon={FileSpreadsheet} style={{ fontSize: 18, padding: "12px 16px", background: L.surface }}>payments_v3_FINAL.xlsx</Chip> },
    { at: s2 + 118, x: 1470, y: 600, dx: 60, dy: 50, r: 6, node: <NoteBit /> },
    { at: s2 + 130, x: 1130, y: 680, dx: -20, dy: 60, r: -2, node: <Chip icon={UserRound} style={{ fontSize: 18, padding: "12px 16px", background: L.surface }}>“It's all in my head”</Chip> },
  ];
  return (
    <>
      {bits.map((bit, index) => {
        const drift = Math.sin((t + index * 25) / 45) * 5;
        return (
          <div key={index} style={{ position: "absolute", left: bit.x + bit.dx * scatter, top: bit.y + bit.dy * scatter + drift, transform: `rotate(${bit.r * (1 + scatter)}deg)`, opacity: 1 - dim * 0.65, ...{ filter: dim > 0.05 ? `blur(${dim * 2}px)` : undefined } }}>
            <div style={lift(t, fps, bit.at, 26)}>{bit.node}</div>
          </div>
        );
      })}
      <Card style={{ left: 1090, top: 420, width: 560, padding: "22px 26px", zIndex: 5, ...lift(t, fps, s3, 30) }}>
        <Row gap={12}>
          <Person initials="OD" size={36} />
          <Title size={22}>Where are we on the Northwind invoice?</Title>
        </Row>
        <Row gap={8} style={{ marginTop: 18, marginLeft: 48 }}>
          {[0, 1, 2].map((dot) => (
            <span key={dot} style={{ width: 9, height: 9, borderRadius: "50%", background: L.tertiary, opacity: 0.3 + 0.7 * Math.abs(Math.sin((t - dot * 6) / 9)) }} />
          ))}
          <Muted size={15} style={{ marginLeft: 8 }}>No one is sure.</Muted>
        </Row>
      </Card>
    </>
  );
}

const EmailBit: React.FC = () => (
  <div style={{ width: 360, padding: "16px 18px", borderRadius: 16, background: L.surface, border: `1px solid ${L.border}`, boxShadow: "0 12px 30px rgba(17,16,13,.08)" }}>
    <Row gap={10}><Glyph icon={Mail} size={18} /><span style={{ fontFamily: SANS, fontSize: 17, fontWeight: 600, color: L.ink }}>Northwind Supply</span></Row>
    <div style={{ marginTop: 6, fontFamily: SANS, fontSize: 16, color: L.secondary }}>Invoice #2291 attached · due Oct 30</div>
  </div>
);

const ChatBit: React.FC<{ text: string }> = ({ text }) => (
  <div style={{ display: "flex", alignItems: "center", gap: 10, padding: "12px 16px", borderRadius: "16px 16px 16px 4px", background: L.surface, border: `1px solid ${L.border}`, boxShadow: "0 12px 30px rgba(17,16,13,.08)", fontFamily: SANS, fontSize: 18, color: L.text, whiteSpace: "nowrap" }}>
    <Glyph icon={MessageCircle} size={17} color={L.secondary} /> {text}
  </div>
);

const NoteBit: React.FC = () => (
  <div style={{ width: 290, padding: "16px 18px", background: "#fbf8ef", border: `1px solid ${L.border}`, boxShadow: "0 12px 30px rgba(17,16,13,.08)", fontFamily: SANS, fontSize: 18, color: L.text }}>
    <Glyph icon={StickyNote} size={16} color={L.secondary} />
    <div style={{ marginTop: 6 }}>remember: pay Northwind!!</div>
  </div>
);

/* ============================== 3 · TASKS ============================== */

export function V3Tasks({ t, fps, beats }: V3SceneProps) {
  const [, s2, s3] = beats;
  const arrow = e(t, 34, 20);
  const noteStrike = e(t, s3 + 26, 24);
  const fields = [
    { label: "Goal", value: "Pay Northwind on time", at: s2 + 6 },
    { label: "Owner", value: "Lena K. · Finance lead", at: s2 + 34, person: "LK" },
  ];
  return (
    <>
      <div style={{ position: "absolute", left: 980, top: 240, ...lift(t, fps, 8, 24) }}>
        <EmailBit />
      </div>
      <svg width="1920" height="1080" style={{ position: "absolute", inset: 0, pointerEvents: "none" }}>
        <path d="M1160 330 C 1160 380, 1200 400, 1260 400" fill="none" stroke={L.ink} strokeWidth="2" pathLength={1} strokeDasharray="1" strokeDashoffset={1 - arrow} />
        <path d="M1250 392 L1262 400 L1250 408" fill="none" stroke={L.ink} strokeWidth="2" opacity={e(t, 50, 6)} />
      </svg>
      <Card focus={e(t, s2, 12)} style={{ left: 1280, top: 330, width: 500, padding: "26px 28px", ...lift(t, fps, 48, 30) }}>
        <Row gap={10}>
          <Label>Task #482</Label>
          <div style={{ marginLeft: "auto" }}><Status color={L.wait}>In progress</Status></div>
        </Row>
        <Title size={28} style={{ marginTop: 10 }}>Pay Northwind invoice</Title>
        <div style={{ marginTop: 18, borderTop: `1px solid ${L.border}` }}>
          {fields.map((field) => (
            <Row key={field.label} gap={14} style={{ height: 64, borderBottom: `1px solid ${L.border}` }}>
              <Label style={{ width: 70 }}>{field.label}</Label>
              <Row gap={10} style={lift(t, fps, field.at, 12)}>
                {field.person ? <Person initials={field.person} size={30} /> : null}
                <span style={{ fontFamily: SANS, fontSize: 19, color: L.text }}>{field.value}</span>
              </Row>
            </Row>
          ))}
        </div>
        <Row gap={8} style={{ marginTop: 16, ...lift(t, fps, s2 + 60, 10) }}>
          <Chip icon={FileText}>invoice-2291.pdf</Chip>
          <Chip icon={Mail}>Original email</Chip>
        </Row>
      </Card>
      <div style={{ position: "absolute", left: 990, top: 660, ...lift(t, fps, s3, 20), opacity: Number(lift(t, fps, s3, 20).opacity) * (1 - e(t, s3 + 70, 20)) }}>
        <div style={{ position: "relative" }}>
          <NoteBit />
          <div style={{ position: "absolute", left: 16, top: 56, height: 2, width: 235 * noteStrike, background: L.ink }} />
        </div>
      </div>
    </>
  );
}

/* ============================== 4 · AGENTS ============================== */

export function V3Agents({ t, fps, beats }: V3SceneProps) {
  const [, s2, s3] = beats;
  const team = [
    { name: "Lena K.", role: "Finance lead", person: "LK" },
    { name: "Omar D.", role: "Operations", person: "OD" },
    { name: "Finance agent", role: "AI agent", bot: true },
    { name: "Ops agent", role: "AI agent", bot: true },
  ];
  const steps = [
    { text: "Read the email from Northwind", at: s2 + 36 },
    { text: "Found purchase order PO-2291", at: s2 + 78 },
    { text: "Checked that the invoice matches", at: s2 + 118 },
  ];
  const tools = [
    { icon: Mail, name: "Email" },
    { icon: Calendar, name: "Calendar" },
    { icon: FolderOpen, name: "Files" },
    { icon: FileSpreadsheet, name: "Sheets" },
  ];
  return (
    <>
      <div style={{ position: "absolute", left: 990, top: 196, width: 800, display: "grid", gridTemplateColumns: "repeat(4, 1fr)", gap: 14 }}>
        {team.map((member, index) => (
          <Card key={member.name} focus={member.bot ? e(t, s2, 12) : 0} style={{ position: "relative", padding: "18px 16px", textAlign: "center", ...lift(t, fps, 12 + index * 8, 24) }}>
            <div style={{ display: "flex", justifyContent: "center" }}>
              {member.bot ? <IconTile icon={Bot} size={48} /> : <Person initials={member.person!} size={48} />}
            </div>
            <div style={{ marginTop: 12, fontFamily: SANS, fontSize: 17, fontWeight: 600, color: L.ink }}>{member.name}</div>
            <div style={{ marginTop: 2, fontFamily: SANS, fontSize: 14, color: L.secondary }}>{member.role}</div>
          </Card>
        ))}
      </div>
      <Card focus={e(t, s2, 12) - e(t, s3, 12)} style={{ left: 990, top: 408, width: 800, padding: "22px 26px", ...lift(t, fps, s2 - 4, 24) }}>
        <Row gap={10}>
          <Glyph icon={Bot} size={18} />
          <Title size={18}>Finance agent</Title>
          <Muted size={15}>working on task #482</Muted>
        </Row>
        {steps.map((step, index) => (
          <Row key={step.text} gap={14} style={{ height: 54, borderTop: index ? `1px solid ${L.border}` : "none", marginTop: index ? 0 : 10 }}>
            <Step t={t} start={step.at - 18} done={step.at + 14} />
            <span style={{ fontFamily: SANS, fontSize: 19, color: t >= step.at - 18 ? L.text : L.tertiary }}>{step.text}</span>
          </Row>
        ))}
      </Card>
      <div style={{ position: "absolute", left: 990, top: 700, width: 800 }}>
        <Label style={lift(t, fps, s3, 10)}>Connected tools</Label>
        <div style={{ marginTop: 12, display: "grid", gridTemplateColumns: "repeat(4, 1fr)", gap: 14 }}>
          {tools.map((tool, index) => (
            <Card key={tool.name} style={{ position: "relative", padding: "14px 16px", display: "flex", alignItems: "center", gap: 12, ...lift(t, fps, s3 + 8 + index * 10, 18) }}>
              <IconTile icon={tool.icon} size={38} />
              <span style={{ fontFamily: SANS, fontSize: 17, fontWeight: 500, color: L.ink }}>{tool.name}</span>
              <span style={{ marginLeft: "auto" }}><span style={{ display: "inline-block", width: 8, height: 8, borderRadius: "50%", background: L.ok }} /></span>
            </Card>
          ))}
        </div>
      </div>
    </>
  );
}

/* ============================== 5 · CONTROL ============================== */

export function V3Control({ t, fps, dur, beats }: V3SceneProps) {
  const [, s2, s3] = beats;
  const clickAt = s3 + 40;
  const approved = e(t, clickAt + 4, 10);
  const target = { x: 1118, y: 585 };
  const cursorK = e(t, s3 + 4, 30);
  const track = [
    { f: 0, x: 960, y: 540, s: 1 },
    { f: s3, x: 960, y: 540, s: 1 },
    { f: s3 + 24, x: 1390, y: 560, s: 1.14 },
    { f: dur, x: 1390, y: 560, s: 1.16 },
  ];
  return (
    <ZoomCamera t={t} track={track}>
      <Card focus={1 - approved * 0.5} style={{ left: 1030, top: 250, width: 720, padding: "28px 32px", ...lift(t, fps, 12, 30) }}>
        <Row gap={10}>
          <IconTile icon={Bot} size={36} />
          <Title size={17}>Finance agent</Title>
          <Muted size={16}>is asking to</Muted>
        </Row>
        <div style={{ marginTop: 16, fontFamily: SANS, fontSize: 34, fontWeight: 600, letterSpacing: "-0.03em", color: L.ink }}>Pay $4,200 to Northwind Supply</div>
        <div style={{ marginTop: 16, display: "flex", flexDirection: "column", gap: 8 }}>
          <Muted size={17}>Invoice #2291 · matches purchase order PO-2291</Muted>
          <Muted size={17}>Due October 30</Muted>
        </div>
        <Row gap={10} style={{ marginTop: 20, padding: "12px 16px", borderRadius: 12, background: L.paper, border: `1px solid ${L.border}`, ...lift(t, fps, s2, 12) }}>
          <Glyph icon={Lock} size={17} />
          <span style={{ fontFamily: SANS, fontSize: 17, color: L.text }}>Payments over $1,000 wait for a person.</span>
        </Row>
        <Row gap={12} style={{ marginTop: 22, height: 50 }}>
          {approved < 0.5 ? (
            <>
              <Button primary pressed={t >= clickAt && t < clickAt + 6 ? 1 : 0}>Approve</Button>
              <Button>Decline</Button>
              <div style={{ marginLeft: "auto" }}><Status color={L.wait}>Waiting for Lena K.</Status></div>
            </>
          ) : (
            <Row gap={12} style={{ opacity: approved }}>
              <Person initials="LK" size={34} />
              <span style={{ fontFamily: SANS, fontSize: 19, fontWeight: 600, color: L.ink }}>Approved by Lena K.</span>
              <Status color={L.ok}>Payment scheduled</Status>
            </Row>
          )}
        </Row>
      </Card>
      <Row gap={10} style={{ position: "absolute", left: 1030, top: 800, ...lift(t, fps, s2 + 30, 14) }}>
        <Muted size={16}>Also waits for a person:</Muted>
        <Chip icon={Lock}>Paying a supplier</Chip>
        <Chip icon={Lock}>Making a promise</Chip>
        <Chip icon={Lock}>Sending on your behalf</Chip>
      </Row>
      <Pointer t={t} x={1700 + (target.x - 1700) * cursorK} y={880 + (target.y - 880) * cursorK} show={e(t, s3, 8)} clickAt={clickAt} />
    </ZoomCamera>
  );
}
