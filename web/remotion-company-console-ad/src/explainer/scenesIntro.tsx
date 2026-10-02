import React from "react";
import {
  Activity,
  Bot,
  Calendar,
  Cpu,
  Database,
  FileText,
  GitBranch,
  History,
  ListChecks,
  Lock,
  Mail,
  MessagesSquare,
  Monitor,
  Paperclip,
  Play,
  Receipt,
  Search,
  Send,
  ShieldCheck,
  Target,
  Terminal,
  UserRound,
} from "lucide-react";
import { C } from "./theme";
import {
  Avatar,
  Beam,
  Camera,
  Caret,
  Chip,
  Copy,
  Heading,
  Icon,
  Kicker,
  Mono,
  Packet,
  Panel,
  Pill,
  Row,
  Stage,
  StepState,
  Title,
  WindowBar,
  clamp01,
  ease,
  pop,
  rise,
  ticker,
  typed,
  window01,
  type SceneProps,
} from "./primitives";

/* ============================== 01 · HOOK ============================== */

export function HookScene({ t, fps, dur, beats }: SceneProps) {
  const [, s2, s3] = beats;
  const question = "Why is task #482 blocked, and what should happen next?";
  const reply = "#482 is waiting on an approval for the $4,200 Northwind payment. Next: Lena approves it, or the task is reassigned.";
  const replyStart = s2 + 58;
  const copyFade = 1 - ease(t, s3 - 16, 16);
  const cardAt = s3 + 4;
  const ownerAt = s3 + 40;
  const historyAt = s3 + 78;
  const evidenceAt = s3 + 118;
  const track = [
    { f: 0, x: 960, y: 540, s: 1 },
    { f: s2, x: 990, y: 540, s: 1.025 },
    { f: s3, x: 930, y: 560, s: 1.03 },
    { f: dur, x: 930, y: 560, s: 1.045 },
  ];
  const checks = [
    { icon: Search, text: "Found task #482 · Pay Northwind invoice" },
    { icon: History, text: "Read 14 events on the task" },
    { icon: ShieldCheck, text: "Checked approvals · 1 waiting" },
  ];
  return (
    <Camera t={t} track={track}>
      <div style={{ position: "absolute", left: 148, top: 196, width: 800, ...rise(t, fps, 0) }}>
        <Title size={80}>{"A question is only\nthe beginning."}</Title>
        <Copy size={26} style={{ marginTop: 26, maxWidth: 650, opacity: copyFade }}>
          The chat is the doorway. The task, its owner, and its evidence carry the work forward.
        </Copy>
      </div>

      <Panel t={t} x={1000} y={176} w={790} h={700} active={window01(t, s2, s3 + 10, 12) * 0.8} accent={C.sky} style={rise(t, fps, 6)}>
        <WindowBar
          label="AgentChat"
          right={<Chip label="Acme Studio · company bound" color={C.mint} size={13} icon={Lock} />}
        />
        <div style={{ padding: "26px 30px", display: "flex", flexDirection: "column", gap: 20 }}>
          <div style={{ alignSelf: "flex-end", maxWidth: 560, padding: "16px 20px", borderRadius: "20px 20px 6px 20px", background: "rgba(143,182,242,.13)", border: "1px solid rgba(143,182,242,.28)", color: C.paper, fontSize: 23, lineHeight: 1.38, minHeight: 64, ...rise(t, fps, 8) }}>
            {typed(question, t, 12, 1.4)}
            <Caret t={t} visible={t < 12 + question.length / 1.4 + 6} color={C.sky} />
          </div>

          <div style={{ display: "flex", gap: 14, opacity: ease(t, s2 - 4, 10) }}>
            <div style={{ width: 38, height: 38, borderRadius: 12, background: `${C.mint}1f`, border: `1px solid ${C.mint}70`, display: "grid", placeItems: "center" }}>
              <Icon icon={Bot} size={20} color={C.mint} />
            </div>
            <div style={{ flex: 1 }}>
              <Kicker color={C.mint} size={13}>Company OS agent</Kicker>
              <div style={{ marginTop: 12, display: "flex", flexDirection: "column", gap: 10 }}>
                {checks.map((item, index) => {
                  const start = s2 + index * 16;
                  return (
                    <Row key={item.text} gap={11} style={{ ...rise(t, fps, start, 10), color: C.muted, fontSize: 18 }}>
                      <StepState t={t} start={start} doneAt={start + 14} size={19} />
                      <Icon icon={item.icon} size={17} color={C.dim} />
                      {item.text}
                    </Row>
                  );
                })}
              </div>
              <div style={{ marginTop: 18, padding: "16px 20px", borderRadius: "6px 20px 20px 20px", background: "rgba(255,255,255,.035)", border: `1px solid ${C.line}`, color: C.paper, fontSize: 21, lineHeight: 1.45, minHeight: 90, opacity: ease(t, replyStart - 4, 8) }}>
                {typed(reply, t, replyStart, 2.3)}
                <Caret t={t} visible={t > replyStart && t < replyStart + reply.length / 2.3 + 6} />
              </div>
            </div>
          </div>
        </div>
        <div style={{ position: "absolute", left: 30, right: 30, bottom: 24, height: 56, borderRadius: 14, border: `1px solid ${C.line}`, background: "rgba(0,0,0,.25)", display: "flex", alignItems: "center", padding: "0 18px", color: C.dim, fontSize: 18 }}>
          Ask about any task, owner, or decision…
          <div style={{ marginLeft: "auto" }}><Icon icon={Send} size={19} color={C.dim} /></div>
        </div>
      </Panel>

      <Stage>
        <Beam t={t} a={{ x: 1060, y: 640 }} b={{ x: 872, y: 690 }} bend={-40} start={cardAt + 6} color={C.mint} />
      </Stage>

      <Panel t={t} x={148} y={505} w={720} h={322} active={ease(t, cardAt, 14) * 0.9} accent={C.mint} style={rise(t, fps, cardAt)}>
        <div style={{ padding: "24px 28px" }}>
          <Row gap={14}>
            <Mono size={18} color={C.mint}>#482</Mono>
            <div style={{ color: C.paper, fontSize: 27, fontWeight: 600, letterSpacing: "-0.02em" }}>Pay Northwind invoice</div>
            <div style={{ marginLeft: "auto" }}><Pill status="waiting" /></div>
          </Row>
          <div style={{ marginTop: 20, display: "flex", flexDirection: "column" }}>
            <TaskRow t={t} fps={fps} at={ownerAt} icon={UserRound} label="Owner">
              <Avatar name="LK" color={C.blue} size={34} />
              <span style={{ color: C.paper, fontSize: 20 }}>Lena K.</span>
              <span style={{ color: C.dim, fontSize: 18 }}>Finance lead</span>
            </TaskRow>
            <TaskRow t={t} fps={fps} at={historyAt} icon={History} label="History">
              <span style={{ color: C.paper, fontSize: 20, fontVariantNumeric: "tabular-nums" }}>{ticker(t, 0, 14, historyAt, 26)} events</span>
              <div style={{ display: "flex", gap: 6, marginLeft: 6 }}>
                {Array.from({ length: 14 }, (_, index) => (
                  <div key={index} style={{ width: 8, height: 8, borderRadius: "50%", background: t > historyAt + index * 1.8 ? C.sky : C.line }} />
                ))}
              </div>
            </TaskRow>
            <TaskRow t={t} fps={fps} at={evidenceAt} icon={Paperclip} label="Evidence" last>
              {["invoice-2291.pdf", "PO-2291", "approval request"].map((label, index) => (
                <div key={label} style={rise(t, fps, evidenceAt + index * 7, 10)}>
                  <Chip label={label} color={index === 2 ? C.amber : C.lavender} size={14} icon={index === 2 ? ShieldCheck : FileText} />
                </div>
              ))}
            </TaskRow>
          </div>
        </div>
      </Panel>
    </Camera>
  );
}

