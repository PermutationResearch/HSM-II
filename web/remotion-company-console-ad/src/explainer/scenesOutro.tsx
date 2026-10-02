import React from "react";
import {
  Activity,
  ArrowRight,
  BookOpen,
  Bot,
  Brain,
  ChartBar,
  CircleCheck,
  CircleDot,
  Database,
  FileText,
  Gauge,
  Inbox,
  ListTree,
  Play,
  Plug,
  Receipt,
  RotateCcw,
  ShieldCheck,
  UserCheck,
  Users,
} from "lucide-react";
import { C, MONO } from "./theme";
import {
  Avatar,
  Camera,
  Chip,
  Copy,
  Heading,
  Icon,
  Kicker,
  Mono,
  Panel,
  Pill,
  Pointer,
  Row,
  Spinner,
  Title,
  WindowBar,
  ease,
  rise,
  ticker,
  window01,
  type SceneProps,
} from "./primitives";

/* ============================== 07 · JOIN ORDER ============================== */

export function JoinScene({ t, fps, dur, beats }: SceneProps) {
  const [, sTrees, sPlanner, sHonest] = beats;
  const sql = [
    { kw: "FROM", code: "agent_runs ar", color: C.amber },
    { kw: "JOIN", code: "tasks t", color: C.blue },
    { kw: "  ON", code: "t.id = ar.task_id", color: C.mint },
    { kw: " AND", code: "t.company_id = ar.company_id", color: C.lavender },
  ];
  const factors = [
    { icon: ChartBar, label: "Row estimates" },
    { icon: ListTree, label: "Indexes" },
    { icon: Gauge, label: "Cost" },
  ];
  const plans = [
    { x: 940, label: "A · tasks first", first: "tasks", second: "agent_runs", color: C.blue, at: sTrees + 30 },
    { x: 1380, label: "B · runs first", first: "agent_runs", second: "tasks", color: C.amber, at: sTrees + 70 },
  ];
  const honest = ease(t, sHonest, 14);
  const track = [
    { f: 0, x: 960, y: 548, s: 1 },
    { f: 30, x: 640, y: 530, s: 1.05 },
    { f: sTrees, x: 1180, y: 530, s: 1.05 },
    { f: sPlanner, x: 1200, y: 600, s: 1.06 },
    { f: sHonest, x: 1200, y: 540, s: 1.05 },
    { f: dur, x: 960, y: 548, s: 1 },
  ];
  return (
    <Camera t={t} track={track}>
      <Heading t={t} fps={fps} title="Let the database choose the plan." size={50} y={112} opacity={window01(t, -20, sPlanner + 6, 14) + ease(t, sHonest, 14)} />

      <Panel t={t} x={140} y={214} w={720} h={390} active={window01(t, 20, sTrees, 12) * 0.8} accent={C.mint} style={rise(t, fps, 4)}>
        <WindowBar label="src/company_os/http_ops.rs · 3325" />
        <div style={{ padding: "26px 30px", fontFamily: MONO, fontSize: 25, lineHeight: 1.9 }}>
          {sql.map((line, index) => {
            const lit = index >= 2 ? window01(t, 40 + (index - 2) * 44, sTrees + 20, 10) : 0;
            return (
              <div key={line.kw} style={{ display: "grid", gridTemplateColumns: "92px 1fr", opacity: ease(t, 8 + index * 7, 10), background: `${line.color}${lit > 0.1 ? "18" : "00"}`, borderRadius: 8, padding: "0 8px", margin: "0 -8px" }}>
                <span style={{ color: line.color, whiteSpace: "pre" }}>{line.kw}</span>
                <span style={{ color: index < 2 ? C.paper : C.muted }}>{line.code}</span>
              </div>
            );
          })}
        </div>
        <Row gap={10} style={{ position: "absolute", left: 30, bottom: 22 }}>
          <div style={rise(t, fps, 46, 8)}><Chip label="task match" icon={CircleCheck} color={C.mint} size={14} /></div>
          <div style={rise(t, fps, 90, 8)}><Chip label="company scope preserved" icon={ShieldCheck} color={C.lavender} size={14} /></div>
        </Row>
      </Panel>

      <TableCard t={t} fps={fps} x={140} name="agent_runs" cols={["task_id", "company_id"]} color={C.amber} at={20} />
      <TableCard t={t} fps={fps} x={520} name="tasks" cols={["id", "company_id"]} color={C.blue} at={28} />
      <svg width="1920" height="1080" style={{ position: "absolute", inset: 0, pointerEvents: "none" }}>
        {[0, 1].map((index) => {
          const y = 740 + index * 44;
          const k = ease(t, 44 + index * 44, 18);
          return <path key={index} d={`M480 ${y} C 500 ${y}, 500 ${y}, 520 ${y}`} stroke={index === 0 ? C.mint : C.lavender} strokeWidth="2.5" fill="none" pathLength={1} strokeDasharray="1" strokeDashoffset={1 - k} />;
        })}
      </svg>

      <Kicker color={C.amber} style={{ position: "absolute", left: 940, top: 222, ...rise(t, fps, sTrees, 10) }}>Inner join · two ways to evaluate it</Kicker>
      {plans.map((plan) => (
        <Panel key={plan.label} t={t} x={plan.x} y={262} w={400} h={290} active={window01(t, plan.at, sPlanner, 12) * 0.7} accent={plan.color} style={rise(t, fps, plan.at)}>
          <Kicker color={plan.color} style={{ padding: "18px 22px" }}>{plan.label}</Kicker>
          <svg width="400" height="290" style={{ position: "absolute", inset: 0 }}>
            {[110, 290].map((cx, index) => {
              const k = ease(t, plan.at + 12 + index * 8, 16);
              return <path key={cx} d={`M200 118 C 200 150, ${cx} 150, ${cx} 186`} stroke={index === 0 ? plan.color : C.line} strokeWidth="2" fill="none" pathLength={1} strokeDasharray="1" strokeDashoffset={1 - k} />;
            })}
          </svg>
          <PlanNode x={130} y={66} w={140} label="Join" sub="inner" color={C.paper} />
          <PlanNode x={30} y={186} w={160} label={plan.first} sub="read first" color={plan.color} strong />
          <PlanNode x={210} y={186} w={160} label={plan.second} sub="then match" color={C.muted} />
        </Panel>
      ))}

      <Row gap={14} style={{ position: "absolute", left: 940, top: 584, width: 840, justifyContent: "center" }}>
        {factors.map((factor, index) => (
          <div key={factor.label} style={rise(t, fps, sTrees + 110 + index * 30, 10)}>
            <Chip label={factor.label} icon={factor.icon} color={C.sky} size={16} />
          </div>
        ))}
      </Row>

      <Panel t={t} x={940} y={660} w={320} h={200} active={0} style={{ ...rise(t, fps, sPlanner, 12), opacity: Number(rise(t, fps, sPlanner, 12).opacity) * 0.8 }}>
        <div style={{ padding: "22px 24px" }}>
          <Kicker color={C.dim}>Company OS</Kicker>
          <div style={{ marginTop: 12, color: C.paper, fontSize: 21 }}>Sends the scoped query.</div>
          <div style={{ marginTop: 6, color: C.dim, fontSize: 18 }}>Does not pick the order.</div>
        </div>
      </Panel>
      <svg width="1920" height="1080" style={{ position: "absolute", inset: 0, pointerEvents: "none" }}>
        <path d="M1268 760 H1330" stroke={C.mint} strokeWidth="2.5" fill="none" pathLength={1} strokeDasharray="1" strokeDashoffset={1 - ease(t, sPlanner + 16, 14)} />
        <path d="M1320 752 L1332 760 L1320 768" stroke={C.mint} strokeWidth="2.5" fill="none" opacity={ease(t, sPlanner + 28, 6)} />
      </svg>
      <Panel t={t} x={1340} y={660} w={440} h={200} active={ease(t, sPlanner + 24, 12)} accent={C.mint} style={rise(t, fps, sPlanner + 20, 12)}>
        <div style={{ padding: "22px 24px" }}>
          <Row gap={10}>
            <Icon icon={Database} size={22} color={C.mint} />
            <Kicker color={C.mint}>PostgreSQL planner</Kicker>
          </Row>
          <div style={{ marginTop: 14, color: C.paper, fontSize: 24, fontWeight: 600 }}>Chooses the physical plan</div>
          <div style={{ marginTop: 8, color: C.muted, fontSize: 17 }}>from statistics, indexes, and estimated cost</div>
        </div>
      </Panel>

      <div
        style={{
          position: "absolute",
          left: 926,
          top: 248,
          width: 868,
          height: 318,
          borderRadius: 22,
          border: `2px dashed ${C.amber}`,
          opacity: honest,
          pointerEvents: "none",
        }}
      >
        <div style={{ position: "absolute", left: "50%", top: -20, transform: `translateX(-50%) scale(${0.9 + honest * 0.1})`, padding: "8px 18px", borderRadius: 999, background: C.ink, border: `1px solid ${C.amber}`, whiteSpace: "nowrap" }}>
          <Kicker color={C.amber}>Illustrative trees · not EXPLAIN output</Kicker>
        </div>
      </div>
    </Camera>
  );
}

