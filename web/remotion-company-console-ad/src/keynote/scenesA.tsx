import React from "react";
import {
  Activity,
  Bot,
  Cpu,
  Database,
  FileSpreadsheet,
  FileText,
  Inbox,
  Mail,
  MessagesSquare,
  Monitor,
  NotebookPen,
  Play,
  Receipt,
  ShieldCheck,
  Sparkles,
  Users,
  CircleDot,
  Brain,
} from "lucide-react";
import { Avatar, Icon, Pill, typed, type SceneProps } from "../explainer/primitives";
import {
  AURORA,
  Browser,
  Eyebrow,
  Glass,
  K,
  MONO_K,
  MaskWords,
  SANS,
  SmoothCursor,
  Tilt,
  Wallpaper,
  ZoomCamera,
  appear,
  clamp01,
  eq,
} from "./kit";

const Mono: React.FC<{ children: React.ReactNode; size?: number; color?: string; style?: React.CSSProperties }> = ({ children, size = 15, color = K.muted, style }) => (
  <span style={{ fontFamily: MONO_K, fontSize: size, color, letterSpacing: "-0.01em", ...style }}>{children}</span>
);

/* ============================== 01 · HOOK ============================== */

const FRAGMENTS = [
  { x: 180, y: 250, z: -300, icon: MessagesSquare, label: "#finance · 214 messages" },
  { x: 1380, y: 210, z: -200, icon: Mail, label: "RE: RE: Northwind invoice" },
  { x: 260, y: 700, z: -120, icon: FileSpreadsheet, label: "Q3_close_v3_FINAL.xlsx" },
  { x: 1420, y: 690, z: -380, icon: NotebookPen, label: "Meeting notes · Tue" },
  { x: 760, y: 170, z: -520, icon: Users, label: "Who owns this?" },
  { x: 1560, y: 450, z: -60, icon: FileText, label: "PO-2291 (where?)" },
  { x: 90, y: 480, z: -460, icon: Inbox, label: "Inbox · 38 unread" },
  { x: 900, y: 820, z: -260, icon: Bot, label: "Agent output · lost in chat" },
];

