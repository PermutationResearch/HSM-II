import React from "react";
import { AbsoluteFill, Audio, interpolate, staticFile, useCurrentFrame } from "remotion";
import { Bot, Brain, Check, FileText, Lock, Mail, MousePointer2, Receipt, ShieldCheck } from "lucide-react";
import { Person, Status } from "../v3/kit";
import { HorizonGlow } from "../v5/acts";
import { V12_SCENES } from "./story";
import { V12_DURATION_FRAMES, V12_SCENE_FRAMES, V12_SCENE_STARTS } from "./timeline";
import { GMONO, INK7, L, NIGHT, SANS, SERIF, Sfx, Spoken, WARM, w, wordAt, wordsFor } from "./kit";

/**
 * Version XII: one request, one continuous shot. The camera never cuts away
 * from a single supplier email. It is lost in a dark pile of three hundred,
 * lifted out on the horizon glow, and in the warm world it becomes owned,
 * evidenced, approved, receipted and remembered work, before the camera pulls
 * back to show every request moving the same way.
 *
 * Rules carried from V3-V11: ink and grey type only (colour on status dots and
 * the horizon light), no grids, no cartoon props, no empty frames, phrases held
 * long enough to read, and no phrase ever changes background mid-sentence.
 */

const S = V12_SCENE_STARTS;
const ID = Object.fromEntries(V12_SCENES.map((scene, index) => [scene.id, index])) as Record<(typeof V12_SCENES)[number]["id"], number>;
/** Absolute frame at which a word in a scene is spoken (estimated inside the measured sentence). */
const at = (scene: keyof typeof ID, word: string) => S[ID[scene]] + wordAt(ID[scene], word);
const sceneAt = (frame: number) => {
  let index = 0;
  for (let i = 0; i < S.length; i += 1) if (frame >= S[i]) index = i;
  return index;
};
const clamp01 = (v: number) => Math.max(0, Math.min(1, v));
const ease = (k: number) => (k < 0.5 ? 8 * k ** 4 : 1 - (-2 * k + 2) ** 4 / 2);
const hash = (n: number) => { const x = Math.sin(n * 127.1 + 311.7) * 43758.5453; return x - Math.floor(x); };

/* ------------------------------ the camera on the card ------------------------------ */

type Pose = { x: number; y: number; s: number; o: number; b: number };
const TURN = S[ID.turn];
const KEYS: [number, Pose][] = [
  [0, { x: 960, y: 290, s: 1.12, o: 0, b: 10 }],
  [16, { x: 960, y: 290, s: 1.12, o: 1, b: 0 }],
  [S[ID.inbox] + 4, { x: 960, y: 290, s: 1.12, o: 1, b: 0 }],
  [S[ID.inbox] + 44, { x: 960, y: 380, s: 0.56, o: 1, b: 0 }],
  [at("lost", "forgotten") - 2, { x: 960, y: 380, s: 0.56, o: 1, b: 0 }],
  [at("lost", "forgotten") + 24, { x: 1240, y: 540, s: 0.4, o: 0.4, b: 2.5 }],
  [TURN + 14, { x: 1240, y: 540, s: 0.4, o: 0.4, b: 2.5 }],
  [TURN + 48, { x: 960, y: 200, s: 1.2, o: 1, b: 0 }],
  // The card is large while it is short, and scales down as the agent's work fills it.
  [S[ID.agent] + 8, { x: 960, y: 200, s: 1.2, o: 1, b: 0 }],
  [at("agent", "evidence") + 6, { x: 960, y: 150, s: 1.04, o: 1, b: 0 }],
  [S[ID.decide], { x: 960, y: 150, s: 1.04, o: 1, b: 0 }],
  [S[ID.decide] + 24, { x: 640, y: 140, s: 0.94, o: 1, b: 0 }],
  [S[ID.flow], { x: 640, y: 140, s: 0.94, o: 1, b: 0 }],
  [S[ID.flow] + 36, { x: 960, y: 290, s: 0.42, o: 1, b: 0 }],
  [S[ID.end], { x: 960, y: 290, s: 0.42, o: 1, b: 0 }],
  [S[ID.end] + 14, { x: 960, y: 290, s: 0.42, o: 0, b: 4 }],
];
function poseAt(frame: number): Pose {
  let i = 0;
  while (i < KEYS.length - 2 && frame >= KEYS[i + 1][0]) i += 1;
  const [f0, a] = KEYS[i];
  const [f1, b] = KEYS[i + 1];
  const k = ease(clamp01((frame - f0) / Math.max(1, f1 - f0)));
  const mix = (p: number, q: number) => p + (q - p) * k;
  return { x: mix(a.x, b.x), y: mix(a.y, b.y), s: mix(a.s, b.s), o: mix(a.o, b.o), b: mix(a.b, b.b) };
}

