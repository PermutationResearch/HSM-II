import React from "react";
import { Easing, interpolate, spring } from "remotion";
import type { LucideIcon } from "lucide-react";
import { C, FONT, H, MONO, W, tone, type Tone } from "./theme";

/**
 * Frame-driven building blocks. Every animation reads the frame number, so
 * renders are deterministic. The beam, border-beam, number-ticker, and
 * dot-pattern ideas come from Magic UI (MIT); they are reimplemented here
 * because its CSS/framer-motion versions do not render frame-accurately.
 */

export type SceneProps = {
  /** Frame aligned with the scene's narration (0 = voice starts). */
  t: number;
  fps: number;
  /** Frames the scene occupies on the timeline. */
  dur: number;
  /** Frame at which each narration sentence starts. */
  beats: readonly number[];
};

export const clamp01 = (value: number): number => Math.max(0, Math.min(1, value));

export function ease(t: number, delay = 0, length = 18): number {
  return interpolate(t, [delay, delay + length], [0, 1], {
    extrapolateLeft: "clamp",
    extrapolateRight: "clamp",
    easing: Easing.inOut(Easing.cubic),
  });
}

export function pop(t: number, fps: number, delay = 0): number {
  if (t < delay) return 0;
  return spring({ frame: t - delay, fps, config: { damping: 22, stiffness: 140, mass: 0.8 } });
}

export function rise(t: number, fps: number, delay = 0, distance = 20): React.CSSProperties {
  const amount = pop(t, fps, delay);
  return {
    opacity: clamp01(amount),
    transform: `translate3d(0, ${(1 - amount) * distance}px, 0)`,
  };
}

/** Visible between `from` and `to`, with short fades at both ends. */
export function window01(t: number, from: number, to: number, fade = 10): number {
  return Math.min(ease(t, from, fade), 1 - ease(t, to - fade, fade));
}

export function typed(text: string, t: number, start: number, charsPerFrame = 1.6): string {
  const count = Math.max(0, Math.floor((t - start) * charsPerFrame));
  return text.slice(0, count);
}

export const Caret: React.FC<{ t: number; visible: boolean; color?: string }> = ({ t, visible, color = C.mint }) => (
  <span
    style={{
      display: "inline-block",
      width: 2,
      height: "1em",
      marginLeft: 3,
      verticalAlign: "-0.12em",
      background: color,
      opacity: visible && Math.floor(t / 12) % 2 === 0 ? 1 : 0,
    }}
  />
);

export function ticker(t: number, from: number, to: number, start: number, length = 30): number {
  return Math.round(from + (to - from) * ease(t, start, length));
}

export type CameraKey = { f: number; x: number; y: number; s: number };

export function cameraAt(track: readonly CameraKey[], t: number): CameraKey {
  if (t <= track[0].f) return track[0];
  const last = track[track.length - 1];
  if (t >= last.f) return last;
  const next = track.findIndex((key) => key.f > t);
  const a = track[next - 1];
  const b = track[next];
  const k = Easing.inOut(Easing.cubic)((t - a.f) / Math.max(1, b.f - a.f));
  return { f: t, x: a.x + (b.x - a.x) * k, y: a.y + (b.y - a.y) * k, s: a.s + (b.s - a.s) * k };
}

export const Camera: React.FC<{ t: number; track: readonly CameraKey[]; children: React.ReactNode }> = ({
  t,
  track,
  children,
}) => {
  const raw = cameraAt(track, t);
  // Keep the zoomed viewport inside the canvas so nothing slides off-frame.
  const cam = {
    ...raw,
    x: Math.min(W - W / 2 / raw.s, Math.max(W / 2 / raw.s, raw.x)),
    y: Math.min(H - H / 2 / raw.s, Math.max(H / 2 / raw.s, raw.y)),
  };
  return (
    <div
      style={{
        position: "absolute",
        inset: 0,
        transformOrigin: "0 0",
        transform: `translate3d(${W / 2 - cam.x * cam.s}px, ${H / 2 - cam.y * cam.s}px, 0) scale(${cam.s})`,
        willChange: "transform",
      }}
    >
      {children}
    </div>
  );
};

