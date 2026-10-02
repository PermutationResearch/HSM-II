import React from "react";
import { AbsoluteFill, Audio, Sequence, interpolate, staticFile, useCurrentFrame } from "remotion";
import { Check, MousePointer2 } from "lucide-react";
import { SANS, SERIF } from "../v3/kit";
import { Grain } from "../v5/kit";
import { HorizonGlow } from "../v5/acts";

/**
 * Version XV: the Claude grammar, made minimal. Every shot is a horizon: the
 * rim of a material drawn in code (paper, clay, scattered dots, growth rings,
 * ink, glow). One serif phrase rests on each rim and is handed from horizon to
 * horizon; no narrator, music-led. Motion: rims rise and sink, a clay iris
 * wipes between movements, the horizon shatters into shards and reassembles,
 * ticks travel the rim, a clay pill ripples when it is pressed.
 *
 * Palette: warm ivory, ink, one clay accent. Type is ink or ivory only; clay is
 * never used for text (the standing rule from V3). No grids, no props.
 */

/* ------------------------------ tokens ------------------------------ */

const IVORY = "#f3efe6";
const INK = "#1d1c1a";
const NIGHTSKY = "#0e0f11";
const CLAY = "#c96f4a";
const MUTED = "#8b8579";
const clamp01 = (v: number) => Math.max(0, Math.min(1, v));
const ease = (k: number) => (k < 0.5 ? 8 * k ** 4 : 1 - (-2 * k + 2) ** 4 / 2);
const out = (k: number) => 1 - (1 - clamp01(k)) ** 3;
const hash = (n: number) => { const x = Math.sin(n * 127.1 + 311.7) * 43758.5453; return x - Math.floor(x); };
const k = (t: number, at: number, len: number) => clamp01((t - at) / len);

/* ------------------------------ the shots ------------------------------ */

type Material = "paper" | "clay" | "dots" | "rings" | "ink";
type ShotId =
  | "open" | "company" | "knows" | "person" | "scattered" | "across" | "turn" | "reveal" | "picture"
  | "owned" | "recorded" | "yours" | "theres" | "better" | "run" | "end";
type ShotDef = { id: ShotId; frames: number; sky: "ivory" | "dark"; material?: Material; phrase?: string; size?: number; enter?: "cut" | "rise" | "iris" };

const SHOTS: ShotDef[] = [
  { id: "open", frames: 40, sky: "dark" },
  { id: "company", frames: 60, sky: "ivory", material: "paper", phrase: "Your company", enter: "rise" },
  { id: "knows", frames: 54, sky: "dark", material: "clay", phrase: "knows more", enter: "cut" },
  { id: "person", frames: 70, sky: "ivory", material: "dots", phrase: "than any one person.", enter: "cut" },
  { id: "scattered", frames: 74, sky: "ivory", material: "paper", phrase: "But it's scattered", enter: "cut" },
  { id: "across", frames: 96, sky: "ivory", material: "rings", phrase: "across tools, threads, and heads.", size: 76, enter: "rise" },
  { id: "turn", frames: 72, sky: "dark", phrase: "What if it all came together?" },
  { id: "reveal", frames: 84, sky: "dark" },
  { id: "picture", frames: 88, sky: "ivory", material: "clay", phrase: "gives your AI the whole picture.", size: 78, enter: "iris" },
  { id: "owned", frames: 78, sky: "ivory", material: "clay", phrase: "Every request, owned.", enter: "rise" },
  { id: "recorded", frames: 78, sky: "ivory", material: "rings", phrase: "Every step, recorded.", enter: "cut" },
  { id: "yours", frames: 84, sky: "ivory", material: "ink", phrase: "Every decision, yours.", enter: "cut" },
  { id: "theres", frames: 26, sky: "dark", material: "clay", phrase: "There's", enter: "cut" },
  { id: "better", frames: 32, sky: "ivory", material: "dots", phrase: "a better way", enter: "cut" },
  { id: "run", frames: 62, sky: "ivory", material: "rings", phrase: "to run a company.", enter: "cut" },
  { id: "end", frames: 110, sky: "dark" },
];
const STARTS = SHOTS.map((_, i) => SHOTS.slice(0, i).reduce((sum, shot) => sum + shot.frames, 0));
export const V15_DURATION_FRAMES = STARTS[STARTS.length - 1] + SHOTS[SHOTS.length - 1].frames;
/** Seconds of every shot start, for the score (a pluck on each cut). */
export const V15_CUT_SECONDS = STARTS.map((frame) => +(frame / 30).toFixed(3));