export function KHook({ t, fps, beats }: SceneProps) {
  const [, s2, s3] = beats;
  const question = "Why is task #482 blocked, and what should happen next?";
  const lift = eq(t, s2, 30);
  const converge = eq(t, s3 - 6, 34);
  const explode = eq(t, s3 + 26, 40);
  const iso = eq(t, s3 + 10, 36);
  const labelsAt = [s3 + 45, s3 + 82, s3 + 122];
  const plates = [
    { key: "evidence", color: K.amber, label: "Evidence", sub: "files, approvals, receipts" },
    { key: "history", color: K.sky, label: "History", sub: "every event, in order" },
    { key: "owner", color: K.violet, label: "Owner", sub: "one accountable person" },
    { key: "task", color: K.mint, label: "", sub: "" },
  ];
  const cardIn = appear(t, fps, s3 + 2, 40);
  return (
    <>
      {/* scattered fragments: the work, lost across tools */}
      <div style={{ position: "absolute", inset: 0, perspective: 1400 }}>
        {FRAGMENTS.map((fragment, index) => {
          const show = eq(t, s2 + 4 + index * 4, 26) * (1 - converge);
          const drift = Math.sin((t + index * 40) / 50) * 12;
          const cx = fragment.x + (960 - 150 - fragment.x) * converge;
          const cy = fragment.y + (520 - fragment.y) * converge;
          const depthBlur = Math.abs(fragment.z) / 120;
          return (
            <div
              key={fragment.label}
              style={{
                position: "absolute",
                left: cx,
                top: cy + drift,
                transform: `translateZ(${fragment.z * (1 - converge)}px) rotate(${(index % 2 ? 1 : -1) * 4}deg) scale(${1 - converge * 0.5})`,
                opacity: show * 0.9,
                filter: `blur(${depthBlur}px)`,
              }}
            >
              <Glass style={{ padding: "16px 20px", display: "flex", alignItems: "center", gap: 12, borderRadius: 14 }}>
                <Icon icon={fragment.icon} size={20} color={K.muted} />
                <span style={{ fontFamily: SANS, fontSize: 20, color: K.fg, whiteSpace: "nowrap" }}>{fragment.label}</span>
              </Glass>
            </div>
          );
        })}
      </div>

      {/* the question */}
      <div
        style={{
          position: "absolute",
          left: 470,
          top: 496 - lift * 360,
          width: 980,
          transform: `scale(${1 - lift * 0.22})`,
          opacity: 1 - eq(t, s3 - 10, 20),
          ...{ filter: undefined },
        }}
      >
        <Eyebrow style={{ textAlign: "center", marginBottom: 18, opacity: 1 - lift }}>AgentChat</Eyebrow>
        <Glass glow={0.35 * (1 - lift)} color={K.sky} style={{ height: 88, borderRadius: 44, display: "flex", alignItems: "center", gap: 16, padding: "0 32px", ...appear(t, fps, 0, 20) }}>
          <Icon icon={Sparkles} size={24} color={K.sky} />
          <span style={{ fontFamily: SANS, fontSize: 30, color: K.fg, letterSpacing: "-0.02em", whiteSpace: "nowrap" }}>
            {typed(question, t, 8, 1.4)}
            <span style={{ display: "inline-block", width: 2, height: 30, marginLeft: 3, verticalAlign: "-4px", background: K.sky, opacity: Math.floor(t / 12) % 2 === 0 ? 1 : 0 }} />
          </span>
        </Glass>
      </div>

      <div style={{ position: "absolute", left: 0, right: 0, top: 420, opacity: 1 - eq(t, s3 - 14, 16) }}>
        <MaskWords text={"Keeping the work\nis the hard part."} t={t} start={s2 + 14} size={104} align="center" gradientWords={["work"]} />
      </div>

      {/* Company OS: the task becomes an exploded, owned record */}
      <div style={{ position: "absolute", left: 0, right: 0, top: 84, textAlign: "center", ...appear(t, fps, s3 + 4, 16) }}>
        <div style={{ fontFamily: SANS, fontSize: 40, fontWeight: 600, letterSpacing: "-0.04em", color: K.fg }}>
          Company <span style={{ backgroundImage: AURORA, WebkitBackgroundClip: "text", color: "transparent" }}>OS</span>
        </div>
      </div>
      <div style={{ position: "absolute", left: 960 - 430, top: 400, width: 660, height: 380, perspective: 2600, opacity: cardIn.opacity }}>
        <div
          style={{
            position: "absolute",
            inset: 0,
            transformStyle: "preserve-3d",
            transform: `translateY(${iso * 60}px) rotateX(${iso * 56}deg) rotateZ(${-iso * 38}deg) scale(${0.9 + 0.1 * clamp01(Number(cardIn.opacity))})`,
          }}
        >
          {plates.map((plate, index) => {
            const z = index * 100 * explode;
            const labelIndex = 2 - index;
            const labelK = labelIndex >= 0 && labelIndex < 3 ? eq(t, labelsAt[labelIndex], 18) : 0;
            const isTop = plate.key === "task";
            return (
              <div
                key={plate.key}
                style={{
                  position: "absolute",
                  inset: 0,
                  transform: `translateZ(${z}px)`,
                  transformStyle: "preserve-3d",
                  borderRadius: 26,
                  border: `1.5px solid ${isTop ? "rgba(255,255,255,.16)" : plate.color}${isTop ? "" : labelK > 0.5 ? "" : "70"}`,
                  background: isTop ? "linear-gradient(160deg, rgba(30,30,34,.96), rgba(10,10,12,.96))" : `linear-gradient(160deg, ${plate.color}${labelK > 0.5 ? "30" : "14"}, rgba(8,8,10,.7))`,
                  boxShadow: isTop ? "0 40px 90px rgba(0,0,0,.6)" : `0 0 ${60 * labelK}px ${plate.color}40`,
                  opacity: isTop ? 1 : explode,
                }}
              >
                {plate.key === "task" ? (
                  <div style={{ padding: "34px 40px" }}>
                    <Mono size={22} color={K.mint}>#482</Mono>
                    <div style={{ marginTop: 10, fontFamily: SANS, fontSize: 44, fontWeight: 600, letterSpacing: "-0.04em", color: K.fg }}>Pay Northwind invoice</div>
                    <div style={{ marginTop: 22 }}><Pill status="waiting" size={16} /></div>
                  </div>
                ) : null}
                {plate.key === "owner" ? (
                  <div style={{ position: "absolute", left: 40, bottom: 36, display: "flex", alignItems: "center", gap: 16 }}>
                    <Avatar name="LK" color={K.violet} size={64} />
                    <span style={{ fontFamily: SANS, fontSize: 30, color: K.fg }}>Lena K.</span>
                  </div>
                ) : null}
                {plate.key === "history" ? (
                  <div style={{ position: "absolute", left: 40, right: 40, bottom: 44, display: "flex", gap: 14 }}>
                    {Array.from({ length: 14 }, (_, dot) => (
                      <div key={dot} style={{ width: 18, height: 18, borderRadius: "50%", background: t > labelsAt[1] + dot * 1.6 ? K.sky : "rgba(255,255,255,.12)" }} />
                    ))}
                  </div>
                ) : null}
                {plate.key === "evidence" ? (
                  <div style={{ position: "absolute", left: 40, bottom: 40, display: "flex", gap: 14 }}>
                    {["invoice.pdf", "PO-2291", "approval"].map((file) => (
                      <div key={file} style={{ padding: "12px 18px", borderRadius: 12, border: `1px solid ${K.amber}80`, fontFamily: MONO_K, fontSize: 20, color: K.fg }}>{file}</div>
                    ))}
                  </div>
                ) : null}
              </div>
            );
          })}
        </div>
      </div>
      {plates.slice(0, 3).reverse().map((plate, index) => {
        const labelK = eq(t, labelsAt[index], 18);
        return (
          <div key={plate.key} style={{ position: "absolute", left: 1330, top: 330 + index * 150, display: "flex", alignItems: "center", gap: 18, opacity: labelK, transform: `translateX(${(1 - labelK) * 24}px)` }}>
            <div style={{ width: 90 * labelK, height: 1.5, background: plate.color }} />
            <div>
              <div style={{ fontFamily: SANS, fontSize: 48, fontWeight: 600, color: plate.color, letterSpacing: "-0.04em" }}>{plate.label}</div>
              <div style={{ fontFamily: SANS, fontSize: 24, color: K.muted }}>{plate.sub}</div>
            </div>
          </div>
        );
      })}
    </>
  );
}