export const Kicker: React.FC<{ children: React.ReactNode; color?: string; size?: number; style?: React.CSSProperties }> = ({
  children,
  color = C.muted,
  size = 14,
  style,
}) => (
  <div
    style={{
      color,
      fontSize: size,
      fontWeight: 680,
      letterSpacing: "0.1em",
      lineHeight: 1.15,
      textTransform: "uppercase",
      whiteSpace: "nowrap",
      ...style,
    }}
  >
    {children}
  </div>
);

export const Title: React.FC<{ children: React.ReactNode; size?: number; style?: React.CSSProperties }> = ({
  children,
  size = 58,
  style,
}) => (
  <div
    style={{
      color: C.paper,
      fontSize: size,
      fontWeight: 600,
      lineHeight: 1.03,
      letterSpacing: "-0.045em",
      whiteSpace: "pre-line",
      ...style,
    }}
  >
    {children}
  </div>
);

export const Copy: React.FC<{ children: React.ReactNode; size?: number; style?: React.CSSProperties }> = ({
  children,
  size = 24,
  style,
}) => (
  <div style={{ color: C.muted, fontSize: size, fontWeight: 430, lineHeight: 1.45, letterSpacing: "-0.01em", ...style }}>
    {children}
  </div>
);

export const Mono: React.FC<{ children: React.ReactNode; size?: number; color?: string; style?: React.CSSProperties }> = ({
  children,
  size = 15,
  color = C.dim,
  style,
}) => (
  <div style={{ color, fontFamily: MONO, fontSize: size, lineHeight: 1.45, letterSpacing: "-0.01em", ...style }}>
    {children}
  </div>
);

export const Icon: React.FC<{ icon: LucideIcon; size?: number; color?: string; stroke?: number }> = ({
  icon: Glyph,
  size = 20,
  color = C.paper,
  stroke = 1.8,
}) => <Glyph size={size} color={color} strokeWidth={stroke} style={{ flexShrink: 0 }} />;

/** Heading block used at the top-left of most scenes. */
export const Heading: React.FC<{
  t: number;
  fps: number;
  title: string;
  sub?: string;
  size?: number;
  x?: number;
  y?: number;
  width?: number;
  opacity?: number;
}> = ({ t, fps, title, sub, size = 56, x = 148, y = 108, width = 1200, opacity = 1 }) => {
  const reveal = rise(t, fps, 0, 16);
  return (
    <div style={{ position: "absolute", left: x, top: y, width, ...reveal, opacity: Number(reveal.opacity) * opacity }}>
      <Title size={size}>{title}</Title>
      {sub ? <Copy style={{ marginTop: 14 }}>{sub}</Copy> : null}
    </div>
  );
};

/** A rotating highlight that runs around a card border. */
export const BorderBeam: React.FC<{ t: number; color: string; radius?: number; period?: number; opacity?: number }> = ({
  t,
  color,
  radius = 18,
  period = 110,
  opacity = 1,
}) => (
  <div
    style={{
      position: "absolute",
      inset: -1,
      borderRadius: radius,
      padding: 1.5,
      background: `conic-gradient(from ${(t / period) * 360}deg, transparent 0deg, transparent 250deg, ${color} 320deg, ${C.paper} 335deg, transparent 360deg)`,
      WebkitMask: "linear-gradient(#000 0 0) content-box, linear-gradient(#000 0 0)",
      WebkitMaskComposite: "xor",
      maskComposite: "exclude",
      opacity,
      pointerEvents: "none",
    }}
  />
);