/* ------------------------------ the horizon ------------------------------ */

const R = 1700;
/** The arc's geometry for a rim resting at `rimY` (the top of the circle). */
const arc = (rimY: number) => ({ cx: 960, cy: rimY + R, r: R });

const MaterialFill: React.FC<{ m: Material; id: string; t: number; rimY: number }> = ({ m, id, t, rimY }) => {
  const { cx, cy, r } = arc(rimY);
  if (m === "paper") {
    return (
      <>
        <rect x={0} y={0} width={1920} height={1080} fill="#e7dfcf" />
        {Array.from({ length: 70 }, (_, i) => {
          const x = -400 + i * 40 + ((t * 0.3) % 40);
          return <line key={i} x1={x} y1={rimY - 40} x2={x + 420} y2={1100} stroke={INK} strokeOpacity={0.11} strokeWidth={1.2} />;
        })}
        <rect x={0} y={0} width={1920} height={1080} filter={`url(#${id}-grain)`} opacity={0.35} />
      </>
    );
  }
  if (m === "clay") {
    return (
      <>
        <rect x={0} y={0} width={1920} height={1080} fill={CLAY} />
        <rect x={0} y={0} width={1920} height={1080} filter={`url(#${id}-clay)`} opacity={0.5} style={{ mixBlendMode: "multiply" }} />
        {Array.from({ length: 6 }, (_, i) => (
          <circle key={i} cx={cx} cy={cy} r={r - 40 - i * 55} fill="none" stroke="#a9543a" strokeOpacity={0.35 - i * 0.04} strokeWidth={2} />
        ))}
      </>
    );
  }
  if (m === "dots") {
    return (
      <>
        <rect x={0} y={0} width={1920} height={1080} fill="#ece6da" />
        {Array.from({ length: 360 }, (_, i) => {
          const x = hash(i * 1.7) * 1920;
          const y = rimY + 14 + hash(i * 3.1) ** 1.6 * (1080 - rimY);
          const s = 1.2 + hash(i * 5.3) * 3.4;
          return <circle key={i} cx={x + Math.sin((t + i * 13) / 40) * 3} cy={y} r={s} fill={INK} opacity={0.35 + hash(i * 7.7) * 0.5} />;
        })}
      </>
    );
  }
  if (m === "rings") {
    return (
      <>
        <rect x={0} y={0} width={1920} height={1080} fill="#e3d7c1" />
        {Array.from({ length: 26 }, (_, i) => (
          <circle key={i} cx={cx + Math.sin(i * 1.3) * 8} cy={cy + Math.cos(i * 0.9) * 6} r={r - 18 - i * (22 + (i % 3) * 7)} fill="none" stroke={INK} strokeOpacity={0.16 + (i % 4 === 0 ? 0.14 : 0)} strokeWidth={i % 4 === 0 ? 2 : 1} />
        ))}
        <rect x={0} y={0} width={1920} height={1080} filter={`url(#${id}-grain)`} opacity={0.3} />
      </>
    );
  }
  return (
    <>
      <rect x={0} y={0} width={1920} height={1080} fill="#161719" />
      {Array.from({ length: 120 }, (_, i) => (
        <circle key={i} cx={hash(i * 2.3) * 1920} cy={rimY + 10 + hash(i * 4.1) * (1080 - rimY)} r={0.8 + hash(i * 6.1) * 1.6} fill="#f3efe6" opacity={0.18 + hash(i) * 0.3} />
      ))}
    </>
  );
};