/* ============================== 02 · VALUE ============================== */

const FRAME = { x: 210, y: 150, w: 1500, h: 800 };
const TASK_ROW = { x: 780, y: 368 };
const RUN_PANEL = { x: 1380, y: 745 };

const TASKS = [
  { id: "#482", name: "Pay Northwind invoice", goal: "Close Q3 books", owner: "LK", status: "waiting" as const },
  { id: "#479", name: "Renew insurance certificate", goal: "Stay compliant", owner: "OD", status: "running" as const },
  { id: "#476", name: "Draft October payroll", goal: "Close Q3 books", owner: "LK", status: "running" as const },
  { id: "#471", name: "Q3 close checklist", goal: "Close Q3 books", owner: "YO", status: "done" as const },
  { id: "#468", name: "Vendor onboarding · Riverline", goal: "Grow suppliers", owner: "OD", status: "done" as const },
];

export function KValue({ t, fps, dur, beats }: SceneProps) {
  const [, s2, s3, s4] = beats;
  const settle = eq(t, 0, 70);
  const track = [
    { f: 0, x: 960, y: 540, s: 1 },
    { f: s2 - 6, x: 960, y: 540, s: 1 },
    { f: s2 + 18, x: TASK_ROW.x + 40, y: TASK_ROW.y + 60, s: 1.55 },
    { f: s3 - 4, x: TASK_ROW.x + 40, y: TASK_ROW.y + 60, s: 1.55 },
    { f: s3 + 22, x: RUN_PANEL.x, y: RUN_PANEL.y - 20, s: 1.5 },
    { f: s4 - 4, x: RUN_PANEL.x, y: RUN_PANEL.y - 20, s: 1.5 },
    { f: s4 + 24, x: 960, y: 540, s: 1 },
    { f: dur, x: 960, y: 540, s: 0.98 },
  ];
  const cursorKeys = [
    { f: s2 + 4, x: 1200, y: 700 },
    { f: s2 + 30, x: TASK_ROW.x - 40, y: TASK_ROW.y + 6 },
    { f: s3, x: TASK_ROW.x + 120, y: TASK_ROW.y + 30 },
  ];
  const selected = eq(t, s2 + 34, 8);
  const dimForSuper = eq(t, s4 + 8, 20);
  const joiners = [
    { from: { x: -120, y: 260 }, to: { x: 1122, y: 330 }, node: <Avatar name="LK" color={K.violet} size={54} /> },
    { from: { x: -140, y: 620 }, to: { x: 1122, y: 382 }, node: <Avatar name="OD" color={K.sky} size={54} /> },
    { from: { x: 2040, y: 300 }, to: { x: 1122, y: 434 }, node: <BotBadge color={K.mint} /> },
    { from: { x: 2060, y: 760 }, to: { x: 1122, y: 486 }, node: <BotBadge color={K.amber} /> },
  ];
  return (
    <>
      <ZoomCamera t={t} track={track}>
        <div style={{ position: "absolute", left: FRAME.x, top: FRAME.y, width: FRAME.w, height: FRAME.h, opacity: 1 - dimForSuper * 0.72, filter: dimForSuper > 0.05 ? `blur(${dimForSuper * 6}px)` : undefined }}>
          <Tilt rx={(1 - settle) * 16} ry={(1 - settle) * -20} z={(1 - settle) * -180} perspective={2400}>
            <Wallpaper w={FRAME.w} h={FRAME.h} kind="aurora" pad={36}>
              <Browser url="company-os.local/workspace" sweep={eq(t, 20, 60)}>
                <ConsoleWorkspace t={t} fps={fps} selected={selected} runAt={s3} />
              </Browser>
            </Wallpaper>
          </Tilt>
        </div>
        {joiners.map((joiner, index) => {
          const k = eq(t, 6 + index * 7, 44);
          const x = joiner.from.x + (joiner.to.x - joiner.from.x) * k;
          const y = joiner.from.y + (joiner.to.y - joiner.from.y) * k;
          return (
            <div key={index} style={{ position: "absolute", left: x, top: y, opacity: k < 0.98 ? 1 : 0, transform: `scale(${1.3 - 0.3 * k})` }}>
              {joiner.node}
            </div>
          );
        })}
        <SmoothCursor t={t} keys={cursorKeys} clicks={[s2 + 34]} show={eq(t, s2 + 2, 8) * (1 - eq(t, s3 + 4, 10))} />
      </ZoomCamera>

      <div style={{ position: "absolute", left: 0, right: 0, top: 360, pointerEvents: "none" }}>
        <MaskWords text={"The chat ends.\nThe work stays."} t={t} start={s4 + 14} size={120} align="center" gradientWords={["stays"]} />
      </div>
    </>
  );
}

