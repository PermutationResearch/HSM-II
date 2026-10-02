import React from "react";
import {
  Activity,
  Ban,
  Bot,
  Brain,
  Building2,
  CircleDot,
  Cpu,
  FileText,
  KeyRound,
  Layers,
  Lock,
  MessagesSquare,
  Play,
  Radio,
  Receipt,
  Route,
  ShieldAlert,
  ShieldCheck,
  Target,
} from "lucide-react";
import { C, MONO } from "./theme";
import {
  Avatar,
  Beam,
  Camera,
  Caret,
  Chip,
  Heading,
  Icon,
  Kicker,
  Mono,
  Panel,
  Pill,
  Row,
  Spinner,
  Stage,
  StepState,
  WindowBar,
  ease,
  rise,
  typed,
  window01,
  type SceneProps,
} from "./primitives";

/* ============================== 04 · CORE OBJECTS ============================== */

export function AbstractionsScene({ t, fps, dur, beats }: SceneProps) {
  const [, sCompany, sGoal, sTask, sEvidence, sMemory, sPolicy] = beats;
  const track = [
    { f: 0, x: 960, y: 548, s: 1 },
    { f: sGoal - 10, x: 960, y: 548, s: 1 },
    { f: sGoal + 14, x: 860, y: 520, s: 1.05 },
    { f: sTask + 16, x: 1100, y: 520, s: 1.04 },
    { f: sEvidence + 14, x: 1100, y: 600, s: 1.05 },
    { f: sMemory + 12, x: 820, y: 600, s: 1.05 },
    { f: sPolicy + 12, x: 860, y: 610, s: 1.05 },
    { f: dur - 50, x: 940, y: 580, s: 1.03 },
    { f: dur, x: 960, y: 560, s: 1 },
  ];
  const paused = ease(t, sPolicy + 36, 10);
  const goalCard = { x: 170, y: 300, w: 450, h: 170 };
  const taskCard = { x: 735, y: 300, w: 450, h: 170 };
  const runCard = { x: 1300, y: 300, w: 450, h: 170 };
  const evidence = [
    { x: 735, label: "Events", icon: Activity, color: C.sky, lines: ["task.claimed", "tool.requested", "approval.requested"] },
    { x: 1080, label: "Artifacts", icon: FileText, color: C.amber, lines: ["reconciliation.xlsx", "invoice-2291.pdf"] },
    { x: 1425, label: "Receipts", icon: Receipt, color: C.rose, lines: ["approval receipt", "sha256 · 9c1e…4a"] },
  ];
  return (
    <Camera t={t} track={track}>
      <Heading t={t} fps={fps} title="Everything has its place." size={50} y={112} opacity={1 - ease(t, sGoal - 6, 16)} />

      <div
        style={{
          position: "absolute",
          left: 120,
          top: 218,
          width: 1680,
          height: 690,
          borderRadius: 32,
          border: `1.5px dashed ${C.lavender}${ease(t, sCompany, 14) > 0.5 ? "70" : "20"}`,
          background: `${C.lavender}05`,
          opacity: ease(t, 6, 14),
        }}
      >
        <Row gap={10} style={{ position: "absolute", left: 28, top: -17, padding: "0 12px", background: C.ink, ...rise(t, fps, sCompany, 10) }}>
          <Icon icon={Building2} size={20} color={C.lavender} />
          <Kicker color={C.lavender}>Company · Acme Studio</Kicker>
          <span style={{ color: C.dim, fontSize: 16 }}>tenant boundary · everything inside is scoped</span>
        </Row>
      </div>

      <Stage>
        <Beam t={t} a={{ x: goalCard.x + goalCard.w, y: 385 }} b={{ x: taskCard.x, y: 385 }} start={sTask - 6} color={C.mint} />
        <Beam t={t} a={{ x: taskCard.x + taskCard.w, y: 385 }} b={{ x: runCard.x, y: 385 }} start={sTask + 24} color={C.sky} />
        <Beam t={t} a={{ x: 1525, y: 470 }} b={{ x: 1525, y: 548 }} start={sEvidence - 4} draw={12} color={C.amber} flow={false} />
        <Beam t={t} a={{ x: 897, y: 548 }} b={{ x: 1588, y: 548 }} start={sEvidence + 4} draw={18} color={C.amber} flow={false} />
        {evidence.map((item, index) => (
          <Beam key={item.label} t={t} a={{ x: item.x + 162, y: 548 }} b={{ x: item.x + 162, y: 580 }} start={sEvidence + 12 + index * 12} draw={10} color={item.color} flow={false} />
        ))}
        <Beam t={t} a={{ x: 620, y: 640 }} b={{ x: 820, y: 470 }} bend={-50} start={sMemory + 10} color={C.lavender} />
        <Beam
          t={t}
          a={{ x: 620, y: 790 }}
          b={{ x: 1750, y: 385 }}
          d="M620 790 C 680 790 680 850 740 850 H1760 Q1785 850 1785 820 V415 Q1785 385 1752 385"
          start={sPolicy + 8}
          draw={30}
          color={C.amber}
          dashed={false}
        />
      </Stage>

      <Panel t={t} {...goalCard} active={window01(t, sGoal, sTask + 8, 12)} accent={C.blue} style={rise(t, fps, sGoal)}>
        <ObjectHeader icon={Target} label="Goal" hint="what good looks like" color={C.blue} />
        <div style={{ padding: "0 24px" }}>
          <div style={{ color: C.paper, fontSize: 24, fontWeight: 600 }}>Close Q3 books by Oct 10</div>
          <div style={{ marginTop: 16, height: 8, borderRadius: 8, background: C.line }}>
            <div style={{ width: `${62 * ease(t, sGoal + 10, 30)}%`, height: "100%", borderRadius: 8, background: `linear-gradient(90deg, ${C.blue}, ${C.mint})` }} />
          </div>
          <Mono size={14} style={{ marginTop: 9 }}>5 of 8 tasks done</Mono>
        </div>
      </Panel>

      <Panel t={t} {...taskCard} active={window01(t, sTask, sEvidence, 12)} accent={C.mint} style={rise(t, fps, sTask)}>
        <ObjectHeader icon={CircleDot} label="Task" hint="the work" color={C.mint} />
        <div style={{ padding: "0 24px" }}>
          <Row gap={10}>
            <Mono size={17} color={C.mint}>#482</Mono>
            <span style={{ color: C.paper, fontSize: 23, fontWeight: 600 }}>Pay Northwind invoice</span>
          </Row>
          <Row gap={10} style={{ marginTop: 16 }}>
            <Avatar name="LK" color={C.blue} size={30} />
            <span style={{ color: C.muted, fontSize: 17 }}>Lena K. owns it</span>
          </Row>
        </div>
      </Panel>

      <Panel t={t} {...runCard} active={Math.max(window01(t, sTask + 26, sEvidence + 60, 12), paused)} accent={paused > 0.5 ? C.amber : C.sky} style={rise(t, fps, sTask + 26)}>
        <ObjectHeader icon={Play} label="Run" hint="one attempt" color={C.sky} />
        <div style={{ padding: "0 24px" }}>
          <Row gap={10}>
            <Mono size={17} color={C.sky}>run 7f3a</Mono>
            <span style={{ color: C.paper, fontSize: 23, fontWeight: 600 }}>attempt 2</span>
          </Row>
          <Row gap={10} style={{ marginTop: 16 }}>
            {paused > 0.5 ? <Pill status="paused" size={13} /> : (
              <>
                <Spinner t={t} size={18} />
                <span style={{ color: C.muted, fontSize: 17 }}>running · finance agent</span>
              </>
            )}
          </Row>
        </div>
      </Panel>

      {evidence.map((item, index) => {
        const at = sEvidence + 16 + index * 12;
        return (
          <Panel key={item.label} t={t} x={item.x} y={580} w={325} h={220} active={window01(t, at, sMemory, 12) * 0.7} accent={item.color} style={rise(t, fps, at)}>
            <ObjectHeader icon={item.icon} label={item.label} color={item.color} />
            <div style={{ padding: "0 22px", display: "flex", flexDirection: "column", gap: 10 }}>
              {item.lines.map((line, lineIndex) => (
                <Row key={line} gap={9} style={rise(t, fps, at + 8 + lineIndex * 8, 8)}>
                  <div style={{ width: 6, height: 6, borderRadius: "50%", background: item.color }} />
                  <Mono size={15} color={C.paper}>{line}</Mono>
                </Row>
              ))}
              {index === 2 ? (
                <div style={rise(t, fps, at + 26, 8)}>
                  <Chip label="authority attached" icon={ShieldCheck} color={C.mint} size={13} />
                </div>
              ) : null}
            </div>
          </Panel>
        );
      })}

      <Panel t={t} x={170} y={570} w={450} h={140} active={window01(t, sMemory, sPolicy + 4, 12)} accent={C.lavender} style={rise(t, fps, sMemory)}>
        <ObjectHeader icon={Brain} label="Memory" hint="restores context" color={C.lavender} />
        <div style={{ padding: "0 24px" }}>
          <div style={{ color: C.paper, fontSize: 20 }}>Northwind terms: net-30</div>
          <Mono size={14} style={{ marginTop: 6 }}>recalled from 3 earlier runs</Mono>
        </div>
      </Panel>

      <Panel t={t} x={170} y={728} w={450} h={150} active={ease(t, sPolicy, 12)} accent={C.amber} style={rise(t, fps, sPolicy)}>
        <ObjectHeader icon={ShieldAlert} label="Policy" hint="gates actions" color={C.amber} />
        <div style={{ padding: "0 24px" }}>
          <div style={{ color: C.paper, fontSize: 19 }}>Payments over $1,000 need a person</div>
          <Row gap={10} style={{ marginTop: 12, ...rise(t, fps, sPolicy + 30, 8) }}>
            <Avatar name="LK" color={C.blue} size={28} />
            <div style={{ padding: "6px 14px", borderRadius: 9, background: C.mint, color: C.ink, fontSize: 15, fontWeight: 700 }}>Approve</div>
            <div style={{ padding: "6px 14px", borderRadius: 9, border: `1px solid ${C.line}`, color: C.muted, fontSize: 15 }}>Decline</div>
            <Icon icon={Lock} size={18} color={C.amber} />
          </Row>
        </div>
      </Panel>
    </Camera>
  );
}

