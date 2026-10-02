import React from "react";
import { Easing, interpolate } from "remotion";
import { loadFont as loadGeist } from "@remotion/google-fonts/Geist";
import { loadFont as loadGeistMono } from "@remotion/google-fonts/GeistMono";
import { clamp01, ease, pop } from "../explainer/primitives";

/**
 * Keynote-style kit: Geist type on a black grid stage. Camera and frame
 * values follow the Openvid editor defaults (1.5x zooms eased in-out-quart,
 * ≤32° tilts, 12px browser radius, rgba(0,0,0,.55) shadow ≈2% of the short
 * side, gradient wallpapers). Openvid is PolyForm Noncommercial, so only its
 * numbers are reused here, not its code or assets.
 */

const geist = loadGeist("normal", { weights: ["400", "500", "600", "700"], subsets: ["latin"] });
const geistMono = loadGeistMono("normal", { weights: ["400", "500"], subsets: ["latin"] });

export const SANS = `${geist.fontFamily}, -apple-system, 'Helvetica Neue', Arial, sans-serif`;
export const MONO_K = `${geistMono.fontFamily}, 'SF Mono', Menlo, monospace`;

export const K = {
  black: "#000000",
  bg1: "#0a0a0a",
  bg2: "#111111",
  bg3: "#171717",
  border: "#262626",
  borderHi: "#3a3a3a",
  fg: "#ededed",
  muted: "#a1a1a1",
  dim: "#6b6b6b",
  mint: "#6ee7b7",
  sky: "#60a5fa",
  violet: "#a78bfa",
  pink: "#f472b6",
  amber: "#fbbf24",
  red: "#f87171",
} as const;

export const AURORA = `linear-gradient(100deg, ${K.mint} 0%, ${K.sky} 45%, ${K.violet} 75%, ${K.pink} 100%)`;

export const quart = Easing.bezier(0.76, 0, 0.24, 1);
export const openvidEase = Easing.bezier(0.4, 0, 0.2, 1);

export function eq(t: number, delay: number, length: number): number {
  return interpolate(t, [delay, delay + length], [0, 1], {
    extrapolateLeft: "clamp",
    extrapolateRight: "clamp",
    easing: quart,
  });
}

/* ---------------- Stage ---------------- */

/** Deterministic film grain: the turbulence seed changes every two frames. */
export const Grain: React.FC<{ frame: number; opacity?: number }> = ({ frame, opacity = 0.06 }) => (
  <svg width="1920" height="1080" style={{ position: "absolute", inset: 0, opacity, mixBlendMode: "overlay", pointerEvents: "none" }}>
    <filter id="keynote-grain">
      <feTurbulence type="fractalNoise" baseFrequency="0.9" numOctaves="2" seed={Math.floor(frame / 2) % 50} />
    </filter>
    <rect width="1920" height="1080" filter="url(#keynote-grain)" />
  </svg>
);

export const GridStage: React.FC<{ frame: number; glow?: number; glowX?: number; glowY?: number }> = ({
  frame,
  glow = 1,
  glowX = 50,
  glowY = 0,
}) => (
  <div style={{ position: "absolute", inset: 0, background: K.black, overflow: "hidden" }}>
    <div
      style={{
        position: "absolute",
        inset: 0,
        backgroundImage: `linear-gradient(to right, rgba(255,255,255,.055) 1px, transparent 1px), linear-gradient(to bottom, rgba(255,255,255,.055) 1px, transparent 1px)`,
        backgroundSize: "96px 96px",
        backgroundPosition: "-1px -1px",
        WebkitMaskImage: "radial-gradient(ellipse 70% 65% at 50% 45%, #000 20%, transparent 80%)",
        maskImage: "radial-gradient(ellipse 70% 65% at 50% 45%, #000 20%, transparent 80%)",
      }}
    />
    <div
      style={{
        position: "absolute",
        left: `${glowX}%`,
        top: `${glowY}%`,
        width: 1500,
        height: 900,
        transform: `translate(-50%, -55%) rotate(${frame * 0.05}deg)`,
        background: `conic-gradient(from 180deg, ${K.mint}55, ${K.sky}40, ${K.violet}40, ${K.pink}30, ${K.mint}55)`,
        filter: "blur(140px)",
        opacity: 0.55 * glow,
        borderRadius: "50%",
      }}
    />
    <Grain frame={frame} />
  </div>
);