/* ------------------------------ backdrops ------------------------------ */

const Backdrop: React.FC<{ f: number }> = ({ f }) => {
  const rise = interpolate(f, [TURN, TURN + 30], [0, 280], { extrapolateLeft: "clamp", extrapolateRight: "clamp" });
  const warm = clamp01((f - (TURN + 24)) / 20);
  const pose = poseAt(f);
  return (
    <>
      <AbsoluteFill style={{ background: NIGHT }} />
      {f < TURN + 4 ? (
        <AbsoluteFill style={{ background: `radial-gradient(40% 36% at ${pose.x / 19.2}% ${(pose.y + 170 * pose.s) / 10.8}%, rgba(255,255,255,.07), rgba(0,0,0,0) 70%)` }} />
      ) : null}
      {f >= TURN && warm < 1 ? <HorizonGlow rise={rise} strength={clamp01((f - TURN) / 18)} /> : null}
      <AbsoluteFill style={{ background: `radial-gradient(70% 60% at 50% 40%, #faf9f6 0%, ${WARM} 70%)`, opacity: warm }} />
    </>
  );
};

/* ------------------------------ the pile of three hundred ------------------------------ */

const SUBJECTS = ["RE: payroll question", "Contract renewal", "Fwd: vendor call notes", "New customer request", "RE: RE: Q3 budget", "Delivery delayed", "Invoice 2240", "Meeting moved to 3pm", "RE: onboarding docs", "Quote request", "Fwd: insurance renewal", "Password reset"];

const Pile: React.FC<{ f: number }> = ({ f }) => {
  const appear = clamp01((f - (S[ID.inbox] + 6)) / 34);
  const gone = clamp01((f - (TURN + 6)) / 22);
  const shuffle = clamp01((f - at("lost", "forwarded")) / 40);
  if (appear <= 0 || gone >= 1) return null;
  return (
    <AbsoluteFill style={{ opacity: appear * (1 - gone) }}>
      {Array.from({ length: 150 }, (_, i) => {
        const depth = hash(i * 3.1);
        const bx = hash(i * 7.3) * 2100 - 90;
        const by = hash(i * 1.7) * 1000 - 20;
        const drift = (f - S[ID.inbox]) * (0.25 + depth * 0.5) * (1 + shuffle * 3);
        const x = ((bx + drift * (i % 2 ? 1 : -1)) % 2200 + 2200) % 2200 - 150;
        const y = by + Math.sin((f + i * 40) / 60) * 10 * (1 + shuffle * 2);
        const scale = 0.45 + depth * 0.55;
        return (
          <div key={i} style={{ position: "absolute", left: x, top: y, width: 300, transform: `scale(${scale})`, transformOrigin: "0 0", opacity: 0.16 + depth * 0.42, filter: depth < 0.45 ? `blur(${(0.45 - depth) * 6}px)` : undefined }}>
            <div style={{ display: "flex", alignItems: "center", gap: 10, padding: "10px 14px", borderRadius: 10, background: "#111317", border: "1px solid rgba(255,255,255,.08)", fontFamily: SANS, fontSize: 16, color: "rgba(240,240,236,.8)", whiteSpace: "nowrap", overflow: "hidden" }}>
              <Mail size={15} color="rgba(255,255,255,.45)" />{SUBJECTS[i % SUBJECTS.length]}
            </div>
          </div>
        );
      })}
      <div style={{ position: "absolute", left: 140, top: 96, display: "flex", alignItems: "center", gap: 10, fontFamily: GMONO, fontSize: 18, letterSpacing: "0.08em", color: "rgba(255,255,255,.7)", opacity: clamp01((f - at("inbox", "inbox")) / 10) }}>
        <Mail size={17} color="rgba(255,255,255,.6)" /> INBOX · {Math.round(1 + 300 * clamp01((f - at("inbox", "inbox")) / 40))}
      </div>
    </AbsoluteFill>
  );
};

