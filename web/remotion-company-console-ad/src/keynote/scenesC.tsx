import React from "react";
import { Activity, BookOpen, Bot, Brain, ChartBar, CircleCheck, CircleDot, Database, FileText, Gauge, Inbox, ListTree, Play, Plug, Receipt, RotateCcw, ShieldCheck, UserCheck, Users } from "lucide-react";
import { Avatar, Icon, Pill, Spinner, typed, type SceneProps } from "../explainer/primitives";
import { AURORA, Browser, Eyebrow, Glass, K, MONO_K, MaskWords, SANS, SmoothCursor, Tilt, Wallpaper, ZoomCamera, appear, eq } from "./kit";

const Mono: React.FC<{ children: React.ReactNode; size?: number; color?: string; style?: React.CSSProperties }> = ({ children, size = 15, color = K.muted, style }) => (
  <span style={{ fontFamily: MONO_K, fontSize: size, color, letterSpacing: "-0.01em", ...style }}>{children}</span>
);

/* ============================== 07 · JOIN ORDER ============================== */

export function KJoins({ t, fps, beats }: SceneProps) {
  const [, sTrees, sPlanner, sHonest] = beats;
  const sql = [
    { kw: "FROM", code: "agent_runs ar", color: K.amber },
    { kw: "JOIN", code: "tasks t", color: K.sky },
    { kw: "  ON", code: "t.id = ar.task_id", color: K.mint },
    { kw: " AND", code: "t.company_id = ar.company_id", color: K.violet },
  ];
  const dock = eq(t, sTrees - 8, 30);
  const superK = Math.min(eq(t, sPlanner, 14), 1 - eq(t, sHonest - 16, 14));
  const plans = [
    { x: 330, label: "A · tasks first", first: "tasks", second: "agent_runs", color: K.sky, at: sTrees + 16 },
    { x: 1010, label: "B · runs first", first: "agent_runs", second: "tasks", color: K.amber, at: sTrees + 50 },
  ];
  const factors = [
    { icon: ChartBar, label: "Row estimates", at: sTrees + 110 },
    { icon: ListTree, label: "Indexes", at: sTrees + 140 },
    { icon: Gauge, label: "Cost", at: sTrees + 170 },
  ];
  const stamp = eq(t, sHonest, 16);
  return (
    <>
      <div style={{ position: "absolute", left: 0, right: 0, top: 0, opacity: 1 - superK * 0.8, filter: superK > 0.05 ? `blur(${superK * 8}px)` : undefined }}>
        <div
          style={{
            position: "absolute",
            left: 520,
            top: 300,
            transformOrigin: "0 0",
            transform: `translate(${dock * -330}px, ${dock * -190}px) scale(${1 - dock * 0.52})`,
          }}
        >
          <Eyebrow style={{ marginBottom: 22 }}>src/company_os/http_ops.rs · 3325</Eyebrow>
          {sql.map((line, index) => {
            const start = 8 + index * 18;
            const mark = index >= 2 ? eq(t, 70 + (index - 2) * 40, 18) : 0;
            return (
              <div key={line.kw} style={{ position: "relative", display: "flex", gap: 30, height: 78, alignItems: "center", fontFamily: MONO_K, fontSize: 52, whiteSpace: "pre" }}>
                <span style={{ color: line.color, width: 150 }}>{typed(line.kw, t, start, 1.2)}</span>
                <span style={{ color: index < 2 ? K.fg : K.muted }}>{typed(line.code, t, start + 4, 1.4)}</span>
                {index >= 2 ? (
                  <>
                    <div style={{ position: "absolute", left: 180, bottom: 6, height: 3, width: `${mark * (line.code.length * 31)}px`, background: line.color, borderRadius: 2 }} />
                    <div style={{ marginLeft: 26, opacity: mark * (1 - dock), padding: "6px 16px", borderRadius: 999, border: `1px solid ${line.color}`, fontFamily: SANS, fontSize: 24, color: line.color }}>
                      {index === 2 ? "task match" : "company scope"}
                    </div>
                  </>
                ) : null}
              </div>
            );
          })}
        </div>

        {plans.map((plan) => {
          const flip = eq(t, plan.at, 30);
          return (
            <div key={plan.label} style={{ position: "absolute", left: plan.x, top: 330, width: 580, height: 360, perspective: 1600, opacity: flip }}>
              <Glass style={{ position: "absolute", inset: 0, transform: `rotateY(${(1 - flip) * 80}deg)`, transformOrigin: "left center" }} glow={Math.min(eq(t, plan.at + 20, 12), 1 - eq(t, sPlanner, 12)) * 0.6} color={plan.color}>
                <Eyebrow color={plan.color} style={{ position: "absolute", left: 28, top: 24 }}>{plan.label}</Eyebrow>
                <svg width="580" height="360" style={{ position: "absolute", inset: 0 }}>
                  {[160, 420].map((cx, index) => (
                    <path key={cx} d={`M290 150 C 290 190, ${cx} 190, ${cx} 232`} stroke={index === 0 ? plan.color : K.borderHi} strokeWidth="2.5" fill="none" pathLength={1} strokeDasharray="1" strokeDashoffset={1 - eq(t, plan.at + 18 + index * 8, 16)} />
                  ))}
                </svg>
                <TreeNode x={200} y={84} w={180} label="Join" sub="inner" color={K.fg} />
                <TreeNode x={50} y={232} w={220} label={plan.first} sub="read first" color={plan.color} strong />
                <TreeNode x={310} y={232} w={220} label={plan.second} sub="then match" color={K.muted} />
              </Glass>
            </div>
          );
        })}

        <div style={{ position: "absolute", left: 0, right: 0, top: 740, display: "flex", justifyContent: "center", gap: 16 }}>
          {factors.map((factor) => (
            <div key={factor.label} style={{ display: "flex", alignItems: "center", gap: 10, padding: "12px 22px", borderRadius: 999, border: `1px solid ${K.borderHi}`, background: K.bg2, fontFamily: SANS, fontSize: 22, color: K.fg, ...appear(t, fps, factor.at, 16) }}>
              <Icon icon={factor.icon} size={20} color={K.sky} />
              {factor.label}
            </div>
          ))}
        </div>

        <div style={{ position: "absolute", left: 310, top: 310, width: 1300, height: 400, borderRadius: 30, border: `2px dashed ${K.amber}`, opacity: stamp, pointerEvents: "none" }}>
          <div style={{ position: "absolute", left: "50%", top: -24, transform: "translateX(-50%)", padding: "10px 22px", borderRadius: 999, background: K.black, border: `1px solid ${K.amber}`, whiteSpace: "nowrap" }}>
            <Eyebrow color={K.amber}>Illustrative trees · not EXPLAIN output</Eyebrow>
          </div>
        </div>
      </div>

      <div style={{ position: "absolute", left: 0, right: 0, top: 350, textAlign: "center" }}>
        <MaskWords text={"PostgreSQL picks the order."} t={t} start={sPlanner + 4} size={104} align="center" gradientWords={["PostgreSQL"]} exitAt={sHonest - 16} />
        <div style={{ marginTop: 26, display: "flex", justifyContent: "center", alignItems: "center", gap: 18, opacity: superK }}>
          <div style={{ display: "flex", alignItems: "center", gap: 10, padding: "10px 20px", borderRadius: 999, border: `1px solid ${K.border}`, fontFamily: SANS, fontSize: 22, color: K.dim }}>Company OS · sends the scoped query</div>
          <span style={{ color: K.dim, fontSize: 26 }}>→</span>
          <div style={{ display: "flex", alignItems: "center", gap: 10, padding: "10px 20px", borderRadius: 999, border: `1px solid ${K.mint}`, background: `${K.mint}14`, fontFamily: SANS, fontSize: 22, color: K.fg }}>
            <Icon icon={Database} size={20} color={K.mint} /> Planner chooses the physical plan
          </div>
        </div>
      </div>
    </>
  );
}