const BotBadge: React.FC<{ color: string }> = ({ color }) => (
  <div style={{ width: 54, height: 54, borderRadius: 16, display: "grid", placeItems: "center", background: `${color}22`, border: `1px solid ${color}` }}>
    <Icon icon={Bot} size={28} color={color} />
  </div>
);

const ConsoleWorkspace: React.FC<{ t: number; fps: number; selected: number; runAt: number }> = ({ t, fps, selected, runAt }) => {
  const runRows = [
    { icon: Play, label: "Run 7f3a", value: "attempt 2", color: K.sky },
    { icon: Activity, label: "Events", value: `${Math.round(14 * eq(t, runAt + 26, 30))} recorded`, color: K.sky },
    { icon: FileText, label: "Artifacts", value: "reconciliation.xlsx", color: K.amber },
    { icon: Receipt, label: "Receipt", value: "approval requested", color: K.pink },
  ];
  return (
    <div style={{ position: "absolute", inset: 0, display: "flex", fontFamily: SANS }}>
      <div style={{ width: 200, borderRight: `1px solid ${K.border}`, padding: "18px 12px", display: "flex", flexDirection: "column", gap: 4, background: K.bg1 }}>
        {[[Inbox, "Inbox"], [CircleDot, "Tasks"], [Bot, "Agents"], [ShieldCheck, "Approvals"], [Brain, "Memory"], [Receipt, "Receipts"]].map(([glyph, label], index) => (
          <div key={label as string} style={{ display: "flex", alignItems: "center", gap: 10, padding: "9px 12px", borderRadius: 8, background: index === 1 ? "rgba(255,255,255,.07)" : "transparent", color: index === 1 ? K.fg : K.dim, fontSize: 16 }}>
            <Icon icon={glyph as typeof Inbox} size={16} color={index === 1 ? K.mint : K.dim} />
            {label as string}
          </div>
        ))}
      </div>
      <div style={{ flex: 1, position: "relative", background: K.black }}>
        <div style={{ position: "absolute", left: 24, top: 20, fontSize: 24, fontWeight: 600, letterSpacing: "-0.03em", color: K.fg }}>
          Acme Studio <span style={{ color: K.dim, fontWeight: 400 }}>· Workspace</span>
        </div>
        <div style={{ position: "absolute", left: 24, top: 70, width: 620 }}>
          <Mono size={13} color={K.dim}>TASKS</Mono>
          <div style={{ marginTop: 10, border: `1px solid ${K.border}`, borderRadius: 12, overflow: "hidden" }}>
            {TASKS.map((task, index) => {
              const on = index === 0 ? selected : 0;
              return (
                <div key={task.id} style={{ height: 64, display: "flex", alignItems: "center", gap: 12, padding: "0 16px", borderTop: index ? `1px solid ${K.border}` : "none", background: on > 0.5 ? "rgba(110,231,183,.08)" : "transparent", boxShadow: on > 0.5 ? `inset 3px 0 0 ${K.mint}` : "none", ...appear(t, fps, 12 + index * 4, 12) }}>
                  <Mono size={14} color={K.mint}>{task.id}</Mono>
                  <div style={{ display: "flex", flexDirection: "column" }}>
                    <span style={{ fontSize: 16, color: K.fg }}>{task.name}</span>
                    <span style={{ fontSize: 12, color: K.dim }}>Goal · {task.goal}</span>
                  </div>
                  <div style={{ marginLeft: "auto", display: "flex", alignItems: "center", gap: 10 }}>
                    <Avatar name={task.owner} color={task.owner === "LK" ? K.violet : K.sky} size={24} />
                    <Pill status={task.status} size={11} label={task.status === "waiting" ? "Waiting" : undefined} />
                  </div>
                </div>
              );
            })}
          </div>
        </div>
        <div style={{ position: "absolute", left: 664, top: 70, width: 540 }}>
          <Mono size={13} color={K.dim}>TEAM · PEOPLE + AGENTS</Mono>
          <div style={{ marginTop: 10, border: `1px solid ${K.border}`, borderRadius: 12, padding: "6px 14px" }}>
            {[
              { n: "LK", name: "Lena K.", role: "Owner · Finance", c: K.violet, bot: false },
              { n: "OD", name: "Omar D.", role: "Reviewer · Ops", c: K.sky, bot: false },
              { n: "", name: "Finance agent", role: "email · ledger", c: K.mint, bot: true },
              { n: "", name: "Ops agent", role: "calendar · tasks", c: K.amber, bot: true },
            ].map((member, index) => (
              <div key={member.name} style={{ height: 52, display: "flex", alignItems: "center", gap: 12, borderTop: index ? `1px solid ${K.border}` : "none", opacity: eq(t, 46 + index * 7, 10) }}>
                {member.bot ? <Icon icon={Bot} size={22} color={member.c} /> : <Avatar name={member.n} color={member.c} size={26} />}
                <span style={{ fontSize: 16, color: K.fg }}>{member.name}</span>
                <span style={{ marginLeft: "auto", fontSize: 13, color: K.dim }}>{member.role}</span>
              </div>
            ))}
          </div>
        </div>
        <div style={{ position: "absolute", left: 664, top: 360, width: 540 }}>
          <Mono size={13} color={K.dim}>LATEST RUN · #482</Mono>
          <div style={{ marginTop: 10, border: `1px solid ${eq(t, runAt + 10, 12) > 0.5 ? K.sky : K.border}`, borderRadius: 12, padding: "6px 14px", boxShadow: `0 0 ${40 * eq(t, runAt + 10, 12)}px ${K.sky}30` }}>
            {runRows.map((row, index) => (
              <div key={row.label} style={{ height: 52, display: "flex", alignItems: "center", gap: 12, borderTop: index ? `1px solid ${K.border}` : "none", ...appear(t, fps, runAt + 16 + index * 24, 10) }}>
                <Icon icon={row.icon} size={18} color={row.color} />
                <span style={{ fontSize: 16, color: K.fg, width: 100 }}>{row.label}</span>
                <Mono size={13}>{row.value}</Mono>
              </div>
            ))}
          </div>
        </div>
      </div>
    </div>
  );
};