const TaskRow: React.FC<{
  t: number;
  fps: number;
  at: number;
  icon: typeof UserRound;
  label: string;
  last?: boolean;
  children: React.ReactNode;
}> = ({ t, fps, at, icon, label, last, children }) => {
  const lit = ease(t, at, 10);
  return (
    <div
      style={{
        height: 76,
        display: "grid",
        gridTemplateColumns: "150px 1fr",
        alignItems: "center",
        borderTop: `1px solid ${C.line}`,
        borderBottom: last ? "none" : undefined,
        opacity: 0.35 + lit * 0.65,
      }}
    >
      <Row gap={10}>
        <Icon icon={icon} size={19} color={lit > 0.5 ? C.mint : C.dim} />
        <Kicker size={13} color={lit > 0.5 ? C.mint : C.dim}>{label}</Kicker>
      </Row>
      <Row gap={10} style={rise(t, fps, at, 10)}>{children}</Row>
    </div>
  );
};

/* ============================== 02 · VALUE ============================== */

const HUB = { x: 960, y: 572, r: 150 };

export function ValueScene({ t, fps, dur, beats }: SceneProps) {
  const [, s2, s3, s4] = beats;
  const track = [
    { f: 0, x: 960, y: 548, s: 1 },
    { f: s2, x: 950, y: 548, s: 1.02 },
    { f: s4, x: 960, y: 548, s: 1.03 },
    { f: dur, x: 960, y: 548, s: 1.04 },
  ];
  const cards = {
    people: { x: 150, y: 250, color: C.blue, at: 8 },
    agents: { x: 1310, y: 250, color: C.lavender, at: 18 },
    tasks: { x: 150, y: 660, color: C.mint, at: s2 },
    evidence: { x: 1310, y: 660, color: C.amber, at: s3 },
  };
  const cw = 460;
  const ch = 230;
  const chatGone = ease(t, s4, 40);
  const evidence = [
    { icon: Play, label: "Run 7f3a", sub: "attempt 2" },
    { icon: Activity, label: "Events", sub: "14 recorded" },
    { icon: FileText, label: "Artifact", sub: "reconciliation.xlsx" },
    { icon: Receipt, label: "Receipt", sub: "approval requested" },
  ];
  return (
    <Camera t={t} track={track}>
      <Heading t={t} fps={fps} title="Work stays with the context." size={54} y={112} />
      <Stage>
        <circle cx={HUB.x} cy={HUB.y} r={HUB.r + 70} fill="none" stroke={`${C.blue}30`} strokeWidth="1.5" strokeDasharray="2 11" transform={`rotate(${t * 0.25} ${HUB.x} ${HUB.y})`} />
        <circle cx={HUB.x} cy={HUB.y} r={HUB.r + 30} fill="none" stroke={`${C.mint}40`} strokeWidth="1.5" />
        {[0, 1, 2].map((index) => {
          const angle = (t * 0.9 + index * 120) * (Math.PI / 180);
          return <circle key={index} cx={HUB.x + Math.cos(angle) * (HUB.r + 70)} cy={HUB.y + Math.sin(angle) * (HUB.r + 70)} r="4" fill={[C.blue, C.mint, C.amber][index]} />;
        })}
        <Beam t={t} a={{ x: 150 + cw, y: 365 }} b={{ x: HUB.x - 118, y: HUB.y - 92 }} bend={-30} start={cards.people.at + 10} color={C.blue} />
        <Beam t={t} a={{ x: 1310, y: 365 }} b={{ x: HUB.x + 118, y: HUB.y - 92 }} bend={30} start={cards.agents.at + 10} color={C.lavender} />
        <Beam t={t} a={{ x: 150 + cw, y: 775 }} b={{ x: HUB.x - 118, y: HUB.y + 92 }} bend={30} start={cards.tasks.at + 10} color={C.mint} />
        <Beam t={t} a={{ x: 1310, y: 775 }} b={{ x: HUB.x + 118, y: HUB.y + 92 }} bend={-30} start={cards.evidence.at + 10} color={C.amber} />
      </Stage>

      <div
        style={{
          position: "absolute",
          left: HUB.x - HUB.r,
          top: HUB.y - HUB.r,
          width: HUB.r * 2,
          height: HUB.r * 2,
          borderRadius: "50%",
          border: `1px solid ${C.mint}80`,
          background: `radial-gradient(circle at 35% 28%, ${C.mint}30, ${C.blue}12 40%, rgba(7,14,20,.94) 75%)`,
          boxShadow: `0 0 ${80 + Math.sin(t / 9) * 14}px ${C.mint}1c, inset 0 0 70px ${C.blue}14`,
          display: "grid",
          placeItems: "center",
          textAlign: "center",
          transform: `scale(${0.6 + 0.4 * pop(t, fps, 2)})`,
          opacity: ease(t, 0, 10),
        }}
      >
        <div>
          <Kicker color={C.mint}>Company</Kicker>
          <div style={{ marginTop: 4, color: C.paper, fontSize: 66, fontWeight: 650, letterSpacing: "-0.06em" }}>OS</div>
          <div style={{ marginTop: 2, color: C.muted, fontSize: 17 }}>durable work record</div>
        </div>
      </div>

      <div style={{ position: "absolute", left: HUB.x - 190, top: 312, width: 380, textAlign: "center", opacity: ease(t, 20, 12) * (1 - chatGone), transform: `translateY(${-chatGone * 30}px)` }}>
        <Chip label="AgentChat thread" icon={MessagesSquare} color={C.sky} size={15} />
      </div>
      <div style={{ position: "absolute", left: HUB.x - 230, top: HUB.y + HUB.r + 44, width: 460, textAlign: "center", ...rise(t, fps, s4 + 18, 12) }}>
        <Chip label="Chat closed · the work is still here" icon={ShieldCheck} color={C.mint} size={16} />
      </div>

      <HubCard t={t} fps={fps} x={cards.people.x} y={cards.people.y} w={cw} h={ch} color={cards.people.color} at={cards.people.at} icon={UserRound} label="People" sub="owners + reviewers" glow={window01(t, 0, s2, 14)}>
        {[
          { n: "LK", name: "Lena K.", role: "Owner · Finance", c: C.blue },
          { n: "OD", name: "Omar D.", role: "Reviewer · Ops", c: C.lavender },
          { n: "YOU", name: "You", role: "Operator", c: C.mint },
        ].map((person, index) => (
          <Row key={person.n} gap={12} style={rise(t, fps, cards.people.at + 8 + index * 6, 10)}>
            <Avatar name={person.n} color={person.c} size={30} />
            <span style={{ color: C.paper, fontSize: 18 }}>{person.name}</span>
            <span style={{ marginLeft: "auto", color: C.dim, fontSize: 15 }}>{person.role}</span>
          </Row>
        ))}
      </HubCard>

      <HubCard t={t} fps={fps} x={cards.agents.x} y={cards.agents.y} w={cw} h={ch} color={cards.agents.color} at={cards.agents.at} icon={Bot} label="Agents" sub="tools + execution" glow={window01(t, 0, s2, 14)}>
        {[
          { name: "Finance agent", tools: [[Mail, "email"], [Receipt, "ledger"]] },
          { name: "Ops agent", tools: [[Calendar, "calendar"], [ListChecks, "tasks"]] },
          { name: "Coding agent", tools: [[GitBranch, "repo"], [Terminal, "shell"]] },
        ].map((agent, index) => (
          <Row key={agent.name} gap={10} style={rise(t, fps, cards.agents.at + 8 + index * 6, 10)}>
            <Icon icon={Bot} size={18} color={C.lavender} />
            <span style={{ color: C.paper, fontSize: 18, width: 150 }}>{agent.name}</span>
            <Row gap={6} style={{ marginLeft: "auto" }}>
              {agent.tools.map(([icon, label]) => (
                <Chip key={label as string} label={label as string} icon={icon as typeof Mail} color={C.lavender} size={13} />
              ))}
            </Row>
          </Row>
        ))}
      </HubCard>

      <HubCard t={t} fps={fps} x={cards.tasks.x} y={cards.tasks.y} w={cw} h={ch} color={cards.tasks.color} at={cards.tasks.at} icon={Target} label="Tasks" sub="goal + ownership" glow={window01(t, s2, s3 + 10, 14)}>
        <Mono size={14} color={C.dim} style={rise(t, fps, cards.tasks.at + 6, 8)}>GOAL · Close Q3 books by Oct 10</Mono>
        {[
          { id: "#482", name: "Pay Northwind invoice", status: "waiting" as const },
          { id: "#479", name: "Renew insurance certificate", status: "running" as const },
          { id: "#471", name: "Q3 close checklist", status: "done" as const },
        ].map((task, index) => (
          <Row key={task.id} gap={10} style={rise(t, fps, cards.tasks.at + 12 + index * 6, 10)}>
            <Mono size={15} color={C.mint}>{task.id}</Mono>
            <span style={{ color: C.paper, fontSize: 17, whiteSpace: "nowrap" }}>{task.name}</span>
            <div style={{ marginLeft: "auto" }}>
              <Pill status={task.status} size={12} label={task.status === "waiting" ? "Waiting" : undefined} />
            </div>
          </Row>
        ))}
      </HubCard>

      <HubCard t={t} fps={fps} x={cards.evidence.x} y={cards.evidence.y} w={cw} h={ch} color={cards.evidence.color} at={cards.evidence.at} icon={Receipt} label="Evidence" sub="events + receipts" glow={window01(t, s3, s4 + 10, 14)}>
        {evidence.map((item, index) => (
          <Row key={item.label} gap={10} style={rise(t, fps, s3 + 6 + index * 26, 10)}>
            <Icon icon={item.icon} size={17} color={C.amber} />
            <span style={{ color: C.paper, fontSize: 17, width: 92 }}>{item.label}</span>
            <Mono size={14} color={C.muted}>{item.sub}</Mono>
          </Row>
        ))}
      </HubCard>

      <Stage>
        {[0, 1, 2, 3].map((index) => (
          <Packet
            key={index}
            t={t}
            a={{ x: 1310, y: 775 }}
            b={{ x: HUB.x + 118, y: HUB.y + 92 }}
            bend={-30}
            start={s3 + 12 + index * 26}
            length={26}
            color={C.amber}
            r={5}
          />
        ))}
      </Stage>
    </Camera>
  );
}