const ObjectHeader: React.FC<{ icon: typeof Target; label: string; hint?: string; color: string }> = ({ icon, label, hint, color }) => (
  <Row gap={10} style={{ padding: "18px 24px 14px" }}>
    <div style={{ width: 30, height: 30, borderRadius: 9, display: "grid", placeItems: "center", background: `${color}1c`, border: `1px solid ${color}60` }}>
      <Icon icon={icon} size={17} color={color} />
    </div>
    <Kicker color={color}>{label}</Kicker>
    {hint ? <span style={{ color: C.dim, fontSize: 15 }}>{hint}</span> : null}
  </Row>
);

/* ============================== 05 · QUERY PATH ============================== */

export function QueryScene({ t, fps, dur, beats }: SceneProps) {
  const [, sPlan, sPrepare] = beats;
  const question = "Why is task #482 blocked?";
  const steps = [
    { at: 128, icon: KeyRound, label: "Bind", desc: "caller + company", file: "stream/route.ts", color: C.blue, chips: ["operator", "Acme Studio"] },
    { at: sPlan, icon: Route, label: "Plan", desc: "choose a worker", file: "agent-chat-server.ts", color: C.lavender, chips: ["finance agent"] },
    { at: sPrepare, icon: Layers, label: "Prepare", desc: "task context + dispatch", file: "agent-chat-stream-server.ts", color: C.amber, chips: ["task #482", "14 events", "run 7f3a"] },
    { at: sPrepare + 60, icon: Cpu, label: "Execute", desc: "admitted worker", file: "src/company_os/http_worker.rs", color: C.mint, chips: ["admitted"] },
    { at: sPrepare + 112, icon: Radio, label: "Stream", desc: "updates back to chat", file: "operator stream", color: C.rose, chips: ["live"] },
  ];
  const updates = [
    { at: steps[0].at + 18, text: "Bound to Acme Studio", color: C.blue },
    { at: steps[1].at + 16, text: "Planning · finance agent", color: C.lavender },
    { at: steps[2].at + 34, text: "Run 7f3a dispatched", color: C.amber },
    { at: steps[4].at + 18, text: "Waiting on approval · Lena K.", color: C.rose },
  ];
  const rowY = (index: number) => 238 + index * 126;
  const railProgress = steps.reduce((total, step, index) => (index === 0 ? total : total + ease(t, step.at, 20)), 0);
  const track = [
    { f: 0, x: 960, y: 548, s: 1 },
    { f: 40, x: 760, y: 530, s: 1.05 },
    { f: steps[0].at, x: 1000, y: 530, s: 1.03 },
    { f: sPrepare, x: 1040, y: 540, s: 1.04 },
    { f: dur, x: 980, y: 540, s: 1.02 },
  ];
  return (
    <Camera t={t} track={track}>
      <Heading t={t} fps={fps} title="One question. A whole system." size={50} y={112} />

      <Panel t={t} x={140} y={214} w={560} h={662} active={window01(t, 0, steps[0].at, 12) * 0.8 + ease(t, steps[4].at, 12) * 0.8} accent={C.sky} style={rise(t, fps, 4)}>
        <WindowBar label="AgentChat" right={<Icon icon={MessagesSquare} size={18} color={C.dim} />} />
        <div style={{ padding: "24px 26px" }}>
          <Kicker color={C.sky} size={13}>Work question · example</Kicker>
          <div style={{ marginTop: 14, padding: "16px 20px", borderRadius: "18px 18px 6px 18px", background: "rgba(143,182,242,.13)", border: "1px solid rgba(143,182,242,.3)", color: C.paper, fontSize: 30, fontWeight: 560, letterSpacing: "-0.03em", minHeight: 50 }}>
            {typed(question, t, 16, 0.9)}
            <Caret t={t} visible={t > 10 && t < 16 + question.length / 0.9 + 8} color={C.sky} />
          </div>
          <Kicker color={C.dim} size={13} style={{ marginTop: 30 }}>Live updates</Kicker>
          <div style={{ marginTop: 14, display: "flex", flexDirection: "column", gap: 12 }}>
            {updates.map((update) => (
              <Row key={update.text} gap={12} style={{ ...rise(t, fps, update.at, 12), padding: "12px 16px", borderRadius: 12, background: "rgba(255,255,255,.03)", border: `1px solid ${C.line}` }}>
                <div style={{ width: 8, height: 8, borderRadius: "50%", background: update.color, boxShadow: `0 0 10px ${update.color}` }} />
                <span style={{ color: C.paper, fontSize: 18 }}>{update.text}</span>
              </Row>
            ))}
          </div>
        </div>
      </Panel>

      <Stage>
        <line x1="832" y1={rowY(0) + 52} x2="832" y2={rowY(4) + 52} stroke={C.line} strokeWidth="2" />
        <line x1="832" y1={rowY(0) + 52} x2="832" y2={rowY(0) + 52 + railProgress * 126} stroke={C.mint} strokeWidth="3" />
        <Beam t={t} a={{ x: 700, y: 330 }} b={{ x: 806, y: rowY(0) + 52 }} bend={-20} start={steps[0].at - 18} color={C.blue} />
        <Beam t={t} a={{ x: 806, y: rowY(4) + 52 }} b={{ x: 700, y: 760 }} bend={-20} start={steps[4].at} color={C.rose} />
      </Stage>

      {steps.map((step, index) => {
        const next = steps[index + 1]?.at ?? step.at + 40;
        const on = ease(t, step.at, 10);
        return (
          <div key={step.label} style={{ position: "absolute", left: 806, top: rowY(index), width: 980, height: 104, ...rise(t, fps, 10 + index * 5, 12) }}>
            <div style={{ position: "absolute", left: 0, top: 26, width: 52, height: 52, borderRadius: "50%", background: C.ink, border: `1.5px solid ${on > 0.5 ? step.color : C.line}`, display: "grid", placeItems: "center", boxShadow: on > 0.5 ? `0 0 26px ${step.color}40` : "none" }}>
              <Icon icon={step.icon} size={22} color={on > 0.5 ? step.color : C.dim} />
            </div>
            <Panel t={t} x={78} y={0} w={900} h={104} active={window01(t, step.at, next + 4, 10) * 0.9} accent={step.color} radius={16} style={{ opacity: 0.5 + on * 0.5 }}>
              <div style={{ position: "absolute", left: 24, top: 18, right: 24 }}>
                <Row gap={14}>
                  <Kicker color={on > 0.5 ? step.color : C.dim}>{`0${index + 1} · ${step.label}`}</Kicker>
                  <span style={{ color: C.paper, fontSize: 21, fontWeight: 520 }}>{step.desc}</span>
                  <Mono size={14} style={{ marginLeft: "auto" }}>{step.file}</Mono>
                  <StepState t={t} start={step.at} doneAt={next} color={step.color} size={20} />
                </Row>
                <Row gap={8} style={{ marginTop: 14 }}>
                  {step.chips.map((chip, chipIndex) => (
                    <div key={chip} style={rise(t, fps, step.at + 8 + chipIndex * 6, 8)}>
                      <Chip label={chip} color={step.color} size={13} />
                    </div>
                  ))}
                </Row>
              </div>
            </Panel>
          </div>
        );
      })}
    </Camera>
  );
}