export const Panel: React.FC<{
  t: number;
  x: number;
  y: number;
  w: number;
  h: number;
  children: React.ReactNode;
  /** 0..1 highlight strength. */
  active?: number;
  accent?: string;
  radius?: number;
  style?: React.CSSProperties;
  beam?: boolean;
}> = ({ t, x, y, w, h, children, active = 0, accent = C.mint, radius = 18, style, beam = true }) => (
  <div
    style={{
      position: "absolute",
      left: x,
      top: y,
      width: w,
      height: h,
      borderRadius: radius,
      border: `1px solid rgba(225,235,240,${0.09 + active * 0.05})`,
      background: `linear-gradient(180deg, rgba(24,30,35,.96), rgba(14,18,21,.96))`,
      boxShadow: `0 30px 70px rgba(0,0,0,.38), inset 0 1px 0 rgba(255,255,255,.05), 0 0 ${60 * active}px ${accent}${Math.round(active * 28)
        .toString(16)
        .padStart(2, "0")}`,
      ...style,
    }}
  >
    {beam && active > 0.02 ? <BorderBeam t={t} color={accent} radius={radius} opacity={active} /> : null}
    {children}
  </div>
);

/** A macOS-style window chrome around a panel. */
export const WindowBar: React.FC<{ label: string; right?: React.ReactNode }> = ({ label, right }) => (
  <div
    style={{
      height: 52,
      display: "flex",
      alignItems: "center",
      gap: 8,
      padding: "0 20px",
      borderBottom: `1px solid ${C.line}`,
      background: "rgba(255,255,255,.02)",
      borderRadius: "18px 18px 0 0",
    }}
  >
    {[C.rose, C.amber, C.mint].map((color) => (
      <div key={color} style={{ width: 10, height: 10, borderRadius: "50%", background: `${color}a8` }} />
    ))}
    <div style={{ marginLeft: 12, color: C.muted, fontSize: 16, fontWeight: 560 }}>{label}</div>
    <div style={{ marginLeft: "auto" }}>{right}</div>
  </div>
);

export const Avatar: React.FC<{ name: string; color?: string; size?: number }> = ({ name, color = C.blue, size = 34 }) => (
  <div
    style={{
      width: size,
      height: size,
      borderRadius: "50%",
      flexShrink: 0,
      display: "grid",
      placeItems: "center",
      background: `linear-gradient(145deg, ${color}55, ${color}1f)`,
      border: `1px solid ${color}90`,
      color: C.paper,
      fontSize: size * 0.38,
      fontWeight: 650,
      letterSpacing: "0.02em",
    }}
  >
    {name}
  </div>
);

export const Chip: React.FC<{ label: string; icon?: LucideIcon; color?: string; size?: number; style?: React.CSSProperties }> = ({
  label,
  icon,
  color = C.muted,
  size = 15,
  style,
}) => (
  <div
    style={{
      display: "inline-flex",
      alignItems: "center",
      gap: 7,
      height: size * 1.95,
      padding: `0 ${size * 0.7}px`,
      borderRadius: 999,
      border: `1px solid ${color}55`,
      background: `${color}14`,
      color: C.paper,
      fontSize: size,
      fontWeight: 520,
      whiteSpace: "nowrap",
      ...style,
    }}
  >
    {icon ? <Icon icon={icon} size={size + 1} color={color} /> : null}
    {label}
  </div>
);

export type Status = "blocked" | "waiting" | "running" | "done" | "paused";

const STATUS: Record<Status, { label: string; tone: Tone }> = {
  blocked: { label: "Blocked", tone: "rose" },
  waiting: { label: "Awaiting approval", tone: "amber" },
  running: { label: "Running", tone: "sky" },
  done: { label: "Done", tone: "mint" },
  paused: { label: "Paused · needs a person", tone: "amber" },
};

export const Pill: React.FC<{ status: Status; label?: string; size?: number }> = ({ status, label, size = 14 }) => {
  const color = tone(STATUS[status].tone);
  return (
    <div
      style={{
        display: "inline-flex",
        alignItems: "center",
        gap: 8,
        height: size * 2,
        padding: `0 ${size * 0.8}px`,
        borderRadius: 999,
        background: `${color}1a`,
        border: `1px solid ${color}60`,
        color,
        fontSize: size,
        fontWeight: 650,
        whiteSpace: "nowrap",
      }}
    >
      <div style={{ width: 7, height: 7, borderRadius: "50%", background: color, boxShadow: `0 0 10px ${color}` }} />
      {label ?? STATUS[status].label}
    </div>
  );
};

