import React from "react";
import { Ban, Bot, Brain, Building2, CircleDot, Layers, Lock, Play, Receipt, ShieldAlert, ShieldCheck, Target, Activity, FileText } from "lucide-react";
import { Avatar, Icon, Pill, Spinner, StepState, type SceneProps } from "../explainer/primitives";
import { Eyebrow, Glass, K, MONO_K, MaskWords, SANS, Tilt, ZoomCamera, appear, eq } from "./kit";

const Mono: React.FC<{ children: React.ReactNode; size?: number; color?: string; style?: React.CSSProperties }> = ({ children, size = 15, color = K.muted, style }) => (
  <span style={{ fontFamily: MONO_K, fontSize: size, color, letterSpacing: "-0.01em", ...style }}>{children}</span>
);

const TileTitle: React.FC<{ eyebrow: string; title: string; color: string; icon: typeof Target }> = ({ eyebrow, title, color, icon }) => (
  <div>
    <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
      <Icon icon={icon} size={18} color={color} />
      <Eyebrow color={color} style={{ fontSize: 13 }}>{eyebrow}</Eyebrow>
    </div>
    <div style={{ marginTop: 10, fontFamily: SANS, fontSize: 32, fontWeight: 600, letterSpacing: "-0.04em", color: K.fg, lineHeight: 1.1 }}>{title}</div>
  </div>
);

/* ============================== 04 · CORE OBJECTS (bento) ============================== */

const COL = [140, 555, 970, 1385];
const ROW = [170, 420, 670];
const CW = 395;
const RH = 230;

type Tile = { key: string; x: number; y: number; w: number; h: number; at: number };