/* ------------------------------ the one request ------------------------------ */

const chip = (on: number, children: React.ReactNode, key?: string) => (
  <div key={key} style={{ display: "inline-flex", alignItems: "center", gap: 8, padding: "7px 13px", borderRadius: 999, border: `1px solid ${L.border}`, background: "#fff", fontSize: 16, color: INK7, opacity: on, transform: `translateY(${(1 - on) * 8}px)` }}>{children}</div>
);
const reveal = (k: number): React.CSSProperties => ({ opacity: k, maxHeight: k * 400, overflow: "hidden", transform: `translateY(${(1 - k) * 10}px)` });

const Card: React.FC<{ f: number }> = ({ f }) => {
  const dark = f < TURN + 30;
  const taskK = clamp01((f - (S[ID.task] - 2)) / 14);
  const fwd = f >= at("lost", "forwarded") && f < TURN + 30;
  const ghosts = clamp01((f - at("lost", "copied")) / 8) * (1 - clamp01((f - (TURN + 20)) / 14));
  const paid = clamp01((f - at("supplier", "paid")) / 10);
  const fromK = clamp01((f - at("supplier", "supplier")) / 8);
  const ownerK = clamp01((f - at("task", "owner")) / 10);
  const dueK = clamp01((f - at("task", "deadline")) / 10);
  const agentK = clamp01((f - at("agent", "agent")) / 10);
  const evidenceK = clamp01((f - at("agent", "evidence")) / 14);
  const limitsK = clamp01((f - at("agent", "limits")) / 12);
  const approvalK = clamp01((f - (S[ID.decide] + 4)) / 14);
  const approved = f >= at("decide", "decide") + 10;
  const done = f >= at("receipt", "receipt");
  const surface = dark ? "#15171b" : "#fff";
  const ink = dark ? "#f3f2ee" : INK7;
  const sub = dark ? "rgba(243,242,238,.6)" : L.secondary;
  const border = dark ? "rgba(255,255,255,.14)" : L.border;
  return (
    <div style={{ position: "relative", width: 680 }}>
      {[2, 1].map((n) => (
        <div key={n} style={{ position: "absolute", left: n * 26, top: n * 22, width: 680, height: 250, borderRadius: 20, background: "#15171b", border: "1px solid rgba(255,255,255,.12)", opacity: ghosts * (0.55 - n * 0.15) }} />
      ))}
      <div style={{ position: "relative", borderRadius: 20, background: surface, border: `1px solid ${border}`, boxShadow: dark ? "0 30px 80px rgba(0,0,0,.6), 0 0 0 1px rgba(255,255,255,.06), 0 0 60px rgba(255,255,255,.06)" : "0 30px 80px rgba(20,20,30,.12)", padding: "24px 28px", fontFamily: SANS, color: ink }}>
        {/* header: email, then task */}
        <div style={reveal(taskK)}>
          <div style={{ display: "flex", alignItems: "center", gap: 10, fontFamily: GMONO, fontSize: 13, letterSpacing: "0.12em", color: L.tertiary }}>
            TASK #482 · FINANCE
            <span style={{ marginLeft: "auto" }}>{done ? <Status color={L.ok}>Done</Status> : approved ? <Status color={L.ok}>Approved</Status> : <Status color={L.wait}>Open</Status>}</span>
          </div>
          <div style={{ marginTop: 8, fontSize: 32, fontWeight: 600, letterSpacing: "-0.03em" }}>Pay Northwind invoice 2291</div>
          <div style={{ marginTop: 14, display: "flex", flexWrap: "wrap", gap: 8 }}>
            {chip(ownerK, <><Person initials="LK" size={24} /> Owner · <b style={{ fontWeight: 600 }}>Lena K.</b></>)}
            {chip(dueK, <><span style={{ width: 7, height: 7, borderRadius: "50%", background: L.wait }} /> Due Oct 30</>)}
            {chip(agentK, <><div style={{ width: 22, height: 22, borderRadius: "50%", background: INK7, display: "grid", placeItems: "center" }}><Bot size={12} color="#fff" /></div> Finance agent</>)}
          </div>
          <div style={{ marginTop: 14, display: "flex", alignItems: "center", gap: 8, fontSize: 15, color: L.secondary }}><Mail size={15} /> From an email by Northwind Supply · $4,200</div>
        </div>
        <div style={reveal(1 - taskK)}>
          <div style={{ display: "flex", alignItems: "center", gap: 14 }}>
            <div style={{ width: 44, height: 44, borderRadius: "50%", display: "grid", placeItems: "center", background: dark ? "#23262c" : L.raised, border: `1px solid ${fromK > 0.5 ? ink : border}`, fontSize: 16, fontWeight: 600 }}>NS</div>
            <div>
              <div style={{ fontSize: 20, fontWeight: 600 }}>Northwind Supply</div>
              <div style={{ fontSize: 15, color: sub }}>to accounts · 09:12</div>
            </div>
            <div style={{ marginLeft: "auto", padding: "6px 12px", borderRadius: 999, border: `1px solid ${border}`, fontFamily: GMONO, fontSize: 16, opacity: paid }}>$4,200</div>
          </div>
          <div style={{ marginTop: 18, fontSize: 24, fontWeight: 600, letterSpacing: "-0.02em" }}>{fwd ? "Fwd: " : ""}Invoice 2291 · payment due Oct 30</div>
          <div style={{ marginTop: 10, fontSize: 18, lineHeight: 1.45, color: sub }}>Hi, attached is invoice 2291 for the September order. Could you confirm payment by October 30? Thanks, Ana</div>
          <div style={{ marginTop: 16, display: "flex", alignItems: "center", gap: 10, padding: "10px 12px", borderRadius: 12, border: `1px solid ${border}`, fontSize: 15, color: sub, width: 260 }}><FileText size={16} /> invoice-2291.pdf</div>
        </div>
        {/* the agent's work */}
        <div style={{ ...reveal(evidenceK), marginTop: 18 }}>
          <div style={{ fontFamily: GMONO, fontSize: 12, letterSpacing: "0.14em", color: L.tertiary, marginBottom: 8 }}>EVIDENCE</div>
          {[["invoice-2291.pdf", "from the email"], ["PO-2291.pdf", "purchase order, found by the agent"], ["Invoice matches the order", "checked by the agent"]].map(([name, note], i) => (
            <div key={name} style={{ display: "flex", alignItems: "center", gap: 12, height: 44, borderTop: `1px solid ${L.border}`, opacity: clamp01((f - at("agent", "evidence") - i * 6) / 8) }}>
              {i === 2 ? <Check size={17} /> : <FileText size={17} />}<span style={{ fontSize: 17, fontWeight: 500 }}>{name}</span><span style={{ marginLeft: "auto", fontSize: 14, color: L.tertiary }}>{note}</span>
            </div>
          ))}
        </div>
        <div style={{ ...reveal(limitsK), marginTop: 14 }}>
          <div style={{ fontFamily: GMONO, fontSize: 12, letterSpacing: "0.14em", color: L.tertiary, marginBottom: 8 }}>LIMITS YOU SET</div>
          <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
            {[[Check, "Can read email"], [Check, "Can match invoices"], [Lock, "Cannot send payments"]].map(([Icon, text], i) => chip(clamp01((f - at("agent", "limits") - i * 4) / 8), <>{React.createElement(Icon as typeof Check, { size: 14, strokeWidth: 1.8 })}{text as string}</>, text as string))}
          </div>
        </div>
        {/* the decision */}
        <div style={{ ...reveal(approvalK), marginTop: 16 }}>
          <div style={{ display: "flex", alignItems: "center", gap: 12, padding: "14px 16px", borderRadius: 14, background: WARM, border: `1px solid ${L.border}` }}>
            {approved ? <Person initials="LK" size={30} /> : <ShieldCheck size={20} />}
            <span style={{ fontSize: 17, fontWeight: approved ? 600 : 500 }}>{approved ? "Approved by Lena K. · 14:14" : "Pay $4,200 · waiting for Lena K."}</span>
            <span style={{ marginLeft: "auto" }}>{approved ? <Status color={L.ok}>Recorded</Status> : <Status color={L.wait}>Needs a person</Status>}</span>
          </div>
        </div>
      </div>
    </div>
  );
};