/** A material horizon with a crisp rim; `rimY` is where the curve crests. */
const Horizon: React.FC<{ m: Material; id: string; t: number; rimY: number; rotate?: number; dark: boolean }> = ({ m, id, t, rimY, rotate = 0, dark }) => {
  const { cx, cy, r } = arc(rimY);
  return (
    <svg width="1920" height="1080" style={{ position: "absolute", inset: 0, transform: `rotate(${rotate}deg)`, transformOrigin: "960px 1400px" }}>
      <defs>
        <clipPath id={`${id}-clip`}><circle cx={cx} cy={cy} r={r} /></clipPath>
        <filter id={`${id}-grain`}><feTurbulence type="fractalNoise" baseFrequency="0.9" numOctaves="2" seed={3} /><feColorMatrix type="saturate" values="0" /></filter>
        <filter id={`${id}-clay`}><feTurbulence type="fractalNoise" baseFrequency="0.012 0.05" numOctaves="4" seed={7} /><feColorMatrix type="saturate" values="0" /></filter>
        <radialGradient id={`${id}-shade`} cx="50%" cy="0%" r="60%"><stop offset="0" stopColor="#000" stopOpacity="0" /><stop offset="1" stopColor="#000" stopOpacity="0.22" /></radialGradient>
      </defs>
      <g clipPath={`url(#${id}-clip)`}>
        <MaterialFill m={m} id={id} t={t} rimY={rimY} />
        <rect x={0} y={rimY} width={1920} height={1080 - rimY} fill={`url(#${id}-shade)`} />
      </g>
      <circle cx={cx} cy={cy} r={r} fill="none" stroke={dark ? "#f3efe6" : INK} strokeOpacity={dark ? 0.5 : 0.28} strokeWidth={1.5} />
    </svg>
  );
};

/** A serif phrase that rises out of a mask and settles from blur. */
const Phrase: React.FC<{ text: string; t: number; y: number; size?: number; dark: boolean; at?: number }> = ({ text, t, y, size = 96, dark, at = 6 }) => {
  const words = text.split(" ");
  return (
    <div style={{ position: "absolute", left: 0, right: 0, top: y - size * 1.1, textAlign: "center", fontFamily: SERIF, fontSize: size, lineHeight: 1.1, letterSpacing: "-0.012em", color: dark ? IVORY : INK }}>
      {words.map((word, i) => {
        const p = out(k(t, at + i * 3, 16));
        return (
          <span key={i} style={{ display: "inline-block", overflow: "hidden", verticalAlign: "bottom", padding: "0 0.13em", marginBottom: -size * 0.12 }}>
            <span style={{ display: "inline-block", transform: `translateY(${(1 - p) * 105}%)`, filter: p < 0.98 ? `blur(${(1 - p) * 6}px)` : undefined }}>{word}</span>
          </span>
        );
      })}
    </div>
  );
};

/* ------------------------------ special shots ------------------------------ */

const STRIPS = 32;
/** The paper horizon breaking into vertical shards (scattered), or flying back together (assemble). */
const Shards: React.FC<{ id: string; spread: number; rimY: number; fill: string; line: string }> = ({ id, spread, rimY, fill, line }) => {
  const { cx, cy, r } = arc(rimY);
  const w = 1920 / STRIPS;
  return (
    <svg width="1920" height="1080" style={{ position: "absolute", inset: 0 }}>
      <defs><clipPath id={`${id}-cap`}><circle cx={cx} cy={cy} r={r} /></clipPath></defs>
      {Array.from({ length: STRIPS }, (_, i) => {
        const dx = (hash(i * 3.7) - 0.5) * 260 * spread;
        const dy = (hash(i * 1.9) - 0.35) * 420 * spread - spread * 40;
        const rot = (hash(i * 5.1) - 0.5) * 50 * spread;
        return (
          <g key={i} transform={`translate(${dx} ${dy}) rotate(${rot} ${i * w + w / 2} ${rimY + 80})`} opacity={1 - spread * 0.35}>
            <clipPath id={`${id}-s${i}`}><rect x={i * w - 0.5} y={0} width={w + 1} height={1080} /></clipPath>
            <g clipPath={`url(#${id}-s${i})`}>
              <g clipPath={`url(#${id}-cap)`}>
                <rect x={0} y={0} width={1920} height={1080} fill={fill} />
                {Array.from({ length: 12 }, (_, j) => <line key={j} x1={i * w - 60 + j * 14} y1={rimY} x2={i * w + 200 + j * 14} y2={1100} stroke={line} strokeOpacity={0.14} strokeWidth={1.2} />)}
              </g>
              <circle cx={cx} cy={cy} r={r} fill="none" stroke={INK} strokeOpacity={0.3} strokeWidth={1.5} />
            </g>
          </g>
        );
      })}
    </svg>
  );
};