export const Spinner: React.FC<{ t: number; color?: string; size?: number }> = ({ t, color = C.sky, size = 18 }) => (
  <svg width={size} height={size} viewBox="0 0 20 20" style={{ flexShrink: 0, transform: `rotate(${t * 14}deg)` }}>
    <circle cx="10" cy="10" r="7.5" fill="none" stroke={`${color}35`} strokeWidth="2.2" />
    <path d="M10 2.5 A7.5 7.5 0 0 1 17.5 10" fill="none" stroke={color} strokeWidth="2.2" strokeLinecap="round" />
  </svg>
);

/** Spinner that resolves into a check mark at `doneAt`. */
export const StepState: React.FC<{ t: number; start: number; doneAt: number; color?: string; size?: number }> = ({
  t,
  start,
  doneAt,
  color = C.mint,
  size = 20,
}) => {
  if (t < start) {
    return <div style={{ width: size, height: size, borderRadius: "50%", border: `1.5px solid ${C.line}`, flexShrink: 0 }} />;
  }
  if (t < doneAt) return <Spinner t={t} color={C.sky} size={size} />;
  const k = ease(t, doneAt, 8);
  return (
    <svg width={size} height={size} viewBox="0 0 20 20" style={{ flexShrink: 0 }}>
      <circle cx="10" cy="10" r="9" fill={`${color}24`} stroke={color} strokeWidth="1.5" />
      <path
        d="M6 10.4 L8.8 13 L14 7.4"
        fill="none"
        stroke={color}
        strokeWidth="2"
        strokeLinecap="round"
        strokeLinejoin="round"
        pathLength={1}
        strokeDasharray="1"
        strokeDashoffset={1 - k}
      />
    </svg>
  );
};

/* ---------- SVG beams ---------- */

export type Pt = { x: number; y: number };

export function curve(a: Pt, b: Pt, bend = 0): { d: string; c: Pt } {
  const mx = (a.x + b.x) / 2;
  const my = (a.y + b.y) / 2;
  const dx = b.x - a.x;
  const dy = b.y - a.y;
  const len = Math.max(1, Math.hypot(dx, dy));
  const c = { x: mx - (dy / len) * bend, y: my + (dx / len) * bend };
  return { d: `M${a.x} ${a.y} Q${c.x} ${c.y} ${b.x} ${b.y}`, c };
}

export function pointOnCurve(a: Pt, c: Pt, b: Pt, u: number): Pt {
  const v = 1 - u;
  return { x: v * v * a.x + 2 * v * u * c.x + u * u * b.x, y: v * v * a.y + 2 * v * u * c.y + u * u * b.y };
}

export const Stage: React.FC<{ children: React.ReactNode }> = ({ children }) => (
  <svg
    width={W}
    height={H}
    viewBox={`0 0 ${W} ${H}`}
    style={{ position: "absolute", inset: 0, overflow: "visible", pointerEvents: "none" }}
  >
    {children}
  </svg>
);

/**
 * Animated beam: draws in from `start`, then carries a travelling highlight
 * from `a` to `b` while `flowing` is true.
 */
export const Beam: React.FC<{
  t: number;
  a: Pt;
  b: Pt;
  bend?: number;
  d?: string;
  color?: string;
  start?: number;
  draw?: number;
  flow?: boolean;
  speed?: number;
  width?: number;
  dashed?: boolean;
  opacity?: number;
}> = ({ t, a, b, bend = 0, d, color = C.mint, start = 0, draw = 22, flow = true, speed = 55, width = 2, dashed = false, opacity = 1 }) => {
  const path = d ?? curve(a, b, bend).d;
  const drawn = ease(t, start, draw);
  if (drawn <= 0) return null;
  const phase = ((t - start) / speed) % 1;
  return (
    <g opacity={opacity}>
      <path
        d={path}
        fill="none"
        stroke={`${color}40`}
        strokeWidth={width}
        strokeLinecap="round"
        pathLength={1}
        strokeDasharray={dashed ? "0.012 0.012" : "1"}
        strokeDashoffset={dashed ? 0 : 1 - drawn}
        style={dashed ? { opacity: drawn } : undefined}
      />
      {flow && drawn >= 1 ? (
        <>
          <path
            d={path}
            fill="none"
            stroke={color}
            strokeWidth={width + 5}
            strokeLinecap="round"
            pathLength={1}
            strokeDasharray="0.16 0.84"
            strokeDashoffset={-phase}
            opacity={0.16}
          />
          <path
            d={path}
            fill="none"
            stroke={color}
            strokeWidth={width + 0.6}
            strokeLinecap="round"
            pathLength={1}
            strokeDasharray="0.16 0.84"
            strokeDashoffset={-phase}
          />
        </>
      ) : null}
    </g>
  );
};