/* ---------------- Type ---------------- */

/** Words rise out of a mask one after another. */
export const MaskWords: React.FC<{
  text: string;
  t: number;
  start: number;
  stagger?: number;
  size?: number;
  weight?: number;
  color?: string;
  gradientWords?: string[];
  align?: "left" | "center";
  lineHeight?: number;
  style?: React.CSSProperties;
  exitAt?: number;
}> = ({ text, t, start, stagger = 3, size = 120, weight = 600, color = K.fg, gradientWords = [], align = "left", lineHeight = 1.02, style, exitAt }) => {
  const lines = text.split("\n");
  let index = 0;
  const exit = exitAt === undefined ? 0 : eq(t, exitAt, 16);
  return (
    <div style={{ fontFamily: SANS, fontSize: size, fontWeight: weight, letterSpacing: "-0.055em", lineHeight, color, textAlign: align, ...style }}>
      {lines.map((line, lineIndex) => (
        <div key={lineIndex} style={{ display: "block" }}>
          {line.split(" ").map((word, wordIndex) => {
            const k = eq(t, start + index++ * stagger, 22);
            const clean = word.replace(/[.,!?]/g, "");
            const gradient = gradientWords.includes(clean);
            return (
              <span key={wordIndex} style={{ display: "inline-block", overflow: "hidden", verticalAlign: "top", paddingBottom: "0.08em", marginRight: "0.24em" }}>
                <span
                  style={{
                    display: "inline-block",
                    transform: `translateY(${(1 - k) * 105 - exit * 105}%)`,
                    opacity: Math.min(1, k * 1.4) * (1 - exit),
                    ...(gradient
                      ? { backgroundImage: AURORA, WebkitBackgroundClip: "text", backgroundClip: "text", color: "transparent" }
                      : null),
                  }}
                >
                  {word}
                </span>
              </span>
            );
          })}
        </div>
      ))}
    </div>
  );
};

export const Eyebrow: React.FC<{ children: React.ReactNode; color?: string; style?: React.CSSProperties }> = ({ children, color = K.muted, style }) => (
  <div style={{ fontFamily: MONO_K, fontSize: 16, letterSpacing: "0.14em", textTransform: "uppercase", color, whiteSpace: "nowrap", ...style }}>{children}</div>
);

/* ---------------- Frames ---------------- */

export const WALLPAPERS = {
  aurora: `radial-gradient(120% 90% at 0% 0%, #1b3b4a 0%, transparent 55%), radial-gradient(90% 90% at 100% 100%, #3b1f5c 0%, transparent 60%), linear-gradient(135deg, #0b1a24, #120b22)`,
  dusk: `radial-gradient(100% 80% at 80% 0%, #4a2a55 0%, transparent 60%), radial-gradient(90% 90% at 0% 100%, #16434a 0%, transparent 60%), linear-gradient(160deg, #0d0d14, #140d18)`,
  mint: `radial-gradient(100% 90% at 20% 10%, #174a3c 0%, transparent 60%), radial-gradient(100% 100% at 100% 100%, #1b2c55 0%, transparent 60%), linear-gradient(150deg, #07120f, #0a0f1c)`,
} as const;

/** Openvid-style presentation: gradient wallpaper, padding, rounded frame, soft shadow. */
export const Wallpaper: React.FC<{ w: number; h: number; kind?: keyof typeof WALLPAPERS; pad?: number; children: React.ReactNode; style?: React.CSSProperties }> = ({
  w,
  h,
  kind = "aurora",
  pad = 44,
  children,
  style,
}) => (
  <div
    style={{
      width: w,
      height: h,
      borderRadius: 28,
      padding: pad,
      background: WALLPAPERS[kind],
      boxShadow: "0 40px 120px rgba(0,0,0,.6), inset 0 1px 0 rgba(255,255,255,.08)",
      border: "1px solid rgba(255,255,255,.08)",
      ...style,
    }}
  >
    {children}
  </div>
);