/* ------------------------------ beside the card ------------------------------ */

const Panel: React.FC<{ k: number; top: number; children: React.ReactNode }> = ({ k, top, children }) => (
  <div style={{ position: "absolute", left: 1110, top, width: 660, padding: "24px 28px", borderRadius: 20, background: "#fff", border: `1px solid ${L.border}`, boxShadow: "0 30px 80px rgba(20,20,30,.1)", fontFamily: SANS, color: INK7, opacity: k, transform: `translateY(${(1 - k) * 18}px)` }}>{children}</div>
);

const Beside: React.FC<{ f: number }> = ({ f }) => {
  const out = 1 - clamp01((f - S[ID.flow]) / 14);
  const lena = clamp01((f - (S[ID.decide] + 16)) / 14) * (1 - clamp01((f - S[ID.receipt]) / 12));
  const click = at("decide", "decide") + 8;
  const approved = f >= click + 2;
  const cursor = clamp01((f - (click - 26)) / 22);
  const receiptK = clamp01((f - (at("receipt", "receipt") - 4)) / 12);
  const memoryK = clamp01((f - (at("receipt", "remembers") - 4)) / 12);
  if (out <= 0) return null;
  return (
    <AbsoluteFill style={{ opacity: out }}>
      {lena > 0 ? (
        <Panel k={lena} top={250}>
          <div style={{ display: "flex", alignItems: "center", gap: 14 }}>
            <Person initials="LK" size={46} />
            <div><div style={{ fontSize: 22, fontWeight: 600 }}>Lena K.</div><div style={{ fontSize: 16, color: L.secondary }}>Finance lead · approves payments</div></div>
          </div>
          <div style={{ marginTop: 20, fontSize: 21, lineHeight: 1.35 }}>Approve paying <b style={{ fontWeight: 600 }}>$4,200</b> to Northwind Supply for invoice 2291?</div>
          <div style={{ marginTop: 8, fontSize: 15, color: L.secondary }}>Evidence attached · matches PO-2291</div>
          <div style={{ marginTop: 20, display: "flex", gap: 12 }}>
            <span style={{ padding: "12px 24px", borderRadius: 12, background: INK7, color: "#fff", fontSize: 18, fontWeight: 600, transform: `scale(${f >= click - 2 && f < click + 4 ? 0.94 : 1})` }}>{approved ? "Approved" : "Approve"}</span>
            {approved ? null : <span style={{ padding: "12px 22px", borderRadius: 12, border: `1px solid ${L.borderStrong}`, fontSize: 18, fontWeight: 600 }}>Decline</span>}
          </div>
          <MousePointer2 size={30} fill="#fff" color={INK7} style={{ position: "absolute", left: 90 + (1 - ease(cursor)) * 380, top: 214 + (1 - ease(cursor)) * 140, opacity: cursor > 0 && f < click + 24 ? 1 : 0 }} />
        </Panel>
      ) : null}
      {receiptK > 0 ? (
        <Panel k={receiptK} top={150}>
          <div style={{ display: "flex", alignItems: "center", gap: 10 }}><Receipt size={21} strokeWidth={1.7} /><span style={{ fontSize: 20, fontWeight: 600 }}>Receipt R-4821</span><span style={{ marginLeft: "auto" }}><Status color={L.ok}>Signed</Status></span></div>
          {[["09:12", "Email received from Northwind Supply"], ["09:12", "Task #482 created · owner Lena K."], ["09:13", "Finance agent attached the evidence"], ["14:14", "Lena K. approved the payment"], ["14:15", "Payment scheduled for Oct 30"]].map(([time, text], i) => (
            <div key={text} style={{ display: "flex", alignItems: "center", gap: 14, height: 42, borderTop: `1px solid ${L.border}`, marginTop: i ? 0 : 12, opacity: clamp01((f - at("receipt", "receipt") - i * 4) / 8) }}>
              <span style={{ width: 48, fontFamily: GMONO, fontSize: 14, color: L.tertiary }}>{time}</span><span style={{ fontSize: 16 }}>{text}</span>
            </div>
          ))}
        </Panel>
      ) : null}
      {memoryK > 0 ? (
        <Panel k={memoryK} top={560}>
          <div style={{ display: "flex", alignItems: "center", gap: 10, fontSize: 18, fontWeight: 600 }}><Brain size={20} strokeWidth={1.7} /> Company memory</div>
          <div style={{ marginTop: 12, fontSize: 21, lineHeight: 1.35 }}>Northwind invoices are matched to a purchase order before anyone approves them.</div>
          <div style={{ marginTop: 10, fontFamily: GMONO, fontSize: 14, color: L.secondary }}>learned from task #482 · reviewed by Lena K.</div>
        </Panel>
      ) : null}
    </AbsoluteFill>
  );
};