/** A dot travelling along a quadratic curve during [start, start + length]. */
export const Packet: React.FC<{ t: number; a: Pt; b: Pt; bend?: number; start: number; length?: number; color?: string; r?: number }> = ({
  t,
  a,
  b,
  bend = 0,
  start,
  length = 36,
  color = C.paper,
  r = 7,
}) => {
  if (t < start || t > start + length) return null;
  const { c } = curve(a, b, bend);
  const u = Easing.inOut(Easing.cubic)(clamp01((t - start) / length));
  const p = pointOnCurve(a, c, b, u);
  return (
    <g>
      <circle cx={p.x} cy={p.y} r={r * 2.6} fill={color} opacity={0.14} />
      <circle cx={p.x} cy={p.y} r={r} fill={color} />
    </g>
  );
};

/* ---------- Backdrop and pointer ---------- */

export const DotGrid: React.FC<{ frame: number }> = ({ frame }) => {
  const drift = (frame * 0.12) % 32;
  return (
    <svg width={W} height={H} style={{ position: "absolute", inset: 0 }}>
      <defs>
        <pattern id="explainer-dots" width="32" height="32" patternUnits="userSpaceOnUse" patternTransform={`translate(${drift} ${drift * 0.5})`}>
          <circle cx="1.5" cy="1.5" r="1.1" fill="#dfe9ee" opacity="0.13" />
        </pattern>
        <radialGradient id="explainer-dots-fade" cx="50%" cy="46%" r="62%">
          <stop offset="0" stopColor="#fff" stopOpacity="1" />
          <stop offset="1" stopColor="#fff" stopOpacity="0" />
        </radialGradient>
        <mask id="explainer-dots-mask">
          <rect width={W} height={H} fill="url(#explainer-dots-fade)" />
        </mask>
      </defs>
      <rect width={W} height={H} fill="url(#explainer-dots)" mask="url(#explainer-dots-mask)" />
    </svg>
  );
};

export const Pointer: React.FC<{ x: number; y: number; opacity: number; click?: number }> = ({ x, y, opacity, click = 0 }) => (
  <div style={{ position: "absolute", left: x, top: y, width: 0, height: 0, opacity, zIndex: 20 }}>
    {click > 0 && click < 1 ? (
      <div
        style={{
          position: "absolute",
          left: -28 * click,
          top: -28 * click,
          width: 56 * click,
          height: 56 * click,
          borderRadius: "50%",
          border: `2px solid ${C.mint}`,
          opacity: 1 - click,
        }}
      />
    ) : null}
    <svg width="28" height="34" viewBox="0 0 27 34" style={{ position: "absolute", left: -2, top: -1, filter: "drop-shadow(0 3px 5px rgba(0,0,0,.7))" }}>
      <path d="M2 1v25l6.8-6.6 4.4 10.3 4.5-2-4.5-10.1 9.1-.8L2 1Z" fill={C.paper} stroke={C.ink} strokeWidth="1.7" />
    </svg>
  </div>
);

export const Row: React.FC<{ children: React.ReactNode; gap?: number; style?: React.CSSProperties }> = ({ children, gap = 12, style }) => (
  <div style={{ display: "flex", alignItems: "center", gap, ...style }}>{children}</div>
);

export const fontStack = FONT;