const TableCard: React.FC<{ t: number; fps: number; x: number; name: string; cols: string[]; color: string; at: number }> = ({ t, fps, x, name, cols, color, at }) => (
  <Panel t={t} x={x} y={640} w={340} h={210} active={0} style={rise(t, fps, at)}>
    <Row gap={10} style={{ padding: "16px 20px", borderBottom: `1px solid ${C.line}` }}>
      <Icon icon={Database} size={17} color={color} />
      <Mono size={17} color={C.paper}>{name}</Mono>
    </Row>
    <div style={{ padding: "12px 20px", display: "flex", flexDirection: "column", gap: 14 }}>
      {cols.map((col) => (
        <Row key={col} gap={10}>
          <div style={{ width: 6, height: 6, borderRadius: 2, background: color }} />
          <Mono size={16} color={C.muted}>{col}</Mono>
        </Row>
      ))}
      <Mono size={16} color={C.line}>…</Mono>
    </div>
  </Panel>
);

const PlanNode: React.FC<{ x: number; y: number; w: number; label: string; sub: string; color: string; strong?: boolean }> = ({ x, y, w, label, sub, color, strong }) => (
  <div
    style={{
      position: "absolute",
      left: x,
      top: y,
      width: w,
      padding: "10px 12px",
      borderRadius: 12,
      textAlign: "center",
      border: `1px solid ${strong ? color : C.line}`,
      background: strong ? `${color}16` : "rgba(255,255,255,.03)",
    }}
  >
    <div style={{ fontFamily: MONO, color: strong ? C.paper : color, fontSize: 17 }}>{label}</div>
    <div style={{ marginTop: 3, color: C.dim, fontSize: 13 }}>{sub}</div>
  </div>
);