/** Line icons drawn on the rim: an inbox tray, two chat bubbles, a head in profile. */
const LineIcons: React.FC<{ t: number; rimY: number }> = ({ t, rimY }) => {
  const icons = [
    { x: 620, at: 20, d: "M-40 -10 L-40 30 L40 30 L40 -10 M-40 -10 L-18 -10 L-10 4 L10 4 L18 -10 L40 -10 M-40 -10 L-26 -38 L26 -38 L40 -10" },
    { x: 960, at: 34, d: "M-44 -34 h52 a10 10 0 0 1 10 10 v22 a10 10 0 0 1 -10 10 h-30 l-14 12 v-12 h-8 a10 10 0 0 1 -10 -10 v-22 a10 10 0 0 1 10 -10 z M4 -4 h30 a10 10 0 0 1 10 10 v18 a10 10 0 0 1 -10 10 h-4 v10 l-12 -10 h-14" },
    { x: 1300, at: 50, d: "M-6 34 L-6 18 C-30 14 -34 -6 -30 -20 C-26 -38 -8 -44 8 -40 C24 -36 32 -22 30 -8 L38 4 L30 8 L30 18 C30 24 24 26 16 26 L16 34" },
  ];
  return (
    <svg width="1920" height="1080" style={{ position: "absolute", inset: 0 }}>
      {icons.map((icon) => {
        const p = out(k(t, icon.at, 22));
        return <path key={icon.x} d={icon.d} transform={`translate(${icon.x} ${rimY - 58}) scale(1.3)`} fill="none" stroke={INK} strokeWidth={1.8} strokeLinecap="round" strokeLinejoin="round" pathLength={1} strokeDasharray={1} strokeDashoffset={1 - p} />;
      })}
    </svg>
  );
};

const Converge: React.FC<{ t: number; dur: number }> = ({ t, dur }) => {
  const p = ease(clamp01(t / (dur - 10)));
  return (
    <svg width="1920" height="1080" style={{ position: "absolute", inset: 0 }}>
      {Array.from({ length: 220 }, (_, i) => {
        const a = hash(i * 2.9) * Math.PI * 2;
        const d = 380 + hash(i * 4.7) * 900;
        const x = 960 + Math.cos(a) * d * (1 - p), y = 700 + Math.sin(a) * d * 0.62 * (1 - p);
        return <circle key={i} cx={x} cy={y} r={1.2 + hash(i) * 2.4} fill={IVORY} opacity={0.25 + 0.6 * p * hash(i * 9.1)} />;
      })}
      <circle cx={960} cy={700} r={2 + 10 * p * p} fill={CLAY} opacity={p} />
    </svg>
  );
};

const card = { background: "#fffdf8", border: "1px solid rgba(29,28,26,.12)", borderRadius: 18, boxShadow: "0 30px 70px rgba(60,40,20,.18), 0 6px 18px rgba(60,40,20,.08)", fontFamily: SANS, color: INK } as const;