const TreeNode: React.FC<{ x: number; y: number; w: number; label: string; sub: string; color: string; strong?: boolean }> = ({ x, y, w, label, sub, color, strong }) => (
  <div style={{ position: "absolute", left: x, top: y, width: w, padding: "12px 14px", borderRadius: 14, textAlign: "center", border: `1px solid ${strong ? color : K.border}`, background: strong ? `${color}1a` : "rgba(255,255,255,.03)" }}>
    <div style={{ fontFamily: MONO_K, fontSize: 24, color: strong ? K.fg : color }}>{label}</div>
    <div style={{ marginTop: 4, fontFamily: SANS, fontSize: 15, color: K.dim }}>{sub}</div>
  </div>
);

/* ============================== 08 · DURABLE RECORD ============================== */

const ORIGIN = { x: 446, y: 230 };

export function KDurable({ t, fps, dur, beats }: SceneProps) {
  const [, sRecord, sAct] = beats;
  const settle = eq(t, 0, 44);
  const seeAt = sAct;
  const recoverAt = sAct + 60;
  const chooseAt = sAct + 116;
  const clickAt = chooseAt + 42;
  const stage = (x: number, y: number) => ({ x: ORIGIN.x + x, y: ORIGIN.y + y });
  const track = [
    { f: 0, x: 960, y: 540, s: 1 },
    { f: seeAt - 4, x: 960, y: 540, s: 1 },
    { f: seeAt + 22, ...stage(320, 390), s: 1.24 },
    { f: recoverAt - 2, ...stage(320, 390), s: 1.24 },
    { f: recoverAt + 20, ...stage(924, 260), s: 1.26 },
    { f: chooseAt - 2, ...stage(924, 260), s: 1.26 },
    { f: chooseAt + 20, ...stage(924, 470), s: 1.26 },
    { f: dur, ...stage(924, 470), s: 1.28 },
  ];
  const approve = stage(668 + 105, 420 + 26);
  const events = [
    ["14:02", "Task claimed by finance agent", K.sky],
    ["14:02", "Memory recalled · Northwind terms", K.violet],
    ["14:03", "Invoice matched to PO-2291", K.mint],
    ["14:03", "Tool call via governed bridge", K.amber],
    ["14:04", "Approval requested from Lena K.", K.amber],
    ["14:04", "Run paused · needs a person", K.pink],
    ["14:05", "Worker finished · record kept", K.dim],
  ] as const;
  const workerDone = eq(t, 16, 6);
  return (
    <ZoomCamera t={t} track={track}>
      <div style={{ position: "absolute", left: 210, top: 150, width: 1500, height: 800 }}>
        <Tilt rx={(1 - settle) * 10} ry={(1 - settle) * 16} z={(1 - settle) * -140}>
          <Wallpaper w={1500} h={800} kind="mint" pad={36}>
            <Browser url="company-os.local/workspace/runs/7f3a" sweep={eq(t, sRecord, 40)}>
              <div style={{ position: "absolute", inset: 0, display: "flex", fontFamily: SANS }}>
                <div style={{ width: 200, borderRight: `1px solid ${K.border}`, padding: "18px 12px", display: "flex", flexDirection: "column", gap: 4, background: K.bg1 }}>
                  {[[Inbox, "Inbox"], [CircleDot, "Tasks"], [Play, "Runs"], [UserCheck, "Approvals"], [Brain, "Memory"], [Receipt, "Receipts"]].map(([glyph, label], index) => (
                    <div key={label as string} style={{ display: "flex", alignItems: "center", gap: 10, padding: "9px 12px", borderRadius: 8, background: index === 2 ? "rgba(255,255,255,.07)" : "transparent", color: index === 2 ? K.fg : K.dim, fontSize: 16 }}>
                      <Icon icon={glyph as typeof Inbox} size={16} color={index === 2 ? K.mint : K.dim} />
                      {label as string}
                    </div>
                  ))}
                </div>
                <div style={{ flex: 1, position: "relative", background: K.black }}>
                  <div style={{ position: "absolute", left: 24, top: 18, right: 24, display: "flex", alignItems: "center", gap: 12 }}>
                    <Mono size={18} color={K.mint}>#482</Mono>
                    <span style={{ fontSize: 26, fontWeight: 600, letterSpacing: "-0.03em", color: K.fg }}>Pay Northwind invoice</span>
                    <Pill status="waiting" size={13} />
                    <span style={{ marginLeft: "auto", display: "flex", alignItems: "center", gap: 8, fontSize: 15, color: workerDone > 0.5 ? K.dim : K.sky }}>
                      {workerDone > 0.5 ? <Icon icon={Bot} size={16} color={K.dim} /> : <Spinner t={t} size={16} color={K.sky} />}
                      {workerDone > 0.5 ? "Worker finished" : "Worker running"}
                    </span>
                  </div>
                  <div style={{ position: "absolute", left: 24, top: 70, right: 24, display: "flex", gap: 12, alignItems: "center" }}>
                    {[[Activity, "15 events", K.sky], [FileText, "3 artifacts", K.amber], [Receipt, "1 receipt", K.pink]].map(([glyph, label, color]) => (
                      <div key={label as string} style={{ display: "flex", alignItems: "center", gap: 8, padding: "8px 14px", borderRadius: 10, border: `1px solid ${K.border}`, fontSize: 15, color: K.fg }}>
                        <Icon icon={glyph as typeof Inbox} size={15} color={color as string} /> {label as string}
                      </div>
                    ))}
                    <div style={{ marginLeft: "auto", display: "flex", alignItems: "center", gap: 8, padding: "8px 14px", borderRadius: 999, border: `1px solid ${K.mint}`, background: `${K.mint}14`, fontSize: 15, color: K.fg, boxShadow: `0 0 ${34 * Math.min(eq(t, sRecord, 10), 1 - eq(t, sAct + 30, 14))}px ${K.mint}80`, ...appear(t, fps, sRecord, 10) }}>
                      <Icon icon={ShieldCheck} size={15} color={K.mint} /> Record kept after the worker exits
                    </div>
                  </div>
                  <Section x={24} y={130} w={590} h={520} n={1} label="See what happened" color={K.sky} t={t} at={seeAt}>
                    {events.map(([time, text, color], index) => (
                      <div key={text} style={{ display: "flex", alignItems: "center", gap: 12, height: 56, borderTop: `1px solid ${K.border}`, ...appear(t, fps, 10 + index * 4, 8) }}>
                        <Mono size={13} color={K.dim}>{time}</Mono>
                        <div style={{ width: 7, height: 7, borderRadius: "50%", background: color }} />
                        <span style={{ fontSize: 16, color: K.fg }}>{text}</span>
                      </div>
                    ))}
                  </Section>
                  <Section x={644} y={130} w={560} h={200} n={2} label="Recover the context" color={K.violet} t={t} at={recoverAt}>
                    <div style={{ display: "flex", flexWrap: "wrap", gap: 10, marginTop: 6 }}>
                      {["Northwind terms: net-30", "Invoice matches PO-2291", "Last approval: Omar D."].map((item, index) => (
                        <div key={item} style={{ display: "flex", alignItems: "center", gap: 8, padding: "8px 14px", borderRadius: 999, border: `1px solid ${K.violet}80`, background: `${K.violet}14`, fontSize: 15, color: K.fg, ...appear(t, fps, recoverAt + 8 + index * 8, 10) }}>
                          <Icon icon={Brain} size={15} color={K.violet} /> {item}
                        </div>
                      ))}
                    </div>
                  </Section>
                  <Section x={644} y={350} w={560} h={300} n={3} label="Choose the next move" color={K.mint} t={t} at={chooseAt}>
                    <div style={{ display: "flex", gap: 12, marginTop: 14 }}>
                      <div style={{ display: "flex", alignItems: "center", gap: 8, height: 52, padding: "0 20px", borderRadius: 12, background: K.fg, color: K.black, fontSize: 17, fontWeight: 600 }}>
                        <Icon icon={UserCheck} size={17} color={K.black} /> Approve payment
                      </div>
                      <div style={{ display: "flex", alignItems: "center", gap: 8, height: 52, padding: "0 16px", borderRadius: 12, border: `1px solid ${K.borderHi}`, color: K.fg, fontSize: 17 }}>
                        <Icon icon={Users} size={17} color={K.muted} /> Reassign
                      </div>
                      <div style={{ display: "flex", alignItems: "center", gap: 8, height: 52, padding: "0 16px", borderRadius: 12, border: `1px solid ${K.borderHi}`, color: K.fg, fontSize: 17 }}>
                        <Icon icon={RotateCcw} size={17} color={K.muted} /> Resume
                      </div>
                    </div>
                    <div style={{ marginTop: 18, display: "flex", alignItems: "center", gap: 10, padding: "12px 16px", borderRadius: 12, border: `1px solid ${K.mint}70`, background: `${K.mint}12`, ...appear(t, fps, clickAt + 6, 12) }}>
                      <Avatar name="LK" color={K.violet} size={26} />
                      <span style={{ fontSize: 16, color: K.fg }}>Decision recorded on #482 · receipt issued</span>
                      <Icon icon={CircleCheck} size={18} color={K.mint} />
                    </div>
                  </Section>
                </div>
              </div>
            </Browser>
          </Wallpaper>
        </Tilt>
      </div>
      <SmoothCursor
        t={t}
        keys={[
          { f: chooseAt, x: approve.x + 260, y: approve.y + 190 },
          { f: chooseAt + 36, x: approve.x - 10, y: approve.y + 4 },
          { f: dur, x: approve.x - 6, y: approve.y + 8 },
        ]}
        clicks={[clickAt]}
        show={eq(t, chooseAt, 8)}
      />
    </ZoomCamera>
  );
}