/* ============================== 03 · ARCHITECTURE ============================== */

const LAYERS = [
  { icon: Monitor, eyebrow: "01 · Operator", name: "Company Console", file: "web/company-console/", color: K.sky },
  { icon: MessagesSquare, eyebrow: "02 · Turn route", name: "AgentChat stream", file: "app/api/agent-chat-reply/stream/route.ts", color: K.violet },
  { icon: ShieldCheck, eyebrow: "03 · Company API", name: "Rust worker", file: "src/company_os/http_worker.rs", color: K.mint },
  { icon: Cpu, eyebrow: "04 · Agent runtime", name: "ExternalWorker", file: "src/company_os/coding_worker_runtime.rs", color: K.amber },
  { icon: Database, eyebrow: "05 · System of record", name: "PostgreSQL", file: "companies · tasks · runs · events", color: K.pink },
];

export function KMap({ t, fps, beats }: SceneProps) {
  const [, s2, s3, s4] = beats;
  const activations = [s2, s2 + 70, s3 + 60, s3 + 120, s4];
  const level = activations.slice(1).reduce((sum, at) => sum + eq(t, at, 26), 0);
  const current = activations.reduce((found, at, index) => (t >= at ? index : found), -1);
  const gap = 96;
  const spread = eq(t, 4, 50);
  return (
    <>
      <div style={{ position: "absolute", left: 140, top: 104 }}>
        <MaskWords text={"From chat to\nworking system."} t={t} start={2} size={78} />
      </div>
      <div style={{ position: "absolute", left: 140, top: 330, width: 640 }}>
        {LAYERS.map((layer, index) => {
          const on = index === current ? 1 : index < current ? 0.55 : 0.28;
          return (
            <div key={layer.name} style={{ height: 112, display: "flex", alignItems: "center", gap: 20, borderTop: `1px solid ${K.border}`, ...appear(t, fps, 10 + index * 5, 16), opacity: Number(appear(t, fps, 10 + index * 5, 16).opacity) * (0.35 + on * 0.65) }}>
              <div style={{ width: 52, height: 52, borderRadius: 14, display: "grid", placeItems: "center", border: `1px solid ${index === current ? layer.color : K.border}`, background: index === current ? `${layer.color}20` : "transparent" }}>
                <Icon icon={layer.icon} size={24} color={index <= current ? layer.color : K.dim} />
              </div>
              <div>
                <Eyebrow color={index <= current ? layer.color : K.dim} style={{ fontSize: 13 }}>{layer.eyebrow}</Eyebrow>
                <div style={{ fontFamily: SANS, fontSize: 30, fontWeight: 600, letterSpacing: "-0.03em", color: K.fg, marginTop: 4 }}>{layer.name}</div>
                <Mono size={14} color={K.dim}>{layer.file}</Mono>
              </div>
            </div>
          );
        })}
      </div>

      <div style={{ position: "absolute", left: 1040, top: 360, width: 620, height: 380, perspective: 2600 }}>
        <div style={{ position: "absolute", inset: 0, transformStyle: "preserve-3d", transform: `rotateX(58deg) rotateZ(${-42 + t * 0.012}deg)` }}>
          {LAYERS.map((layer, index) => {
            const z = (LAYERS.length - 1 - index) * gap * spread;
            const lit = index === current;
            return (
              <div
                key={layer.name}
                style={{
                  position: "absolute",
                  inset: 0,
                  transform: `translateZ(${z}px)`,
                  borderRadius: 30,
                  border: `1.5px solid ${lit ? layer.color : `${layer.color}55`}`,
                  background: lit ? `linear-gradient(150deg, ${layer.color}40, rgba(10,10,12,.85))` : `linear-gradient(150deg, ${layer.color}12, rgba(10,10,12,.72))`,
                  boxShadow: lit ? `0 0 90px ${layer.color}60` : "none",
                  display: "grid",
                  placeItems: "center",
                  opacity: spread,
                }}
              >
                <Icon icon={layer.icon} size={110} color={lit ? layer.color : `${layer.color}70`} stroke={1.2} />
              </div>
            );
          })}
          {/* light pulse travelling down the stack */}
          <div
            style={{
              position: "absolute",
              left: 310 - 26,
              top: 190 - 26,
              width: 52,
              height: 52,
              borderRadius: "50%",
              transform: `translateZ(${(LAYERS.length - 1 - level) * gap * spread + 20}px)`,
              background: "radial-gradient(circle, #fff 0%, #ffffffaa 30%, transparent 70%)",
              boxShadow: `0 0 60px 20px ${LAYERS[Math.max(0, current)].color}80`,
              opacity: current >= 0 ? 1 : 0,
            }}
          />
        </div>
      </div>
    </>
  );
}
