import React from "react";
import { interpolate } from "remotion";
import { quart } from "../keynote/kit";
import { L, SANS, SERIF } from "../v3/kit";

/**
 * V4 launch-film kit. Cuts sit on a 120 BPM grid (15 frames per beat at
 * 30 fps). Text is always one colour (ink on light, paper on dark); colour
 * lives only in textures, glows, and status dots.
 */

export const FPS = 30;
export const BEAT = 15;
export const BAR = 60;
export const TOTAL = 25 * BAR;

export const D = {
  dark: "#0b1310",
  darkHi: "#13201b",
  paper: "#f4f3ef",
  mint: "#9fe3c5",
  mintDeep: "#1f6b52",
} as const;

export function k(t: number, delay: number, length = 12): number {
  return interpolate(t, [delay, delay + length], [0, 1], { extrapolateLeft: "clamp", extrapolateRight: "clamp", easing: quart });
}

/** Word enters with a vertical blur, the way the references land type on a cut. */
export function blurIn(t: number, delay = 0, length = 10, distance = 18): React.CSSProperties {
  const v = k(t, delay, length);
  return {
    opacity: v,
    transform: `translate3d(0, ${(1 - v) * distance}px, 0)`,
    filter: v < 0.98 ? `blur(${(1 - v) * 10}px)` : undefined,
  };
}

export const LightBg: React.FC<{ t: number }> = ({ t }) => (
  <div
    style={{
      position: "absolute",
      inset: 0,
      background: `radial-gradient(60% 70% at ${78 + Math.sin(t / 60) * 4}% 18%, #d7f2e3 0%, rgba(215,242,227,0) 60%), radial-gradient(50% 60% at 10% 100%, #e9f6ef 0%, rgba(233,246,239,0) 70%), #fbfcfa`,
    }}
  />
);

export const DarkBg: React.FC<{ t: number; glow?: number }> = ({ t, glow = 1 }) => (
  <div
    style={{
      position: "absolute",
      inset: 0,
      background: `radial-gradient(55% 60% at 50% ${55 + Math.sin(t / 50) * 3}%, rgba(31,107,82,${0.45 * glow}) 0%, rgba(31,107,82,0) 70%), ${D.dark}`,
    }}
  />
);

/** Horizon glow used by the title and end cards. */
export const Horizon: React.FC<{ t: number; strength?: number }> = ({ t, strength = 1 }) => (
  <svg width="1920" height="1080" style={{ position: "absolute", inset: 0 }}>
    <defs>
      <radialGradient id="v4-horizon" cx="50%" cy="0%" r="75%">
        <stop offset="0" stopColor="#f2b47a" stopOpacity={0.95 * strength} />
        <stop offset="0.12" stopColor="#e36a3a" stopOpacity={0.75 * strength} />
        <stop offset="0.35" stopColor="#5b8fb0" stopOpacity={0.45 * strength} />
        <stop offset="1" stopColor={D.dark} stopOpacity="0" />
      </radialGradient>
      <filter id="v4-horizon-blur"><feGaussianBlur stdDeviation="18" /></filter>
    </defs>
    <rect width="1920" height="1080" fill={D.dark} />
    <ellipse cx="960" cy={1500 - t * 0.25} rx="1500" ry="620" fill="url(#v4-horizon)" filter="url(#v4-horizon-blur)" />
    <ellipse cx="960" cy={1510 - t * 0.25} rx="1500" ry="620" fill={D.dark} />
  </svg>
);

/* ---------------- Procedural macro textures (act one) ---------------- */

export type TextureSpec = {
  sky: string;
  a: string;
  b: string;
  freq: number;
  kind: "noise" | "lines" | "cells" | "lace" | "fibre";
  rim: string;
  ink: string;
};

export const TEXTURES: TextureSpec[] = [
  { sky: "#0e1116", a: "#6e3b12", b: "#f0c265", freq: 0.012, kind: "noise", rim: "#ffd99a", ink: D.paper },
  { sky: "#2aa38c", a: "#b8260f", b: "#ff8a4a", freq: 0.03, kind: "noise", rim: "#fff1c9", ink: L.ink },
  { sky: "#2f5d86", a: "#2f5d86", b: "#2f5d86", freq: 0.02, kind: "lines", rim: "#ffffff", ink: D.paper },
  { sky: "#efe7d6", a: "#2f6b22", b: "#9ccc4e", freq: 0.008, kind: "fibre", rim: "#c7e27a", ink: L.ink },
  { sky: "#101216", a: "#1a1a1a", b: "#f3f0ea", freq: 0.05, kind: "lace", rim: "#ffffff", ink: D.paper },
  { sky: "#f1ebe0", a: "#1d6d5b", b: "#bfe8d8", freq: 0.02, kind: "cells", rim: "#3c7b6b", ink: L.ink },
  { sky: "#140f0c", a: "#3a1605", b: "#d9772e", freq: 0.018, kind: "noise", rim: "#ffb070", ink: D.paper },
  { sky: "#d8cdb6", a: "#6d5a3c", b: "#efe3c8", freq: 0.04, kind: "fibre", rim: "#fff6df", ink: L.ink },
];

function hex(color: string): [number, number, number] {
  const n = parseInt(color.slice(1), 16);
  return [((n >> 16) & 255) / 255, ((n >> 8) & 255) / 255, (n & 255) / 255];
}

const HORIZON_Y = 650;
const R = 1700;