const Section: React.FC<{ x: number; y: number; w: number; h: number; n: number; label: string; color: string; t: number; at: number; children: React.ReactNode }> = ({ x, y, w, h, n, label, color, t, at, children }) => {
  const on = eq(t, at, 12);
  return (
    <div style={{ position: "absolute", left: x, top: y, width: w, height: h, borderRadius: 14, border: `1px solid ${on > 0.5 ? color : K.border}`, background: K.bg1, padding: "16px 20px", boxShadow: `0 0 ${50 * on}px ${color}30` }}>
      <div style={{ display: "flex", alignItems: "center", gap: 10, marginBottom: 8 }}>
        <div style={{ width: 24, height: 24, borderRadius: "50%", display: "grid", placeItems: "center", background: on > 0.5 ? color : "transparent", border: `1px solid ${on > 0.5 ? color : K.borderHi}`, color: on > 0.5 ? K.black : K.dim, fontFamily: SANS, fontSize: 13, fontWeight: 700 }}>{n}</div>
        <Eyebrow color={on > 0.5 ? color : K.dim} style={{ fontSize: 13 }}>{label}</Eyebrow>
      </div>
      {children}
    </div>
  );
};

/* ============================== 09 · CLOSE ============================== */

export function KClose({ t, fps }: SceneProps) {
  const caps = [
    [Inbox, "Inbox"], [CircleDot, "Tasks"], [Bot, "Agents"], [UserCheck, "Approvals"], [Brain, "Memory"],
    [Play, "Runs"], [Receipt, "Receipts"], [Plug, "Connectors"], [BookOpen, "Playbooks"], [RotateCcw, "Recovery"],
  ] as const;
  return (
    <>
      <div style={{ position: "absolute", left: 0, right: 0, top: 300, textAlign: "center" }}>
        <div style={{ display: "inline-block", fontFamily: SANS, fontSize: 168, fontWeight: 650, letterSpacing: "-0.065em", color: K.fg, ...appear(t, fps, 0, 30) }}>
          Company <span style={{ backgroundImage: AURORA, WebkitBackgroundClip: "text", color: "transparent" }}>OS</span>
        </div>
        <div style={{ marginTop: 10, fontFamily: SANS, fontSize: 44, fontWeight: 500, letterSpacing: "-0.03em", color: K.muted, ...appear(t, fps, 16, 18) }}>Work keeps its context.</div>
      </div>
      <div style={{ position: "absolute", left: 0, right: 0, top: 690, display: "flex", justifyContent: "center", gap: 34 }}>
        {caps.map(([glyph, label], index) => (
          <div key={label} style={{ display: "flex", flexDirection: "column", alignItems: "center", gap: 10, ...appear(t, fps, 30 + index * 3, 16) }}>
            <div style={{ width: 58, height: 58, borderRadius: 16, display: "grid", placeItems: "center", border: `1px solid ${K.border}`, background: K.bg2 }}>
              <Icon icon={glyph} size={26} color={K.fg} stroke={1.6} />
            </div>
            <span style={{ fontFamily: SANS, fontSize: 15, color: K.muted }}>{label}</span>
          </div>
        ))}
      </div>
    </>
  );
}