export const Browser: React.FC<{ url: string; children: React.ReactNode; style?: React.CSSProperties; sweep?: number }> = ({ url, children, style, sweep }) => (
  <div
    style={{
      position: "relative",
      width: "100%",
      height: "100%",
      borderRadius: 12,
      overflow: "hidden",
      background: K.bg1,
      border: `1px solid ${K.border}`,
      boxShadow: "0 22px 44px rgba(0,0,0,.55)",
      ...style,
    }}
  >
    <div style={{ height: 44, display: "flex", alignItems: "center", gap: 8, padding: "0 16px", background: K.bg2, borderBottom: `1px solid ${K.border}` }}>
      {["#ff5f57", "#febc2e", "#28c840"].map((color) => (
        <div key={color} style={{ width: 12, height: 12, borderRadius: "50%", background: color, opacity: 0.85 }} />
      ))}
      <div style={{ margin: "0 auto", width: 460, height: 26, borderRadius: 7, background: K.bg3, border: `1px solid ${K.border}`, display: "flex", alignItems: "center", justifyContent: "center", fontFamily: SANS, fontSize: 13, color: K.muted }}>
        {url}
      </div>
      <div style={{ width: 52 }} />
    </div>
    <div style={{ position: "absolute", top: 44, left: 0, right: 0, bottom: 0 }}>{children}</div>
    {sweep !== undefined ? <LightSweep progress={sweep} /> : null}
  </div>
);

export const LightSweep: React.FC<{ progress: number }> = ({ progress }) =>
  progress <= 0 || progress >= 1 ? null : (
    <div
      style={{
        position: "absolute",
        inset: 0,
        pointerEvents: "none",
        background: `linear-gradient(105deg, transparent ${progress * 140 - 30}%, rgba(255,255,255,.09) ${progress * 140 - 15}%, transparent ${progress * 140}%)`,
      }}
    />
  );

/** Perspective wrapper; angles in degrees (Openvid caps tilt at 32°). */
export const Tilt: React.FC<{
  rx: number;
  ry: number;
  rz?: number;
  z?: number;
  perspective?: number;
  children: React.ReactNode;
  style?: React.CSSProperties;
}> = ({ rx, ry, rz = 0, z = 0, perspective = 2200, children, style }) => (
  <div style={{ position: "absolute", inset: 0, perspective, ...style }}>
    <div
      style={{
        position: "absolute",
        inset: 0,
        transformStyle: "preserve-3d",
        transform: `translateZ(${z}px) rotateX(${Math.max(-32, Math.min(32, rx))}deg) rotateY(${Math.max(-32, Math.min(32, ry))}deg) rotateZ(${rz}deg)`,
      }}
    >
      {children}
    </div>
  </div>
);

/* ---------------- Camera (Openvid-style zoom) ---------------- */

export type Shot = { f: number; x: number; y: number; s: number };

export function shotAt(track: readonly Shot[], t: number): Shot {
  if (t <= track[0].f) return track[0];
  const last = track[track.length - 1];
  if (t >= last.f) return last;
  const next = track.findIndex((key) => key.f > t);
  const a = track[next - 1];
  const b = track[next];
  const k = quart((t - a.f) / Math.max(1, b.f - a.f));
  return { f: t, x: a.x + (b.x - a.x) * k, y: a.y + (b.y - a.y) * k, s: a.s + (b.s - a.s) * k };
}

function clampShot(shot: Shot): Shot {
  return {
    ...shot,
    x: Math.min(1920 - 960 / shot.s, Math.max(960 / shot.s, shot.x)),
    y: Math.min(1080 - 540 / shot.s, Math.max(540 / shot.s, shot.y)),
  };
}

/** Zoom camera with velocity-proportional blur standing in for motion blur. */
export const ZoomCamera: React.FC<{ t: number; track: readonly Shot[]; children: React.ReactNode; clamp?: boolean }> = ({ t, track, children, clamp = true }) => {
  const now = clamp ? clampShot(shotAt(track, t)) : shotAt(track, t);
  const prev = clamp ? clampShot(shotAt(track, t - 1)) : shotAt(track, t - 1);
  const speed = Math.hypot((now.x - prev.x) * now.s, (now.y - prev.y) * now.s) + Math.abs(now.s - prev.s) * 900;
  const blur = Math.min(3.5, speed * 0.09);
  return (
    <div
      style={{
        position: "absolute",
        inset: 0,
        transformOrigin: "0 0",
        transform: `translate3d(${960 - now.x * now.s}px, ${540 - now.y * now.s}px, 0) scale(${now.s})`,
        filter: blur > 0.3 ? `blur(${blur}px)` : undefined,
      }}
    >
      {children}
    </div>
  );
};