export const Texture: React.FC<{ spec: TextureSpec; id: string; t: number }> = ({ spec, id, t }) => {
  const [ar, ag, ab] = hex(spec.a);
  const [br, bg, bb] = hex(spec.b);
  const push = 1 + t * 0.0022;
  return (
    <svg width="1920" height="1080" style={{ position: "absolute", inset: 0 }}>
      <defs>
        <clipPath id={`clip-${id}`}>
          <circle cx="960" cy={HORIZON_Y + R} r={R} />
        </clipPath>
        <filter id={`tex-${id}`} x="0" y="0" width="100%" height="100%">
          <feTurbulence type={spec.kind === "fibre" ? "turbulence" : "fractalNoise"} baseFrequency={spec.kind === "fibre" ? `${spec.freq} ${spec.freq * 8}` : spec.freq} numOctaves="4" seed={id.length * 7} />
          <feColorMatrix type="saturate" values="0" />
          <feComponentTransfer>
            <feFuncR type="table" tableValues={`${ar} ${br}`} />
            <feFuncG type="table" tableValues={`${ag} ${bg}`} />
            <feFuncB type="table" tableValues={`${ab} ${bb}`} />
          </feComponentTransfer>
        </filter>
        <pattern id={`lines-${id}`} width="140" height="140" patternUnits="userSpaceOnUse" patternTransform="rotate(18)">
          <path d="M0 0 L0 140 M40 0 L40 140 M0 60 L140 60" stroke="#f7f7f2" strokeWidth="3" opacity="0.85" />
        </pattern>
        <pattern id={`cells-${id}`} width="90" height="80" patternUnits="userSpaceOnUse">
          <circle cx="45" cy="40" r="30" fill="none" stroke="#1d6d5b" strokeWidth="3" />
          <circle cx="45" cy="40" r="11" fill="#2f9a80" opacity="0.8" />
          <circle cx="0" cy="0" r="30" fill="none" stroke="#1d6d5b" strokeWidth="3" />
          <circle cx="90" cy="80" r="30" fill="none" stroke="#1d6d5b" strokeWidth="3" />
        </pattern>
        <pattern id={`lace-${id}`} width="70" height="70" patternUnits="userSpaceOnUse">
          <circle cx="35" cy="35" r="24" fill="none" stroke="#f3f0ea" strokeWidth="2.2" />
          <circle cx="35" cy="35" r="10" fill="none" stroke="#f3f0ea" strokeWidth="2" />
          <circle cx="0" cy="0" r="10" fill="#f3f0ea" opacity="0.7" />
        </pattern>
        <filter id={`rim-${id}`}><feGaussianBlur stdDeviation="6" /></filter>
      </defs>
      <rect width="1920" height="1080" fill={spec.sky} />
      {spec.kind === "lines" ? <rect width="1920" height="1080" fill={`url(#lines-${id})`} opacity="0.35" /> : null}
      <g transform={`translate(960 ${HORIZON_Y}) scale(${push}) translate(-960 ${-HORIZON_Y})`}>
        <g clipPath={`url(#clip-${id})`}>
          {spec.kind === "lines" ? (
            <>
              <rect width="1920" height="1080" fill="#2a547a" />
              <rect width="1920" height="1080" fill={`url(#lines-${id})`} />
            </>
          ) : (
            <rect width="1920" height="1080" filter={`url(#tex-${id})`} />
          )}
          {spec.kind === "cells" ? <rect width="1920" height="1080" fill={`url(#cells-${id})`} opacity="0.9" /> : null}
          {spec.kind === "lace" ? <rect width="1920" height="1080" fill={`url(#lace-${id})`} /> : null}
        </g>
        <circle cx="960" cy={HORIZON_Y + R} r={R} fill="none" stroke={spec.rim} strokeWidth="8" opacity="0.7" filter={`url(#rim-${id})`} />
        <circle cx="960" cy={HORIZON_Y + R} r={R} fill="none" stroke={spec.rim} strokeWidth="1.5" opacity="0.8" />
      </g>
    </svg>
  );
};

export const HorizonWord: React.FC<{ text: string; t: number; color: string; size?: number }> = ({ text, t, color, size = 120 }) => {
  const v = k(t, 0, 8);
  return (
    <div
      style={{
        position: "absolute",
        left: 0,
        right: 0,
        top: HORIZON_Y - size * 1.12,
        textAlign: "center",
        fontFamily: SERIF,
        fontSize: size,
        lineHeight: 1,
        color,
        letterSpacing: "-0.01em",
        textShadow: color === D.paper ? "0 2px 24px rgba(0,0,0,.45)" : "0 2px 24px rgba(255,255,255,.35)",
        opacity: v,
        filter: v < 0.98 ? `blur(${(1 - v) * 10}px)` : undefined,
        transform: `translate3d(0, ${(1 - v) * 24 - t * 0.35}px, 0)`,
      }}
    >
      {text}
    </div>
  );
};

/** One kinetic line of UI-sans copy; `ink` picks the single text colour. */
export const Line: React.FC<{ text: string; t: number; size?: number; ink?: string; top?: number; stagger?: number; weight?: number; style?: React.CSSProperties }> = ({
  text,
  t,
  size = 72,
  ink = L.ink,
  top = 460,
  stagger = 2,
  weight = 500,
  style,
}) => (
  <div style={{ position: "absolute", left: 0, right: 0, top, textAlign: "center", fontFamily: SANS, fontSize: size, fontWeight: weight, letterSpacing: "-0.035em", color: ink, ...style }}>
    {text.split(" ").map((word, index) => (
      <span key={index} style={{ display: "inline-block", marginRight: "0.26em", ...blurIn(t, index * stagger, 10, 20) }}>{word}</span>
    ))}
  </div>
);

export { L, SANS, SERIF };