/* ============================== 06 · SOURCE TRACE ============================== */

export function TraceScene({ t, fps, dur, beats }: SceneProps) {
  const [, sAdmit, sSession, sTools, sCancel, sHonest] = beats;
  const rows = [
    { at: sAdmit, file: "http_worker.rs", line: 1721, code: "lock_task_admission_scope_tx(&mut tx, company_id, task_id)", color: C.blue },
    { at: sAdmit + 50, file: "http_worker.rs", line: 2253, code: "record_native_worker_tx(...)", color: C.amber },
    { at: sSession, file: "coding_worker_runtime.rs", line: 2168, code: "impl TurnExecutor for CodingWorkerTurnExecutor", color: C.mint },
    { at: sSession + 30, file: "coding_worker_runtime.rs", line: 2365, code: "RuntimeSession::new(RuntimeSurface::ExternalWorker, …)", color: C.rose },
  ];
  const activeRow = rows.reduce((found, row, index) => (t >= row.at ? index : found), -1);
  const tabIndex = activeRow >= 2 ? 1 : 0;
  const seq = [
    { at: sAdmit, label: "Admit", desc: "task scope + authority checked", color: C.blue, icon: ShieldCheck },
    { at: sSession, label: "Session", desc: "external worker session starts", color: C.mint, icon: Bot },
    { at: sTools, label: "Tool cycle", desc: "calls go through the governed bridge", color: C.amber, icon: Layers },
    { at: sCancel, label: "Settle", desc: "result returns to the ledger", color: C.rose, icon: Receipt },
  ];
  const toolEvents = ["tool request → governed bridge", "policy decision recorded", "event appended to the run"];
  const cancelPulse = window01(t, sCancel, sHonest, 12);
  const honest = ease(t, sHonest, 14);
  const track = [
    { f: 0, x: 960, y: 548, s: 1 },
    { f: sAdmit, x: 880, y: 545, s: 1.04 },
    { f: sTools, x: 1080, y: 545, s: 1.05 },
    { f: sCancel, x: 1160, y: 540, s: 1.05 },
    { f: sHonest, x: 960, y: 545, s: 1.02 },
    { f: dur, x: 960, y: 545, s: 1.02 },
  ];
  return (
    <Camera t={t} track={track}>
      <Heading t={t} fps={fps} title="Follow the turn." size={50} y={112} />

      <Panel t={t} x={140} y={210} w={930} h={660} active={0} style={rise(t, fps, 6)}>
        <WindowBar label="Company OS · source" right={<Chip label="Source walkthrough" color={C.amber} size={13} />} />
        <Row gap={0} style={{ height: 44, borderBottom: `1px solid ${C.line}`, padding: "0 12px" }}>
          {["src/company_os/http_worker.rs", "src/company_os/coding_worker_runtime.rs"].map((tab, index) => (
            <div key={tab} style={{ padding: "0 16px", height: "100%", display: "flex", alignItems: "center", fontFamily: MONO, fontSize: 14, color: tabIndex === index ? C.paper : C.dim, borderBottom: tabIndex === index ? `2px solid ${C.mint}` : "2px solid transparent" }}>
              {tab}
            </div>
          ))}
        </Row>
        <div style={{ padding: "18px 0" }}>
          {rows.map((row, index) => {
            const on = index === activeRow;
            const seen = index <= activeRow;
            return (
              <div key={row.code} style={{ position: "relative", padding: "18px 28px 18px 30px", background: on ? `${row.color}12` : "transparent", borderLeft: `3px solid ${on ? row.color : "transparent"}`, opacity: seen ? 1 : 0.35, ...rise(t, fps, 12 + index * 6, 10) }}>
                <Row gap={12}>
                  <Mono size={14} color={row.color}>{row.file}</Mono>
                  <Mono size={14}>{`line ${row.line}`}</Mono>
                </Row>
                <div style={{ display: "grid", gridTemplateColumns: "64px 1fr", marginTop: 8 }}>
                  <Mono size={18} color={C.dim}>{row.line}</Mono>
                  <div style={{ fontFamily: MONO, fontSize: 19, color: C.paper, letterSpacing: "-0.02em", overflowWrap: "anywhere" }}>{row.code}</div>
                </div>
                {index < rows.length - 1 ? <Mono size={16} style={{ position: "absolute", left: 30, bottom: -14, color: C.line }}>⋮</Mono> : null}
              </div>
            );
          })}
        </div>
        <div style={{ position: "absolute", left: 24, right: 24, bottom: 22, padding: "14px 18px", borderRadius: 12, border: `1px solid ${C.amber}${honest > 0.5 ? "c0" : "40"}`, background: `${C.amber}${honest > 0.5 ? "1c" : "08"}`, display: "flex", alignItems: "center", gap: 12, transform: `scale(${1 + honest * 0.02})` }}>
          <Icon icon={FileText} size={18} color={C.amber} />
          <Kicker color={C.amber}>Source walkthrough · not a live run capture</Kicker>
        </div>
      </Panel>

      <Panel t={t} x={1110} y={210} w={670} h={660} active={window01(t, sTools, sHonest, 12) * 0.6} accent={C.amber} style={rise(t, fps, 14)}>
        <Row gap={10} style={{ padding: "20px 26px", borderBottom: `1px solid ${C.line}` }}>
          <Kicker color={C.mint}>Execution sequence</Kicker>
          <div style={{ marginLeft: "auto", position: "relative" }}>
            <div style={{ position: "absolute", inset: -6, borderRadius: 14, border: `2px solid ${C.rose}`, opacity: cancelPulse * (0.5 + 0.5 * Math.sin(t / 5)) }} />
            <Row gap={8} style={{ padding: "8px 14px", borderRadius: 10, border: `1px solid ${C.rose}70`, color: C.rose, fontSize: 15, fontWeight: 600 }}>
              <Icon icon={Ban} size={16} color={C.rose} />
              Cancel run
            </Row>
          </div>
        </Row>
        <div style={{ position: "relative", padding: "12px 26px" }}>
          <div style={{ position: "absolute", left: 47, top: 40, width: 2, height: 500, background: C.line }} />
          {seq.map((item, index) => {
            const on = ease(t, item.at, 10);
            const next = seq[index + 1]?.at ?? sHonest;
            return (
              <div key={item.label} style={{ position: "relative", padding: "16px 0 16px 58px", opacity: 0.35 + on * 0.65 }}>
                <div style={{ position: "absolute", left: 6, top: 18 }}>
                  <StepState t={t} start={item.at} doneAt={next} color={item.color} size={24} />
                </div>
                <Row gap={10}>
                  <Icon icon={item.icon} size={18} color={on > 0.5 ? item.color : C.dim} />
                  <Kicker color={on > 0.5 ? item.color : C.dim}>{item.label}</Kicker>
                </Row>
                <div style={{ marginTop: 6, color: C.paper, fontSize: 20 }}>{item.desc}</div>
                {index === 2 ? (
                  <div style={{ marginTop: 12, display: "flex", flexDirection: "column", gap: 8 }}>
                    {toolEvents.map((event, eventIndex) => (
                      <Row key={event} gap={10} style={{ ...rise(t, fps, sTools + 20 + eventIndex * 38, 8), padding: "8px 12px", borderRadius: 10, background: "rgba(255,255,255,.03)", border: `1px solid ${C.line}` }}>
                        <div style={{ width: 6, height: 6, borderRadius: "50%", background: C.amber }} />
                        <Mono size={14.5} color={C.paper}>{event}</Mono>
                      </Row>
                    ))}
                  </div>
                ) : null}
              </div>
            );
          })}
        </div>
      </Panel>
    </Camera>
  );
}