const OwnedCard: React.FC<{ t: number; rimY: number }> = ({ t, rimY }) => {
  const p = out(k(t, 16, 22));
  const chip = out(k(t, 34, 12));
  return (
    <div style={{ ...card, position: "absolute", left: 960 - 360, top: rimY - 196 + (1 - p) * -260, width: 720, padding: "26px 30px", opacity: clamp01(p * 1.4), transform: `rotate(${(1 - p) * -6}deg)` }}>
      <div style={{ fontSize: 15, letterSpacing: "0.12em", color: MUTED }}>REQUEST · FINANCE</div>
      <div style={{ marginTop: 8, fontSize: 34, fontWeight: 600, letterSpacing: "-0.02em" }}>Pay Northwind invoice 2291</div>
      <div style={{ marginTop: 16, display: "flex", gap: 12, fontSize: 19, opacity: chip, transform: `translateY(${(1 - chip) * 8}px)` }}>
        <span style={{ display: "inline-flex", alignItems: "center", gap: 8, padding: "6px 12px 6px 6px", borderRadius: 999, border: "1px solid rgba(29,28,26,.14)", fontSize: 19 }}>
          <span style={{ width: 28, height: 24, borderRadius: "50%", background: "#ebe4d6", display: "grid", placeItems: "center", fontSize: 11, fontWeight: 600 }}>LK</span> Owner · Lena K.
        </span>
        <span style={{ display: "inline-flex", alignItems: "center", gap: 8, padding: "6px 12px", borderRadius: 999, border: "1px solid rgba(29,28,26,.14)", fontSize: 19 }}><span style={{ width: 8, height: 7, borderRadius: "50%", background: CLAY }} /> Due Oct 30</span>
      </div>
    </div>
  );
};

const TICKS = [["09:12", "received"], ["09:13", "matched to PO"], ["11:40", "evidence attached"], ["14:14", "approved"]] as const;
const RimTicks: React.FC<{ t: number; rimY: number }> = ({ t, rimY }) => {
  const { cx, cy, r } = arc(rimY);
  const angles = [-0.22, -0.075, 0.075, 0.22];
  const travel = ease(clamp01((t - 14) / 50));
  const a = -0.3 + travel * 0.6;
  return (
    <svg width="1920" height="1080" style={{ position: "absolute", inset: 0 }}>
      {angles.map((angle, i) => {
        const on = clamp01((a - angle) / 0.03);
        const x = cx + Math.sin(angle) * r, y = cy - Math.cos(angle) * r;
        return (
          <g key={i} opacity={0.25 + 0.75 * on}>
            <line x1={x} y1={y} x2={x - Math.sin(angle) * 26} y2={y + Math.cos(angle) * -26} stroke={INK} strokeWidth={2} transform={`rotate(0)`} />
            <circle cx={x} cy={y} r={7 + 3 * on} fill={on > 0.5 ? INK : IVORY} stroke={INK} strokeWidth={2} />
            <text x={x} y={y - 58} textAnchor="middle" fontFamily={SANS} fontSize={24} fontWeight={600} fill={INK} opacity={on}>{TICKS[i][0]}</text>
            <text x={x} y={y - 28} textAnchor="middle" fontFamily={SANS} fontSize={21} fill={MUTED} opacity={on}>{TICKS[i][1]}</text>
          </g>
        );
      })}
      <circle cx={cx + Math.sin(a) * r} cy={cy - Math.cos(a) * r} r={11} fill={CLAY} opacity={travel < 1 ? 1 : 0} />
    </svg>
  );
};