const HubCard: React.FC<{
  t: number;
  fps: number;
  x: number;
  y: number;
  w: number;
  h: number;
  color: string;
  at: number;
  icon: typeof Bot;
  label: string;
  sub: string;
  glow: number;
  children: React.ReactNode;
}> = ({ t, fps, x, y, w, h, color, at, icon, label, sub, glow, children }) => (
  <Panel t={t} x={x} y={y} w={w} h={h} active={glow * 0.85} accent={color} style={rise(t, fps, at)}>
    <div style={{ padding: "18px 22px" }}>
      <Row gap={10}>
        <div style={{ width: 9, height: 9, borderRadius: "50%", background: color, boxShadow: `0 0 14px ${color}` }} />
        <Kicker color={color}>{label}</Kicker>
        <span style={{ color: C.dim, fontSize: 16 }}>{sub}</span>
        <div style={{ marginLeft: "auto" }}><Icon icon={icon} size={18} color={`${color}`} /></div>
      </Row>
      <div style={{ marginTop: 16, display: "flex", flexDirection: "column", gap: 13 }}>{children}</div>
    </div>
  </Panel>
);

/* ============================== 03 · CODE MAP ============================== */

export function MapScene({ t, fps, dur, beats }: SceneProps) {
  const [, s2, s3, s4] = beats;
  const nodes = [
    { x: 230, icon: Monitor, label: "Operator", name: "Company Console", file: "web/company-console/", color: C.blue },
    { x: 595, icon: MessagesSquare, label: "Turn route", name: "AgentChat stream", file: "app/api/agent-chat-reply/stream/route.ts", color: C.lavender },
    { x: 960, icon: ShieldCheck, label: "Company API", name: "Rust worker", file: "src/company_os/http_worker.rs", color: C.mint },
    { x: 1325, icon: Cpu, label: "Agent runtime", name: "ExternalWorker", file: "src/company_os/coding_worker_runtime.rs", color: C.amber },
    { x: 1690, icon: Database, label: "System of record", name: "PostgreSQL", file: "companies · tasks · runs · events", color: C.rose },
  ];
  const Y = 500;
  const half = 80;
  const hops = [
    { start: s2 + 6, length: 44 },
    { start: s3 + 4, length: 34 },
    { start: s3 + 78, length: 38 },
    { start: s4 + 4, length: 36 },
  ];
  const arrived = (index: number) => (index === 0 ? ease(t, 10, 14) : ease(t, hops[index - 1].start + hops[index - 1].length - 4, 10));
  const gates = ["Identity + company scope", "Turn prepared", "Task admission", "Events + receipts"];
  const track = [
    { f: 0, x: 960, y: 540, s: 1 },
    { f: s3, x: 960, y: 540, s: 1.02 },
    { f: dur, x: 960, y: 540, s: 1.035 },
  ];
  return (
    <Camera t={t} track={track}>
      <Heading t={t} fps={fps} title="From chat to working system." sub="The route a request takes, from the operator to the durable ledger." size={54} y={112} />
      <Stage>
        {nodes.slice(0, -1).map((node, index) => {
          const a = { x: node.x + half + 6, y: Y };
          const b = { x: nodes[index + 1].x - half - 6, y: Y };
          return (
            <g key={node.label}>
              <line x1={a.x} y1={Y} x2={b.x} y2={Y} stroke={C.line} strokeWidth="2" />
              <Beam t={t} a={a} b={b} start={hops[index].start - 6} draw={hops[index].length} color={nodes[index + 1].color} speed={40} />
              <Packet t={t} a={a} b={b} start={hops[index].start} length={hops[index].length} color={C.paper} r={7} />
            </g>
          );
        })}
      </Stage>
      {nodes.map((node, index) => {
        const lit = arrived(index);
        return (
          <div key={node.label} style={{ position: "absolute", left: node.x - 180, top: Y - half, width: 360, textAlign: "center", ...rise(t, fps, 6 + index * 6) }}>
            <div
              style={{
                position: "relative",
                margin: "0 auto",
                width: half * 2,
                height: half * 2,
                borderRadius: 36,
                display: "grid",
                placeItems: "center",
                border: `1px solid ${node.color}${lit > 0.5 ? "c0" : "40"}`,
                background: `linear-gradient(150deg, ${node.color}${lit > 0.5 ? "2a" : "0c"}, rgba(10,15,19,.94) 70%)`,
                boxShadow: `0 0 ${50 * lit}px ${node.color}30, 0 24px 50px rgba(0,0,0,.35)`,
                transform: `scale(${1 + 0.05 * Math.sin(Math.PI * clamp01(lit))})`,
              }}
            >
              <Icon icon={node.icon} size={58} color={lit > 0.5 ? node.color : C.dim} stroke={1.5} />
              {index === 1 ? (
                <div style={{ position: "absolute", top: -14, right: -14, ...rise(t, fps, hops[0].start + hops[0].length - 2, 8) }}>
                  <div style={{ width: 38, height: 38, borderRadius: "50%", background: C.ink, border: `1px solid ${C.mint}`, display: "grid", placeItems: "center" }}>
                    <Icon icon={Lock} size={18} color={C.mint} />
                  </div>
                </div>
              ) : null}
            </div>
            <Kicker color={node.color} style={{ marginTop: 26 }}>{node.label}</Kicker>
            <div style={{ marginTop: 10, color: C.paper, fontSize: 27, fontWeight: 600, letterSpacing: "-0.03em" }}>{node.name}</div>
            <Mono size={14.5} style={{ marginTop: 10, padding: "0 12px", overflowWrap: "anywhere" }}>{node.file}</Mono>
          </div>
        );
      })}
      <div style={{ position: "absolute", left: 160, right: 160, top: 800, display: "flex", alignItems: "center", justifyContent: "center", gap: 18 }}>
        {gates.map((gate, index) => {
          const lit = arrived(index + 1);
          const color = nodes[index + 1].color;
          return (
            <React.Fragment key={gate}>
              <div style={{ ...rise(t, fps, 30 + index * 6, 10) }}>
                <Chip label={gate} color={lit > 0.5 ? color : C.dim} size={16} icon={lit > 0.5 ? ShieldCheck : undefined} style={{ opacity: 0.45 + lit * 0.55 }} />
              </div>
              {index < gates.length - 1 ? <div style={{ width: 36, height: 1, background: C.line }} /> : null}
            </React.Fragment>
          );
        })}
      </div>
    </Camera>
  );
}