export function KAbstractions({ t, fps, dur, beats }: SceneProps) {
  const [, sCompany, sGoal, sTask, sEvidence, sMemory, sPolicy] = beats;
  const tiles: Record<string, Tile> = {
    company: { key: "company", x: COL[0], y: ROW[0], w: CW, h: RH * 3 + 40, at: sCompany },
    goal: { key: "goal", x: COL[1], y: ROW[0], w: CW, h: RH, at: sGoal },
    task: { key: "task", x: COL[2], y: ROW[0], w: CW, h: RH, at: sTask },
    run: { key: "run", x: COL[3], y: ROW[0], w: CW, h: RH, at: sTask + 34 },
    evidence: { key: "evidence", x: COL[1], y: ROW[1], w: CW * 3 + 40, h: RH, at: sEvidence },
    memory: { key: "memory", x: COL[1], y: ROW[2], w: CW, h: RH, at: sMemory },
    policy: { key: "policy", x: COL[2], y: ROW[2], w: CW * 2 + 20, h: RH, at: sPolicy },
  };
  const center = (tile: Tile) => ({ x: tile.x + tile.w / 2, y: tile.y + tile.h / 2 });
  const focus = (tile: Tile, s = 1.22) => ({ ...center(tile), s });
  const track = [
    { f: 0, x: 960, y: 540, s: 1 },
    { f: sCompany + 4, x: 960, y: 540, s: 1 },
    { f: sCompany + 30, ...focus(tiles.company, 1.18) },
    { f: sGoal - 2, ...focus(tiles.company, 1.18) },
    { f: sGoal + 22, ...focus(tiles.goal) },
    { f: sTask - 2, ...focus(tiles.goal) },
    { f: sTask + 22, ...focus(tiles.task) },
    { f: tiles.run.at - 2, ...focus(tiles.task) },
    { f: tiles.run.at + 22, ...focus(tiles.run) },
    { f: sEvidence - 2, ...focus(tiles.run) },
    { f: sEvidence + 24, ...focus(tiles.evidence, 1.12) },
    { f: sMemory - 2, ...focus(tiles.evidence, 1.12) },
    { f: sMemory + 22, ...focus(tiles.memory) },
    { f: sPolicy - 2, ...focus(tiles.memory) },
    { f: sPolicy + 22, ...focus(tiles.policy, 1.2) },
    { f: dur - 50, ...focus(tiles.policy, 1.2) },
    { f: dur - 10, x: 960, y: 540, s: 1 },
  ];
  const paused = eq(t, sPolicy + 40, 10);
  const lit = (tile: Tile, until: number) => Math.min(eq(t, tile.at, 12), 1 - eq(t, until, 14));
  const tileStyle = (tile: Tile): React.CSSProperties => ({ position: "absolute", left: tile.x, top: tile.y, width: tile.w, height: tile.h, padding: 28, overflow: "hidden", ...appear(t, fps, tile.at, 36) });
  return (
    <>
      <div style={{ position: "absolute", left: 0, right: 0, top: 430 }}>
        <MaskWords text="Think of it as a chain." t={t} start={0} size={110} align="center" gradientWords={["chain"]} exitAt={sCompany - 12} />
      </div>
      <ZoomCamera t={t} track={track}>
        <Glass glow={lit(tiles.company, sGoal) * 0.8} color={K.violet} style={tileStyle(tiles.company)}>
          <TileTitle eyebrow="01 · Company" title="Sets the boundary." color={K.violet} icon={Building2} />
          <div style={{ position: "absolute", left: 28, right: 28, top: 170, bottom: 28, borderRadius: 22, border: `2px dashed ${K.violet}90`, background: `${K.violet}0c` }}>
            <div style={{ position: "absolute", left: 20, top: 16 }}><Mono size={15} color={K.violet}>Acme Studio</Mono></div>
            <div style={{ position: "absolute", left: 24, right: 24, top: 60, display: "grid", gridTemplateColumns: "repeat(6, 1fr)", gap: 18 }}>
              {Array.from({ length: 48 }, (_, index) => (
                <div key={index} style={{ width: 12, height: 12, borderRadius: "50%", background: [K.mint, K.sky, K.violet, K.amber][index % 4], opacity: eq(t, tiles.company.at + 10 + index * 0.8, 10) * 0.85 }} />
              ))}
            </div>
            <div style={{ position: "absolute", left: 20, right: 20, bottom: 18, fontFamily: SANS, fontSize: 18, color: K.muted }}>Tasks, runs, memory, and receipts are all scoped to it.</div>
          </div>
        </Glass>

        <Glass glow={lit(tiles.goal, sTask) * 0.8} color={K.sky} style={tileStyle(tiles.goal)}>
          <TileTitle eyebrow="02 · Goal" title="What good looks like." color={K.sky} icon={Target} />
          <div style={{ position: "absolute", left: 28, bottom: 24, display: "flex", alignItems: "center", gap: 16 }}>
            <svg width="70" height="70" viewBox="0 0 70 70">
              <circle cx="35" cy="35" r="29" fill="none" stroke="rgba(255,255,255,.1)" strokeWidth="7" />
              <circle cx="35" cy="35" r="29" fill="none" stroke={K.sky} strokeWidth="7" strokeLinecap="round" pathLength={1} strokeDasharray="1" strokeDashoffset={1 - 0.62 * eq(t, tiles.goal.at + 10, 30)} transform="rotate(-90 35 35)" />
            </svg>
            <div>
              <div style={{ fontFamily: SANS, fontSize: 20, color: K.fg }}>Close Q3 books</div>
              <Mono size={14}>5 of 8 tasks · Oct 10</Mono>
            </div>
          </div>
        </Glass>

        <Glass glow={lit(tiles.task, tiles.run.at) * 0.8} color={K.mint} style={tileStyle(tiles.task)}>
          <TileTitle eyebrow="03 · Task" title="The work." color={K.mint} icon={CircleDot} />
          <div style={{ position: "absolute", left: 28, right: 28, bottom: 26 }}>
            <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
              <Mono size={15} color={K.mint}>#482</Mono>
              <span style={{ fontFamily: SANS, fontSize: 19, color: K.fg }}>Pay Northwind invoice</span>
            </div>
            <div style={{ marginTop: 12, display: "flex", alignItems: "center", gap: 10 }}>
              <Avatar name="LK" color={K.violet} size={28} />
              <span style={{ fontFamily: SANS, fontSize: 16, color: K.muted }}>Owned by Lena K.</span>
            </div>
          </div>
        </Glass>

        <Glass glow={Math.max(lit(tiles.run, sEvidence), paused) * 0.8} color={paused > 0.5 ? K.amber : K.sky} style={tileStyle(tiles.run)}>
          <TileTitle eyebrow="04 · Run" title="One attempt." color={K.sky} icon={Play} />
          <div style={{ position: "absolute", left: 28, right: 28, bottom: 26 }}>
            <Mono size={15} color={K.sky}>run 7f3a · attempt 2</Mono>
            <div style={{ marginTop: 12, display: "flex", alignItems: "center", gap: 10 }}>
              {paused > 0.5 ? <Pill status="paused" size={13} /> : (<><Spinner t={t} size={18} color={K.sky} /><span style={{ fontFamily: SANS, fontSize: 16, color: K.muted }}>running · finance agent</span></>)}
            </div>
          </div>
        </Glass>

        <Glass glow={lit(tiles.evidence, sMemory) * 0.7} color={K.amber} style={tileStyle(tiles.evidence)}>
          <div style={{ width: 330 }}><TileTitle eyebrow="05 · Evidence" title="Evidence and authority stay attached." color={K.amber} icon={Receipt} /></div>
          <div style={{ position: "absolute", left: 390, right: 28, top: 28, bottom: 28, display: "grid", gridTemplateColumns: "1fr 1fr 1fr", gap: 18 }}>
            {[
              { icon: Activity, label: "Events", lines: ["task.claimed", "tool.requested", "approval.requested"], color: K.sky },
              { icon: FileText, label: "Artifacts", lines: ["reconciliation.xlsx", "invoice-2291.pdf"], color: K.amber },
              { icon: Receipt, label: "Receipts", lines: ["approval receipt", "sha256 · 9c1e…4a"], color: K.pink },
            ].map((column, index) => (
              <div key={column.label} style={{ padding: "12px 16px", borderRadius: 14, border: `1px solid ${K.border}`, background: "rgba(255,255,255,.02)", ...appear(t, fps, tiles.evidence.at + 12 + index * 14, 14) }}>
                <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                  <Icon icon={column.icon} size={16} color={column.color} />
                  <span style={{ fontFamily: SANS, fontSize: 16, fontWeight: 600, color: K.fg }}>{column.label}</span>
                </div>
                {column.lines.map((line) => <div key={line} style={{ marginTop: 5 }}><Mono size={13.5}>{line}</Mono></div>)}
              </div>
            ))}
          </div>
        </Glass>

        <Glass glow={lit(tiles.memory, sPolicy) * 0.8} color={K.violet} style={tileStyle(tiles.memory)}>
          <TileTitle eyebrow="06 · Memory" title="Restores context." color={K.violet} icon={Brain} />
          <div style={{ position: "absolute", left: 28, right: 28, bottom: 26 }}>
            <div style={{ display: "inline-flex", alignItems: "center", gap: 8, padding: "8px 14px", borderRadius: 999, border: `1px solid ${K.violet}90`, background: `${K.violet}18`, fontFamily: SANS, fontSize: 17, color: K.fg }}>
              <Icon icon={Brain} size={16} color={K.violet} /> Northwind terms: net-30
            </div>
            <div style={{ marginTop: 8 }}><Mono size={13.5}>recalled from 3 earlier runs</Mono></div>
          </div>
        </Glass>

        <Glass glow={eq(t, tiles.policy.at, 12) * 0.9} color={K.amber} style={tileStyle(tiles.policy)}>
          <TileTitle eyebrow="07 · Policy" title="Gates actions that need a person." color={K.amber} icon={ShieldAlert} />
          <div style={{ position: "absolute", left: 28, right: 28, bottom: 24, display: "flex", alignItems: "center", gap: 14, padding: "14px 18px", borderRadius: 14, border: `1px solid ${K.amber}70`, background: `${K.amber}10`, ...appear(t, fps, tiles.policy.at + 24, 12) }}>
            <Icon icon={Lock} size={20} color={K.amber} />
            <span style={{ fontFamily: SANS, fontSize: 18, color: K.fg }}>Pay $4,200 to Northwind</span>
            <Mono size={13}>over $1,000 · needs approval</Mono>
            <div style={{ marginLeft: "auto", display: "flex", gap: 8 }}>
              <div style={{ padding: "7px 14px", borderRadius: 9, background: K.fg, color: K.black, fontFamily: SANS, fontSize: 15, fontWeight: 600 }}>Approve</div>
              <div style={{ padding: "7px 14px", borderRadius: 9, border: `1px solid ${K.borderHi}`, color: K.muted, fontFamily: SANS, fontSize: 15 }}>Decline</div>
            </div>
          </div>
        </Glass>
      </ZoomCamera>
    </>
  );
}