const ApprovePill: React.FC<{ t: number; rimY: number }> = ({ t, rimY }) => {
  const tap = 44;
  const pressed = t >= tap;
  const arrive = out(k(t, 10, 18));
  const cursor = clamp01((t - 20) / 22);
  return (
    <>
      <svg width="1920" height="1080" style={{ position: "absolute", inset: 0 }}>
        {[0, 1, 2].map((i) => {
          const p = clamp01((t - tap - i * 7) / 34);
          return p > 0 && p < 1 ? <ellipse key={i} cx={960} cy={rimY - 52} rx={170 + p * 560} ry={44 + p * 160} fill="none" stroke={CLAY} strokeWidth={2} opacity={1 - p} /> : null;
        })}
      </svg>
      <div style={{ position: "absolute", left: 960 - 170, top: rimY - 96, width: 340, height: 88, borderRadius: 999, background: pressed ? IVORY : CLAY, border: pressed ? `2px solid ${INK}` : "none", display: "flex", alignItems: "center", justifyContent: "center", gap: 12, fontFamily: SANS, fontSize: 32, fontWeight: 600, color: pressed ? INK : "#fff8f0",
        opacity: arrive, transform: `translateY(${(1 - arrive) * 30}px) scale(${t >= tap - 3 && t < tap + 3 ? 0.94 : 1})`, boxShadow: "0 18px 40px rgba(120,60,30,.25)" }}>
        {pressed ? <><Check size={30} /> Approved</> : "Approve"}
      </div>
      {cursor > 0 && t < tap + 26 ? <MousePointer2 size={34} fill="#fff" color={INK} style={{ position: "absolute", left: 1000 + (1 - ease(cursor)) * 260, top: rimY - 58 + (1 - ease(cursor)) * 120 }} /> : null}
    </>
  );
};

/* ------------------------------ shot renderer ------------------------------ */

const RIM = 700;

const Shot: React.FC<{ index: number }> = ({ index }) => {
  const t = useCurrentFrame();
  const shot = SHOTS[index];
  const dark = shot.sky === "dark";
  const id = `v15-${shot.id}`;
  const rise = shot.enter === "rise" ? out(k(t, 0, 20)) : 1;
  const drift = t * 0.35;
  const rimY = RIM + (1 - rise) * 380 - drift;
  const rotate = Math.sin((t + index * 40) / 90) * 1.2;
  const zoom = 1 + t * 0.0009;
  const iris = shot.enter === "iris" ? clamp01(t / 18) : 1;
  const sky = dark ? NIGHTSKY : IVORY;

  let body: React.ReactNode = null;
  if (shot.id === "open") {
    body = <HorizonGlow rise={interpolate(t, [0, 40], [60, 150])} strength={clamp01(t / 16)} />;
  } else if (shot.id === "turn") {
    body = (
      <>
        <Converge t={t} dur={shot.frames} />
        <Phrase text={shot.phrase!} t={t} y={460} size={84} dark at={10} />
      </>
    );
  } else if (shot.id === "reveal") {
    const p = out(k(t, 4, 22));
    body = (
      <>
        <HorizonGlow rise={interpolate(t, [0, 84], [40, 260], { extrapolateRight: "clamp" })} strength={clamp01(t / 10)} />
        <div style={{ position: "absolute", left: 0, right: 0, top: 380, textAlign: "center", color: IVORY, opacity: p, filter: p < 0.98 ? `blur(${(1 - p) * 12}px)` : undefined, transform: `scale(${0.96 + 0.04 * p})` }}>
          <span style={{ display: "inline-flex", alignItems: "center", gap: 30 }}>
            <span style={{ width: 78, height: 78, borderRadius: 22, background: CLAY, transform: `rotate(${-8 - (1 - p) * 30}deg)` }} />
            <span style={{ fontFamily: SERIF, fontSize: 170, lineHeight: 1 }}>Company OS</span>
          </span>
        </div>
      </>
    );
  } else if (shot.id === "end") {
    const p = out(k(t, 8, 24));
    const tag = out(k(t, 30, 20));
    body = (
      <>
        <HorizonGlow rise={140 + t * 0.4} strength={clamp01(t / 14)} />
        <div style={{ position: "absolute", left: 0, right: 0, top: 400, textAlign: "center", color: IVORY }}>
          <span style={{ display: "inline-flex", alignItems: "center", gap: 26, opacity: p, filter: p < 0.98 ? `blur(${(1 - p) * 10}px)` : undefined }}>
            <span style={{ width: 64, height: 64, borderRadius: 18, background: CLAY, transform: "rotate(-8deg)" }} />
            <span style={{ fontFamily: SERIF, fontSize: 132, lineHeight: 1 }}>Company OS</span>
          </span>
          <div style={{ marginTop: 26, fontFamily: SANS, fontSize: 28, letterSpacing: "-0.01em", color: "rgba(243,239,230,.72)", opacity: tag, transform: `translateY(${(1 - tag) * 10}px)` }}>Your company, thinking clearly.</div>
        </div>
      </>
    );
  } else if (shot.id === "scattered") {
    const spread = ease(clamp01((t - 22) / 44));
    body = (
      <>
        <Shards id={id} spread={spread} rimY={RIM - 10} fill="#e7dfcf" line={INK} />
        <Phrase text={shot.phrase!} t={t} y={RIM - 30} dark={false} at={4} />
      </>
    );
  } else if (shot.id === "picture") {
    const spread = 1 - ease(clamp01((t - 8) / 40));
    const settled = spread < 0.02;
    body = (
      <>
        {settled ? <Horizon m="clay" id={id} t={t} rimY={RIM - 10} dark={false} /> : <Shards id={id} spread={spread} rimY={RIM - 10} fill={CLAY} line="#7a3a22" />}
        <Phrase text={shot.phrase!} t={t} y={RIM - 30} size={shot.size} dark={false} at={36} />
      </>
    );
  } else if (shot.material) {
    const special = shot.id === "owned" || shot.id === "recorded" || shot.id === "yours";
    body = (
      <>
        <div style={{ position: "absolute", inset: 0, transform: `scale(${zoom})`, transformOrigin: "50% 70%" }}>
          <Horizon m={shot.material} id={id} t={t} rimY={rimY} rotate={rotate} dark={dark} />
          {shot.id === "across" ? <LineIcons t={t} rimY={rimY} /> : null}
          {shot.id === "owned" ? <OwnedCard t={t} rimY={rimY} /> : null}
          {shot.id === "recorded" ? <RimTicks t={t} rimY={rimY} /> : null}
          {shot.id === "yours" ? <ApprovePill t={t} rimY={rimY} /> : null}
        </div>
        <Phrase text={shot.phrase!} t={t} y={special ? 380 : shot.id === "across" ? rimY - 150 : rimY - 24} size={shot.size ?? (special ? 92 : 104)} dark={dark} at={special ? 4 : shot.frames < 40 ? 0 : 8} />
      </>
    );
  }

  return (
    <AbsoluteFill style={{ background: sky, clipPath: iris < 1 ? `circle(${iris * 120}% at 50% 70%)` : undefined }}>
      {body}
    </AbsoluteFill>
  );
};