/* ------------------------------ every request, moving ------------------------------ */

const TASKS = ["Renew insurance policy", "Reply to Atlas Print", "Onboard Riverline", "Approve Q3 budget", "Refund order 8841", "Book supplier visit", "Update price list", "Chase late delivery", "Sign NDA with Crane & Sons", "Close September books"];

const Flow: React.FC<{ f: number }> = ({ f }) => {
  const k = clamp01((f - (S[ID.flow] + 10)) / 30) * (1 - clamp01((f - (S[ID.end] + 2)) / 14));
  if (k <= 0) return null;
  const lanes = [60, 170, 800, 910];
  return (
    <AbsoluteFill style={{ opacity: k }}>
      {lanes.flatMap((y, lane) => Array.from({ length: 7 }, (_, i) => {
        const speed = 1.1 + lane * 0.25;
        const x = ((i * 330 + (f - S[ID.flow]) * speed + lane * 140) % 2310) - 380;
        const n = lane * 7 + i;
        const state = n % 3;
        return (
          <div key={`${lane}-${i}`} style={{ position: "absolute", left: x, top: y, width: 300, display: "flex", alignItems: "center", gap: 10, padding: "14px 16px", borderRadius: 14, background: "#fff", border: `1px solid ${L.border}`, boxShadow: "0 12px 30px rgba(20,20,30,.06)", fontFamily: SANS, fontSize: 16, color: INK7, whiteSpace: "nowrap", overflow: "hidden" }}>
            <span style={{ width: 8, height: 8, borderRadius: "50%", flexShrink: 0, background: state === 0 ? L.ok : state === 1 ? L.wait : L.borderStrong }} />
            {TASKS[n % TASKS.length]}
            <span style={{ marginLeft: "auto" }}><Person initials={["LK", "OD", "AP", "MK"][n % 4]} size={24} /></span>
          </div>
        );
      }))}
    </AbsoluteFill>
  );
};