/* ============================== 08 · DURABLE RECORD ============================== */

export function DurableScene({ t, fps, dur, beats }: SceneProps) {
  const [, sRecord, sAct] = beats;
  const workerDone = ease(t, 16, 8);
  const seeAt = sAct;
  const recoverAt = sAct + 62;
  const chooseAt = sAct + 118;
  const clickAt = chooseAt + 50;
  const clickK = clickAt <= t && t < clickAt + 16 ? (t - clickAt) / 16 : 0;
  const pointerStart = { x: 1500, y: 930 };
  const pointerEnd = { x: 1150, y: 722 };
  const move = ease(t, chooseAt + 8, 38);
  const events = [
    ["14:02", "Task claimed by finance agent", C.sky],
    ["14:02", "Memory recalled · Northwind terms", C.lavender],
    ["14:03", "Invoice matched to PO-2291", C.mint],
    ["14:03", "Tool call via governed bridge", C.amber],
    ["14:04", "Approval requested from Lena K.", C.amber],
    ["14:04", "Run paused · needs a person", C.rose],
    ["14:05", "Worker finished · record kept", C.dim],
  ] as const;
  const track = [
    { f: 0, x: 960, y: 530, s: 1 },
    { f: sRecord, x: 960, y: 520, s: 1.02 },
    { f: seeAt, x: 760, y: 600, s: 1.07 },
    { f: recoverAt, x: 1330, y: 540, s: 1.08 },
    { f: chooseAt, x: 1330, y: 680, s: 1.1 },
    { f: dur, x: 1300, y: 660, s: 1.1 },
  ];
  return (
    <Camera t={t} track={track}>
      <Panel t={t} x={140} y={150} w={1640} h={740} active={0} style={rise(t, fps, 0)}>
        <WindowBar label="Company Console · Runs" />
        <div style={{ position: "absolute", left: 0, top: 52, bottom: 0, width: 230, borderRight: `1px solid ${C.line}`, padding: "22px 14px", display: "flex", flexDirection: "column", gap: 6 }}>
          {[
            [Inbox, "Inbox"],
            [CircleDot, "Tasks"],
            [Play, "Runs"],
            [UserCheck, "Approvals"],
            [Brain, "Memory"],
            [Receipt, "Receipts"],
          ].map(([glyph, label]) => {
            const on = label === "Runs";
            return (
              <Row key={label as string} gap={12} style={{ padding: "11px 14px", borderRadius: 10, background: on ? "rgba(255,255,255,.06)" : "transparent", color: on ? C.paper : C.dim, fontSize: 18 }}>
                <Icon icon={glyph as typeof Inbox} size={18} color={on ? C.mint : C.dim} />
                {label as string}
              </Row>
            );
          })}
        </div>
      </Panel>

      <Row gap={14} style={{ position: "absolute", left: 400, top: 232, width: 1350, ...rise(t, fps, 4) }}>
        <Mono size={20} color={C.mint}>#482</Mono>
        <div style={{ color: C.paper, fontSize: 30, fontWeight: 600, letterSpacing: "-0.02em" }}>Pay Northwind invoice</div>
        <Pill status="waiting" />
        <div style={{ marginLeft: "auto" }}>
          {workerDone < 0.5 ? (
            <Row gap={10} style={{ color: C.sky, fontSize: 17 }}><Spinner t={t} size={18} /> Worker running</Row>
          ) : (
            <Row gap={10} style={{ color: C.dim, fontSize: 17 }}><Icon icon={Bot} size={18} color={C.dim} /> Worker finished</Row>
          )}
        </div>
      </Row>

      <Row gap={16} style={{ position: "absolute", left: 400, top: 298, width: 1350 }}>
        {[
          { label: "events", value: 15, icon: Activity, color: C.sky },
          { label: "artifacts", value: 3, icon: FileText, color: C.amber },
          { label: "receipt", value: 1, icon: Receipt, color: C.rose },
        ].map((stat, index) => (
          <Row key={stat.label} gap={10} style={{ padding: "12px 18px", borderRadius: 12, border: `1px solid ${C.line}`, background: "rgba(255,255,255,.025)", ...rise(t, fps, 8 + index * 5, 8) }}>
            <Icon icon={stat.icon} size={18} color={stat.color} />
            <span style={{ color: C.paper, fontSize: 20, fontVariantNumeric: "tabular-nums" }}>{ticker(t, 0, stat.value, 8, 24)}</span>
            <span style={{ color: C.dim, fontSize: 17 }}>{stat.label}</span>
          </Row>
        ))}
        <div style={{ marginLeft: "auto", ...rise(t, fps, sRecord, 10) }}>
          <Chip label="Record kept after the worker exits" icon={ShieldCheck} color={C.mint} size={16} style={{ boxShadow: `0 0 ${30 * window01(t, sRecord, sAct + 20, 10)}px ${C.mint}50` }} />
        </div>
      </Row>

      <Panel t={t} x={400} y={380} w={600} h={480} active={window01(t, seeAt, recoverAt + 6, 12)} accent={C.sky} style={rise(t, fps, 10)}>
        <StepHeader index={1} label="See what happened" color={C.sky} t={t} at={seeAt} />
        <div style={{ padding: "0 22px", display: "flex", flexDirection: "column" }}>
          {events.map(([time, text, color], index) => (
            <Row key={text} gap={14} style={{ height: 52, borderTop: `1px solid ${C.lineSoft}`, ...rise(t, fps, 14 + index * 4, 8) }}>
              <Mono size={14}>{time}</Mono>
              <div style={{ width: 8, height: 8, borderRadius: "50%", background: color }} />
              <span style={{ color: C.paper, fontSize: 18 }}>{text}</span>
            </Row>
          ))}
        </div>
      </Panel>

      <Panel t={t} x={1030} y={380} w={730} h={200} active={window01(t, recoverAt, chooseAt + 6, 12)} accent={C.lavender} style={rise(t, fps, 16)}>
        <StepHeader index={2} label="Recover the context" color={C.lavender} t={t} at={recoverAt} />
        <Row gap={10} style={{ padding: "4px 22px", flexWrap: "wrap" }}>
          {["Northwind terms: net-30", "Invoice matches PO-2291", "Last approval: Omar D."].map((item, index) => (
            <div key={item} style={rise(t, fps, recoverAt + 8 + index * 8, 8)}>
              <Chip label={item} icon={Brain} color={C.lavender} size={15} />
            </div>
          ))}
        </Row>
      </Panel>

      <Panel t={t} x={1030} y={600} w={730} h={260} active={ease(t, chooseAt, 12)} accent={C.mint} style={rise(t, fps, 22)}>
        <StepHeader index={3} label="Choose the next move" color={C.mint} t={t} at={chooseAt} />
        <Row gap={14} style={{ padding: "8px 22px" }}>
          <Row gap={10} style={{ padding: "0 20px", height: 52, borderRadius: 12, background: C.mint, color: C.ink, fontSize: 18, fontWeight: 700, transform: `scale(${1 - clickK * 0.04 * (1 - clickK)})` }}>
            <Icon icon={UserCheck} size={18} color={C.ink} /> Approve payment
          </Row>
          <Row gap={10} style={{ padding: "0 18px", height: 52, borderRadius: 12, border: `1px solid ${C.line}`, color: C.paper, fontSize: 18 }}>
            <Icon icon={Users} size={18} color={C.muted} /> Reassign
          </Row>
          <Row gap={10} style={{ padding: "0 18px", height: 52, borderRadius: 12, border: `1px solid ${C.line}`, color: C.paper, fontSize: 18 }}>
            <Icon icon={RotateCcw} size={18} color={C.muted} /> Resume run
          </Row>
        </Row>
        <Row gap={10} style={{ margin: "14px 22px 0", padding: "12px 16px", borderRadius: 12, background: `${C.mint}14`, border: `1px solid ${C.mint}55`, ...rise(t, fps, clickAt + 6, 10) }}>
          <Avatar name="LK" color={C.blue} size={26} />
          <span style={{ color: C.paper, fontSize: 17 }}>Decision recorded on task #482 · receipt issued</span>
        </Row>
      </Panel>

      <Pointer
        x={pointerStart.x + (pointerEnd.x - pointerStart.x) * move}
        y={pointerStart.y + (pointerEnd.y - pointerStart.y) * move}
        opacity={window01(t, chooseAt + 4, dur + 20, 8)}
        click={clickK}
      />
    </Camera>
  );
}

