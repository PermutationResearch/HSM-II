import React from "react";
import { Audio, Sequence, interpolate, staticFile } from "remotion";
import type { LucideIcon } from "lucide-react";
import { quart } from "../keynote/kit";
import { L, SANS, SERIF } from "../v3/kit";

/**
 * V6 kit, after agency SaaS launch videos: pastel mesh-gradient worlds,
 * frosted glass UI in depth, named multiplayer cursors, pills with motion
 * trails, and sound effects pinned to UI events. Text stays ink or white.
 */

export { L, SANS, SERIF };

export function v(t: number, delay: number, length = 14): number {
  return interpolate(t, [delay, delay + length], [0, 1], { extrapolateLeft: "clamp", extrapolateRight: "clamp", easing: quart });
}

export function settle(t: number, delay = 0, length = 14, distance = 26): React.CSSProperties {
  const k = v(t, delay, length);
  return {
    opacity: k,
    transform: `translate3d(0, ${(1 - k) * distance}px, 0) scale(${0.97 + 0.03 * k})`,
    filter: k < 0.97 ? `blur(${(1 - k) * 12}px)` : undefined,
  };
}

/** Deterministic pseudo-random in [0, 1). */
export function rand(seed: number): number {
  const x = Math.sin(seed * 12.9898 + 78.233) * 43758.5453;
  return x - Math.floor(x);
}

export const PALETTES = {
  mint: ["#eef8f3", "#bfe8d6", "#cfe3f7", "#e6f5c9"],
  lavender: ["#f1eef8", "#d9cff2", "#f4d6e4", "#d6e3f7"],
  sky: ["#eef4fb", "#bcd8f5", "#d9ecff", "#c9e6ef"],
  rose: ["#faf1f2", "#f3d2dc", "#e2d6f5", "#f7e3cf"],
  pearl: ["#f5f5f7", "#e3e6ef", "#eef0e6", "#e9e2f2"],
} as const;

export type PaletteName = keyof typeof PALETTES;

export const Mesh: React.FC<{ t: number; palette: PaletteName }> = ({ t, palette }) => {
  const [base, a, b, c] = PALETTES[palette];
  const x1 = 20 + Math.sin(t / 70) * 10;
  const y1 = 25 + Math.cos(t / 90) * 8;
  const x2 = 80 + Math.cos(t / 80) * 8;
  const y2 = 70 + Math.sin(t / 60) * 10;
  const x3 = 60 + Math.sin(t / 100) * 12;
  return (
    <div
      style={{
        position: "absolute",
        inset: 0,
        background: `radial-gradient(45% 55% at ${x1}% ${y1}%, ${a} 0%, transparent 70%), radial-gradient(50% 55% at ${x2}% ${y2}%, ${b} 0%, transparent 70%), radial-gradient(40% 45% at ${x3}% 12%, ${c} 0%, transparent 70%), ${base}`,
      }}
    />
  );
};

export const Glass: React.FC<{ children?: React.ReactNode; style?: React.CSSProperties; strong?: boolean }> = ({ children, style, strong }) => (
  <div
    style={{
      position: "absolute",
      borderRadius: 22,
      background: strong ? "rgba(255,255,255,.82)" : "rgba(255,255,255,.58)",
      border: "1px solid rgba(255,255,255,.85)",
      boxShadow: "0 1px 0 rgba(255,255,255,.9) inset, 0 30px 80px rgba(40,40,90,.14), 0 2px 8px rgba(40,40,90,.06)",
      backdropFilter: "blur(22px) saturate(1.35)",
      WebkitBackdropFilter: "blur(22px) saturate(1.35)",
      fontFamily: SANS,
      color: L.ink,
      ...style,
    }}
  >
    {children}
  </div>
);