/* ------------------------------ words ------------------------------ */

const Caption: React.FC<{ f: number }> = ({ f }) => {
  const index = sceneAt(f);
  if (index === ID.end) return null;
  const t = f - S[index];
  const dark = V12_SCENES[index].dark;
  const fadeOut = 1 - clamp01((t - (V12_SCENE_FRAMES[index] - 6)) / 6);
  const big = index === ID.flow;
  return (
    <div style={{ position: "absolute", left: 160, right: 160, top: big ? 610 : 900, opacity: fadeOut }}>
      <Spoken words={wordsFor(index).flat()} t={t} dark={dark} size={big ? 64 : 44} weight={big ? 600 : 500} />
    </div>
  );
};

const End: React.FC<{ f: number }> = ({ f }) => {
  const t = f - S[ID.end];
  if (t < 0) return null;
  const [, tagline] = wordsFor(ID.end);
  const k = w(t, 8, 16);
  return (
    <AbsoluteFill>
      <AbsoluteFill style={{ background: `radial-gradient(70% 60% at 50% 45%, #faf9f6 0%, ${WARM} 70%)`, opacity: w(t, 0, 14) }} />
      <div style={{ position: "absolute", left: 0, right: 0, top: 400, textAlign: "center" }}>
        <div style={{ display: "inline-flex", alignItems: "center", gap: 24, opacity: k, filter: k < 0.98 ? `blur(${(1 - k) * 10}px)` : undefined }}>
          <div style={{ width: 64, height: 64, borderRadius: 18, background: INK7, transform: "rotate(-8deg)" }} />
          <span style={{ fontFamily: SERIF, fontSize: 150, lineHeight: 1, color: INK7 }}>Company OS</span>
        </div>
        <div style={{ marginTop: 30 }}>
          <Spoken words={tagline} t={t} size={36} weight={400} />
        </div>
      </div>
    </AbsoluteFill>
  );
};