/* ---------------- Cursor ---------------- */

export type CursorKey = { f: number; x: number; y: number };

/** Smoothed cursor path (Catmull-Rom through keys) with click ripples. */
export const SmoothCursor: React.FC<{ t: number; keys: readonly CursorKey[]; clicks?: readonly number[]; show: number }> = ({ t, keys, clicks = [], show }) => {
  if (show <= 0) return null;
  const at = (time: number) => {
    if (time <= keys[0].f) return keys[0];
    const last = keys[keys.length - 1];
    if (time >= last.f) return last;
    const i = keys.findIndex((key) => key.f > time) - 1;
    const p0 = keys[Math.max(0, i - 1)];
    const p1 = keys[i];
    const p2 = keys[i + 1];
    const p3 = keys[Math.min(keys.length - 1, i + 2)];
    const u = openvidEase((time - p1.f) / Math.max(1, p2.f - p1.f));
    const cr = (a: number, b: number, c: number, d: number) =>
      0.5 * (2 * b + (-a + c) * u + (2 * a - 5 * b + 4 * c - d) * u * u + (-a + 3 * b - 3 * c + d) * u * u * u);
    return { f: time, x: cr(p0.x, p1.x, p2.x, p3.x), y: cr(p0.y, p1.y, p2.y, p3.y) };
  };
  const p = at(t);
  const press = clicks.some((c) => t >= c && t < c + 5);
  return (
    <>
      {clicks.map((c) => {
        const k = clamp01((t - c) / 18);
        if (t < c || k >= 1) return null;
        const q = at(c);
        return (
          <div
            key={c}
            style={{
              position: "absolute",
              left: q.x - 34 * k,
              top: q.y - 34 * k,
              width: 68 * k,
              height: 68 * k,
              borderRadius: "50%",
              border: `2px solid ${K.fg}`,
              opacity: (1 - k) * 0.9,
              zIndex: 30,
            }}
          />
        );
      })}
      <svg
        width="30"
        height="36"
        viewBox="0 0 27 34"
        style={{ position: "absolute", left: p.x - 3, top: p.y - 2, zIndex: 31, opacity: show, transform: `scale(${press ? 0.86 : 1})`, transformOrigin: "3px 2px", filter: "drop-shadow(0 4px 8px rgba(0,0,0,.6))" }}
      >
        <path d="M2 1v25l6.8-6.6 4.4 10.3 4.5-2-4.5-10.1 9.1-.8L2 1Z" fill="#fff" stroke="#000" strokeWidth="1.6" />
      </svg>
    </>
  );
};

/* ---------------- Surfaces ---------------- */

export const Glass: React.FC<{ children?: React.ReactNode; style?: React.CSSProperties; glow?: number; color?: string }> = ({ children, style, glow = 0, color = K.mint }) => (
  <div
    style={{
      borderRadius: 20,
      background: "linear-gradient(180deg, rgba(28,28,30,.92), rgba(12,12,14,.92))",
      border: `1px solid ${glow > 0.05 ? color : "rgba(255,255,255,.1)"}`,
      boxShadow: `inset 0 1px 0 rgba(255,255,255,.07), 0 30px 80px rgba(0,0,0,.5), 0 0 ${70 * glow}px ${color}${Math.round(glow * 60)
        .toString(16)
        .padStart(2, "0")}`,
      ...style,
    }}
  >
    {children}
  </div>
);

export function appear(t: number, fps: number, delay: number, distance = 30): React.CSSProperties {
  const k = pop(t, fps, delay);
  const b = clamp01(1 - k) * 12;
  return {
    opacity: clamp01(k),
    transform: `translate3d(0, ${(1 - k) * distance}px, 0) scale(${0.96 + 0.04 * k})`,
    filter: b > 0.3 ? `blur(${b}px)` : undefined,
  };
}

export { ease, clamp01 };