/* ------------------------------ the film ------------------------------ */

export const CompanyOSV15: React.FC = () => {
  const frame = useCurrentFrame();
  return (
    <AbsoluteFill style={{ background: NIGHTSKY }}>
      <Audio src={staticFile("company-os-v15/music.wav")} volume={0.9} />
      {SHOTS.map((shot, index) => (
        <Sequence key={shot.id} from={STARTS[index]} durationInFrames={shot.frames + (SHOTS[index + 1]?.enter === "iris" ? 18 : 0)}>
          <Shot index={index} />
        </Sequence>
      ))}
      {SHOTS.map((shot, index) => (index > 0 && shot.enter !== "cut" ? (
        <Sequence key={`sfx-${shot.id}`} from={STARTS[index]} durationInFrames={60} layout="none">
          <Audio src={staticFile(`company-os-v6/${shot.enter === "iris" ? "whoosh" : "pop"}.wav`)} volume={0.25} />
        </Sequence>
      ) : null))}
      <Sequence from={STARTS[SHOTS.findIndex((s) => s.id === "yours")] + 44} durationInFrames={60} layout="none"><Audio src={staticFile("company-os-v6/chime.wav")} volume={0.3} /></Sequence>
      <Grain frame={frame} opacity={0.06} />
      <AbsoluteFill style={{ background: NIGHTSKY, opacity: clamp01((frame - (V15_DURATION_FRAMES - 14)) / 14), pointerEvents: "none" }} />
    </AbsoluteFill>
  );
};