const StepHeader: React.FC<{ index: number; label: string; color: string; t: number; at: number }> = ({ index, label, color, t, at }) => {
  const on = ease(t, at, 10);
  return (
    <Row gap={12} style={{ padding: "18px 22px 14px" }}>
      <div style={{ width: 28, height: 28, borderRadius: "50%", display: "grid", placeItems: "center", background: on > 0.5 ? color : "transparent", border: `1.5px solid ${on > 0.5 ? color : C.line}`, color: on > 0.5 ? C.ink : C.dim, fontSize: 14, fontWeight: 760, transform: `scale(${1 + 0.15 * Math.sin(Math.PI * on)})` }}>
        {index}
      </div>
      <Kicker color={on > 0.5 ? color : C.dim}>{label}</Kicker>
    </Row>
  );
};

/* ============================== 09 · CLOSE ============================== */

export function CloseScene({ t, fps }: SceneProps) {
  const capabilities = [
    { icon: Inbox, label: "Inbox", sub: "requests arrive", color: C.sky },
    { icon: CircleDot, label: "Tasks", sub: "owned work", color: C.mint },
    { icon: Bot, label: "Agents", sub: "tools + execution", color: C.lavender },
    { icon: UserCheck, label: "Approvals", sub: "a person decides", color: C.amber },
    { icon: Brain, label: "Memory", sub: "scoped context", color: C.lavender },
    { icon: Play, label: "Runs", sub: "every attempt", color: C.sky },
    { icon: Receipt, label: "Receipts", sub: "authority + action", color: C.rose },
    { icon: Plug, label: "Connectors", sub: "email · calendar · CRM", color: C.blue },
    { icon: BookOpen, label: "Playbooks", sub: "repeatable work", color: C.mint },
    { icon: RotateCcw, label: "Recovery", sub: "resume, not redo", color: C.amber },
  ];
  const flow = [
    ["Intent", C.blue],
    ["Execution", C.mint],
    ["Evidence", C.amber],
    ["Next action", C.rose],
  ] as const;
  return (
    <>
      <div style={{ position: "absolute", left: 150, top: 250, width: 820, ...rise(t, fps, 0) }}>
        <Row gap={12}>
          <div style={{ width: 20, height: 20, borderRadius: 6, background: C.mint, transform: "rotate(-8deg)" }} />
          <Kicker color={C.mint} size={16}>Company OS</Kicker>
        </Row>
        <Title size={96} style={{ marginTop: 26 }}>{"Work keeps its\ncontext."}</Title>
        <Copy size={27} style={{ marginTop: 28 }}>Intent, execution, and evidence stay connected.</Copy>
      </div>
      <div style={{ position: "absolute", left: 1040, top: 214, width: 740, display: "grid", gridTemplateColumns: "1fr 1fr", gap: 14 }}>
        {capabilities.map((item, index) => (
          <Row key={item.label} gap={14} style={{ height: 104, padding: "0 20px", borderRadius: 16, border: `1px solid ${item.color}38`, background: `linear-gradient(150deg, ${item.color}12, rgba(12,16,19,.9) 70%)`, ...rise(t, fps, 4 + index * 3, 14) }}>
            <div style={{ width: 44, height: 44, borderRadius: 12, display: "grid", placeItems: "center", background: `${item.color}1c`, border: `1px solid ${item.color}60` }}>
              <Icon icon={item.icon} size={22} color={item.color} />
            </div>
            <div>
              <div style={{ color: C.paper, fontSize: 21, fontWeight: 600 }}>{item.label}</div>
              <div style={{ marginTop: 3, color: C.dim, fontSize: 15 }}>{item.sub}</div>
            </div>
          </Row>
        ))}
      </div>
      <Row gap={18} style={{ position: "absolute", left: 150, top: 800, ...rise(t, fps, 30, 10) }}>
        {flow.map(([label, color], index) => (
          <React.Fragment key={label}>
            <Kicker color={color} size={16}>{label}</Kicker>
            {index < flow.length - 1 ? <Icon icon={ArrowRight} size={16} color={C.dim} /> : null}
          </React.Fragment>
        ))}
      </Row>
    </>
  );
}