/* ------------------------------ the film ------------------------------ */

export const CompanyOSV12: React.FC = () => {
  const f = useCurrentFrame();
  const pose = poseAt(f);
  return (
    <AbsoluteFill style={{ background: NIGHT, overflow: "hidden" }}>
      <Audio src={staticFile("company-os-v12/voiceover.wav")} />
      <Audio src={staticFile("company-os-v12/music.wav")} volume={0.6} />
      <Backdrop f={f} />
      <Pile f={f} />
      {f >= S[ID.inbox] && f < TURN + 30 ? (
        <div style={{ position: "absolute", left: pose.x - 700, top: pose.y - 260, width: 1400, height: 1000 * pose.s + 520, background: "radial-gradient(closest-side, rgba(7,8,10,.94) 45%, rgba(7,8,10,0) 100%)", opacity: clamp01((f - S[ID.inbox]) / 30) * (1 - clamp01((f - TURN) / 24)) }} />
      ) : null}
      <Flow f={f} />
      <Beside f={f} />
      <div style={{ position: "absolute", left: pose.x - 340, top: pose.y, width: 680, transformOrigin: "50% 0", transform: `scale(${pose.s})`, opacity: pose.o, filter: pose.b > 0.05 ? `blur(${pose.b}px)` : undefined }}>
        <Card f={f} />
      </div>
      <Caption f={f} />
      <End f={f} />
      <AbsoluteFill style={{ background: WARM, opacity: clamp01((f - (V12_DURATION_FRAMES - 12)) / 12), pointerEvents: "none" }} />
      <Sfx at={16} src="pop" volume={0.3} />
      <Sfx at={at("lost", "forwarded") - 2} src="click" volume={0.25} />
      <Sfx at={at("lost", "copied") - 2} src="click" volume={0.25} />
      <Sfx at={TURN} src="whoosh" volume={0.35} />
      <Sfx at={at("task", "owner")} src="pop" volume={0.25} />
      <Sfx at={at("decide", "decide") + 8} src="chime" volume={0.35} />
      <Sfx at={at("receipt", "receipt")} src="pop" volume={0.25} />
      <Sfx at={S[ID.end] + 8} src="chime" volume={0.35} />
    </AbsoluteFill>
  );
};