/* ============================== 05 · QUERY (build log) ============================== */

export function KQuery({ t, dur, beats }: SceneProps) {
  const [, sPlan, sPrepare] = beats;
  const winIn = eq(t, 112, 40);
  const steps = [
    { at: 128, label: "Bind caller + company", file: "stream/route.ts" },
    { at: sPlan, label: "Plan the turn", file: "agent-chat-server.ts" },
    { at: sPrepare, label: "Prepare context + dispatch", file: "agent-chat-stream-server.ts" },
    { at: sPrepare + 60, label: "Execute admitted worker", file: "src/company_os/http_worker.rs" },
    { at: sPrepare + 112, label: "Stream updates to chat", file: "operator stream" },
  ];
  const logs: { at: number; tag: string; text: string; color: string; strong?: boolean }[] = [
    { at: steps[0].at + 10, tag: "bind", text: "caller=operator  company=acme-studio", color: K.sky },
    { at: steps[0].at + 24, tag: "bind", text: "scope bound before work enters the runtime", color: K.sky },
    { at: steps[1].at + 8, tag: "plan", text: "route=worker  agent=finance", color: K.violet },
    { at: steps[2].at + 8, tag: "prepare", text: "task=#482  events=14  memories=3", color: K.amber },
    { at: steps[2].at + 24, tag: "prepare", text: "dispatch created  run=7f3a", color: K.amber },
    { at: steps[3].at + 8, tag: "execute", text: "admitted  surface=external-worker", color: K.mint },
    { at: steps[4].at + 8, tag: "stream", text: "→ chat  run 7f3a started", color: K.pink },
    { at: steps[4].at + 26, tag: "stream", text: "→ chat  waiting on approval · Lena K.", color: K.pink, strong: true },
  ];
  const track = [
    { f: 0, x: 960, y: 540, s: 1 },
    { f: sPrepare, x: 960, y: 540, s: 1 },
    { f: sPrepare + 40, x: 1100, y: 550, s: 1.07 },
    { f: dur, x: 1110, y: 555, s: 1.08 },
  ];
  return (
    <>
      <div style={{ position: "absolute", left: 0, right: 0, top: 330 }}>
        <MaskWords text={"Why is task #482\nblocked?"} t={t} start={4} size={128} align="center" gradientWords={["#482"]} exitAt={104} />
      </div>
      <ZoomCamera t={t} track={track}>
        <div style={{ position: "absolute", left: 180, top: 150, width: 1560, height: 760, opacity: winIn }}>
          <Tilt rx={(1 - winIn) * 22} ry={0} z={(1 - winIn) * -300} perspective={2000}>
            <div style={{ position: "absolute", inset: 0, borderRadius: 14, overflow: "hidden", background: K.bg1, border: `1px solid ${K.border}`, boxShadow: "0 40px 120px rgba(0,0,0,.7)" }}>
              <div style={{ height: 52, display: "flex", alignItems: "center", gap: 14, padding: "0 22px", borderBottom: `1px solid ${K.border}`, background: K.bg2 }}>
                <div style={{ width: 10, height: 10, borderRadius: "50%", background: t > steps[4].at + 26 ? K.amber : K.sky, boxShadow: `0 0 12px ${K.sky}` }} />
                <span style={{ fontFamily: SANS, fontSize: 18, fontWeight: 600, color: K.fg }}>Turn · “Why is task #482 blocked?”</span>
                <span style={{ marginLeft: "auto" }}><Mono size={14} color={K.dim}>example turn · illustrative log</Mono></span>
              </div>
              <div style={{ position: "absolute", top: 52, bottom: 0, left: 0, width: 520, borderRight: `1px solid ${K.border}`, padding: "18px 22px" }}>
                {steps.map((step, index) => {
                  const next = steps[index + 1]?.at ?? step.at + 34;
                  const on = eq(t, step.at, 8);
                  return (
                    <div key={step.label} style={{ display: "flex", alignItems: "center", gap: 14, height: 118, borderBottom: index < 4 ? `1px solid ${K.border}` : "none", opacity: 0.35 + on * 0.65 }}>
                      <StepState t={t} start={step.at} doneAt={next} color={K.mint} size={24} />
                      <div>
                        <div style={{ fontFamily: SANS, fontSize: 22, fontWeight: 500, color: K.fg }}>{step.label}</div>
                        <Mono size={14} color={K.dim}>{step.file}</Mono>
                      </div>
                    </div>
                  );
                })}
              </div>
              <div style={{ position: "absolute", top: 52, bottom: 0, left: 520, right: 0, padding: "22px 30px", background: K.black }}>
                {logs.filter((log) => t >= log.at).map((log) => (
                  <div key={log.text} style={{ display: "flex", gap: 18, height: 44, alignItems: "center", opacity: eq(t, log.at, 6), transform: `translateY(${(1 - eq(t, log.at, 8)) * 8}px)` }}>
                    <Mono size={18} color={log.color} style={{ width: 110 }}>{`[${log.tag}]`}</Mono>
                    <Mono size={18} color={log.strong ? K.fg : K.muted} style={log.strong ? { fontWeight: 500 } : undefined}>{log.text}</Mono>
                  </div>
                ))}
                <div style={{ display: "flex", gap: 18, height: 44, alignItems: "center", opacity: winIn }}>
                  <Mono size={18} color={K.dim} style={{ width: 110 }}>{"›"}</Mono>
                  <span style={{ display: "inline-block", width: 11, height: 22, background: K.fg, opacity: Math.floor(t / 14) % 2 ? 0 : 0.8 }} />
                </div>
              </div>
            </div>
          </Tilt>
        </div>
      </ZoomCamera>
    </>
  );
}