/** Multiplayer cursor with a name tag (white text on a coloured tag). */
export const NamedCursor: React.FC<{ x: number; y: number; name: string; color: string; show?: number; pressed?: boolean; bot?: boolean }> = ({
  x,
  y,
  name,
  color,
  show = 1,
  pressed,
  bot,
}) => (
  <div style={{ position: "absolute", left: x, top: y, opacity: show, zIndex: 40, transform: `scale(${pressed ? 0.88 : 1})`, transformOrigin: "0 0" }}>
    <svg width="26" height="30" viewBox="0 0 24 28" style={{ filter: "drop-shadow(0 3px 6px rgba(0,0,0,.2))" }}>
      <path d="M2 2 L22 11 L13 13.5 L9 24 Z" fill={color} stroke="#fff" strokeWidth="1.8" strokeLinejoin="round" />
    </svg>
    <div style={{ position: "absolute", left: 20, top: 24, padding: "5px 11px", borderRadius: 8, background: color, color: "#fff", fontFamily: SANS, fontSize: 15, fontWeight: 600, whiteSpace: "nowrap", boxShadow: "0 6px 16px rgba(0,0,0,.14)" }}>
      {bot ? "✦ " : ""}
      {name}
    </div>
  </div>
);

/** A frosted pill sliding in from the left, trailing ghost copies while it moves. */
export const TrailPill: React.FC<{ t: number; at: number; x: number; y: number; icon: LucideIcon; label: string; detail?: string }> = ({ t, at, x, y, icon: Glyph, label, detail }) => {
  const k = v(t, at, 16);
  const px = x - (1 - k) * 700;
  const speed = k > 0 && k < 1 ? 1 - k : 0;
  const pill = (opacity: number, offset: number, key: string) => (
    <div
      key={key}
      style={{
        position: "absolute",
        left: px - offset,
        top: y,
        opacity: opacity * Math.min(1, k * 3),
        display: "flex",
        alignItems: "center",
        gap: 14,
        height: 68,
        padding: "0 24px 0 18px",
        borderRadius: 999,
        background: "rgba(255,255,255,.72)",
        border: "1px solid rgba(255,255,255,.9)",
        boxShadow: "0 16px 40px rgba(40,40,90,.12)",
        fontFamily: SANS,
        whiteSpace: "nowrap",
        filter: offset ? `blur(${offset / 40}px)` : undefined,
      }}
    >
      <Glyph size={22} color={L.ink} strokeWidth={1.8} />
      <span style={{ fontSize: 22, fontWeight: 500, color: L.ink }}>{label}</span>
      {detail ? <span style={{ fontSize: 18, color: L.secondary }}>{detail}</span> : null}
    </div>
  );
  return (
    <>
      {[4, 3, 2, 1].map((i) => (speed > 0.02 ? pill(0.12 * (5 - i) * speed, i * 70 * speed, `ghost${i}`) : null))}
      {pill(1, 0, "main")}
    </>
  );
};

export const Statement: React.FC<{ text: string; t: number; x?: number; y?: number; width?: number; size?: number; align?: "left" | "center" }> = ({
  text,
  t,
  x = 120,
  y = 420,
  width = 680,
  size = 76,
  align = "left",
}) => (
  <div style={{ position: "absolute", left: x, top: y, width, fontFamily: SERIF, fontSize: size, lineHeight: 1.04, letterSpacing: "-0.015em", color: L.ink, textAlign: align, zIndex: 20 }}>
    {text.split(" ").map((word, index) => (
      <span key={index} style={{ display: "inline-block", marginRight: "0.24em", ...settle(t, 4 + index * 3, 14, 18) }}>{word}</span>
    ))}
  </div>
);

/** A sound effect pinned to a frame. */
export const Sfx: React.FC<{ at: number; src: string; volume?: number }> = ({ at, src, volume = 0.6 }) => (
  <Sequence from={Math.max(0, Math.round(at))} durationInFrames={60} layout="none">
    <Audio src={staticFile(`company-os-v6/${src}.wav`)} volume={volume} />
  </Sequence>
);