/* ============================== 06 · SOURCE TRACE (tilted editor) ============================== */

export function KTrace({ t, fps, dur, beats }: SceneProps) {
  const [, sAdmit, sSession, sTools, sCancel, sHonest] = beats;
  const rows = [
    { at: sAdmit, file: "http_worker.rs", line: 1721, code: "lock_task_admission_scope_tx(&mut tx, company_id, task_id)", color: K.sky },
    { at: sAdmit + 52, file: "http_worker.rs", line: 2253, code: "record_native_worker_tx(...)", color: K.amber },
    { at: sSession, file: "coding_worker_runtime.rs", line: 2168, code: "impl TurnExecutor for CodingWorkerTurnExecutor", color: K.mint },
    { at: sSession + 30, file: "coding_worker_runtime.rs", line: 2365, code: "RuntimeSession::new(RuntimeSurface::ExternalWorker, …)", color: K.pink },
  ];
  const active = rows.reduce((found, row, index) => (t >= row.at ? index : found), -1);
  const seq = [
    { at: sAdmit, label: "Admit", desc: "task scope + authority", icon: ShieldCheck, color: K.sky },
    { at: sSession, label: "Session", desc: "external worker starts", icon: Bot, color: K.mint },
    { at: sTools, label: "Tool cycle", desc: "through the governed bridge", icon: Layers, color: K.amber },
    { at: sCancel, label: "Settle", desc: "result returns to the ledger", icon: Receipt, color: K.pink },
  ];
  const settle = eq(t, 0, 60);
  const rowY = (index: number) => 330 + index * 128;
  const track = [
    { f: 0, x: 960, y: 540, s: 1 },
    { f: sAdmit - 6, x: 960, y: 540, s: 1 },
    { f: sAdmit + 18, x: 700, y: rowY(0) + 28, s: 1.22 },
    { f: sSession - 2, x: 700, y: rowY(0) + 28, s: 1.22 },
    { f: sSession + 18, x: 700, y: rowY(2) + 28, s: 1.22 },
    { f: sTools - 2, x: 700, y: rowY(2) + 28, s: 1.22 },
    { f: sTools + 18, x: 1480, y: 520, s: 1.18 },
    { f: sCancel - 2, x: 1480, y: 520, s: 1.18 },
    { f: sCancel + 18, x: 1480, y: 700, s: 1.18 },
    { f: sHonest - 4, x: 1480, y: 700, s: 1.22 },
    { f: sHonest + 22, x: 960, y: 540, s: 1 },
    { f: dur, x: 960, y: 540, s: 1 },
  ];
  const honest = eq(t, sHonest + 10, 18);
  return (
    <>
      <ZoomCamera t={t} track={track}>
        <div style={{ position: "absolute", left: 140, top: 100 }}>
          <MaskWords text="Follow the turn." t={t} start={0} size={84} />
        </div>
        <div style={{ position: "absolute", left: 140, top: 230, width: 1080, height: 660 }}>
          <Tilt rx={(1 - settle) * 10} ry={(1 - settle) * 18 + 4} perspective={2600}>
            <div style={{ position: "absolute", inset: 0, borderRadius: 8, overflow: "hidden", background: "#0d0d0f", border: `1px solid ${K.border}`, boxShadow: "0 40px 110px rgba(0,0,0,.7)" }}>
              <div style={{ height: 44, display: "flex", alignItems: "center", background: K.bg2, borderBottom: `1px solid ${K.border}`, padding: "0 10px" }}>
                {["http_worker.rs", "coding_worker_runtime.rs"].map((tab, index) => {
                  const on = (active >= 2 ? 1 : 0) === index;
                  return (
                    <div key={tab} style={{ height: "100%", display: "flex", alignItems: "center", padding: "0 18px", borderBottom: on ? `2px solid ${K.mint}` : "2px solid transparent", background: on ? "#0d0d0f" : "transparent" }}>
                      <Mono size={14} color={on ? K.fg : K.dim}>{tab}</Mono>
                    </div>
                  );
                })}
                <span style={{ marginLeft: "auto" }}><Mono size={13} color={K.amber}>source walkthrough</Mono></span>
              </div>
              {rows.map((row, index) => {
                const on = index === active;
                return (
                  <div key={row.code} style={{ position: "absolute", left: 0, right: 0, top: rowY(index) - 230 - 30, height: 116, padding: "20px 28px", background: on ? `${row.color}14` : "transparent", boxShadow: on ? `inset 3px 0 0 ${row.color}` : "none", opacity: index <= active ? (on ? 1 : 0.45) : 0.18 }}>
                    <Mono size={14} color={row.color}>{`src/company_os/${row.file}`}</Mono>
                    <div style={{ marginTop: 12, display: "flex", gap: 24 }}>
                      <Mono size={21} color={K.dim}>{row.line}</Mono>
                      <Mono size={21} color={K.fg}>{row.code}</Mono>
                    </div>
                  </div>
                );
              })}
            </div>
          </Tilt>
        </div>

        <div style={{ position: "absolute", left: 1270, top: 230, width: 510 }}>
          {seq.map((item, index) => {
            const on = eq(t, item.at, 10);
            const next = seq[index + 1]?.at ?? sHonest;
            return (
              <Glass key={item.label} glow={Math.min(on, 1 - eq(t, next, 12)) * 0.8} color={item.color} style={{ marginBottom: 16, padding: "18px 22px", opacity: 0.3 + on * 0.7, ...appear(t, fps, 10 + index * 6, 16) }}>
                <div style={{ display: "flex", alignItems: "center", gap: 14 }}>
                  <StepState t={t} start={item.at} doneAt={next} color={item.color} size={24} />
                  <Icon icon={item.icon} size={20} color={item.color} />
                  <span style={{ fontFamily: SANS, fontSize: 24, fontWeight: 600, color: K.fg }}>{item.label}</span>
                </div>
                <div style={{ marginTop: 6, marginLeft: 38, fontFamily: SANS, fontSize: 18, color: K.muted }}>{item.desc}</div>
                {index === 2 ? (
                  <div style={{ marginTop: 10, marginLeft: 38, display: "flex", flexDirection: "column", gap: 6 }}>
                    {["tool request → bridge", "policy decision recorded", "event appended"].map((line, lineIndex) => (
                      <div key={line} style={{ opacity: eq(t, sTools + 20 + lineIndex * 36, 10) }}><Mono size={14}>{`· ${line}`}</Mono></div>
                    ))}
                  </div>
                ) : null}
              </Glass>
            );
          })}
          <div style={{ position: "relative", display: "inline-flex", alignItems: "center", gap: 10, padding: "12px 18px", borderRadius: 12, border: `1px solid ${K.red}90`, color: K.red, fontFamily: SANS, fontSize: 18, fontWeight: 600, boxShadow: `0 0 ${36 * Math.min(eq(t, sCancel, 10), 1 - eq(t, sHonest, 12)) * (0.6 + 0.4 * Math.sin(t / 5))}px ${K.red}70`, ...appear(t, fps, 30, 12) }}>
            <Icon icon={Ban} size={18} color={K.red} /> Cancel run
            <Mono size={13} color={K.dim} style={{ marginLeft: 8 }}>available until settle</Mono>
          </div>
        </div>
      </ZoomCamera>
      <div style={{ position: "absolute", left: 0, right: 0, top: 470, display: "flex", justifyContent: "center", opacity: honest, transform: `scale(${0.94 + honest * 0.06})` }}>
        <Glass glow={0.8} color={K.amber} style={{ padding: "22px 36px", display: "flex", alignItems: "center", gap: 16 }}>
          <Icon icon={FileText} size={26} color={K.amber} />
          <span style={{ fontFamily: SANS, fontSize: 34, fontWeight: 600, letterSpacing: "-0.03em", color: K.fg }}>Source walkthrough</span>
          <span style={{ fontFamily: SANS, fontSize: 28, color: K.muted }}>· not a live run capture</span>
        </Glass>
      </div>
    </>
  );
}
